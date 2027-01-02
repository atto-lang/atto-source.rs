//! Trusted host-side resolver for a single filesystem Atto package.
//!
//! The browser wasm32 compiler does not read the filesystem. This API is
//! intended for host compilers with a known local package root. It verifies
//! lexical paths, physical containment, symlink-free path components, and a
//! strict bounded subset of .atto.pkg.toml before using compile_linked().
//!
//! This is NOT a dependency registry resolver or a race-proof hostile-FS
//! sandbox. A caller must ensure the package tree is not concurrently
//! replaced while compiling; openat2/capability directory handles are
//! required before adversarial concurrently mutable trees are supported.
use crate::diag::{Diagnostic, Pos};
use crate::linker::{self, LinkUnit};
use crate::namespace_units;
use crate::dependency_lock::{self, LockedPackage};
use crate::package_graph::{self, Dependency, PackageGraph, Place};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

type R<T> = Result<T, Diagnostic>;
const MAX_FILES: usize = 64;
/// Files and folders looked at to find the files of a namespace.
const MAX_PACKAGE_ENTRIES: usize = 20_000;
pub const MAX_MANIFEST: usize = 8 * 1024;
/// Ancestor directories searched for the nearest `.atto.pkg.toml`.
pub const MAX_MANIFEST_ANCESTORS: usize = 64;

fn error(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Pos { line: 1, col: 1 }, code, message)
}
fn io_error(what: &str, e: std::io::Error) -> Diagnostic {
    error("E_IMPORT_PATH", format!("{what}: {e}"))
}
fn package_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.is_ascii()
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}
fn version_ok(s: &str) -> bool {
    s.len() <= 48
        && s.is_ascii()
        && s.split('.').count() >= 3
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        && s.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

/// Parsed manifest metadata; names are logical exports, not filesystem discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageManifest {
    pub name: String,
    pub version: String,
    namespaces: BTreeMap<String, String>,
    exports: BTreeMap<String, String>,
    pub dependencies: BTreeMap<String, Dependency>,
    /// The names in `[sources]`. Only those of the root package count.
    pub(crate) sources: BTreeSet<String>,
    project_v1: bool,
}

fn package_name_ok(name: &str) -> bool {
    if package_graph::name_ok(name) { return true; }
    // The older `@org/project/package` spelling, until its users have moved.
    if let Some(scoped) = name.strip_prefix('@') {
        let parts: Vec<_> = scoped.split('/').collect();
        parts.len() == 3 && parts.iter().all(|p| package_segment(p))
    } else { package_segment(name) }
}

pub(crate) fn scoped_identity_ok(identity: &str) -> bool {
    identity.len() <= 128 && identity.rsplit_once('@').is_some_and(|(name, version)|
        name.starts_with('@') && package_name_ok(name) && version_ok(version))
}

pub(crate) fn namespace_name_ok(name: &str) -> bool {
    name.len() <= 64 && name.split('.').count() <= 8 && name.split('.').all(|part|
        !part.is_empty()
        && part.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !crate::parser::is_reserved(part)
        && !matches!(part, "pkg" | "enum" | "use" | "declare" | "mtd")
        && !part.starts_with("__atto_"))
}

fn namespace_entry(value: &str) -> R<String> {
    // A directory spelling is exactly one explicit entrypoint, never a scan.
    let path = if value.ends_with('/') { format!("{value}namespace.atto") } else { value.to_string() };
    if !linker::path_ok(&path)
        || path.split('/').any(|part| part.starts_with('.') || part.starts_with("__atto_"))
        || matches!(path.split('/').next(), Some("core" | "alloc" | "std")) {
        return Err(error("E_MANIFEST", "namespace entry must be a canonical package-owned .atto path"));
    }
    Ok(path)
}

fn manifest_string(value: &str) -> R<&str> {
    let value = value.trim().strip_prefix('"')
        .ok_or_else(|| error("E_MANIFEST", "manifest values must be quoted ASCII strings"))?;
    let end = value.find('"').ok_or_else(|| error("E_MANIFEST", "unterminated manifest string"))?;
    let (raw, suffix) = value.split_at(end);
    if !raw.bytes().all(|b| (b' '..=b'~').contains(&b) && b != b'\\')
        || (!suffix[1..].trim().is_empty() && !suffix[1..].trim().starts_with('#')) {
        return Err(error("E_MANIFEST", "unsupported manifest string or inline content"));
    }
    Ok(raw)
}

impl PackageManifest {
    /// For callers that hold one package's files and cannot reach another's.
    pub(crate) fn refuse_dependencies(&self) -> R<()> {
        if self.dependencies.is_empty() { return Ok(()); }
        Err(error("E_UNSUPPORTED", "this build mode takes one package, without [dependencies]"))
    }
    // The bounded project profile grants no import authority outside src/.
    fn check_project_source(&self, path: &str) -> R<()> {
        if self.project_v1 && (!linker::path_ok(path) || !path.starts_with("src/")) {
            return Err(error("E_IMPORT_PATH", "project v1 source must be under src/"));
        }
        Ok(())
    }
    pub(crate) fn is_project_v1(&self) -> bool { self.project_v1 }
    fn check_project_entry(&self, entry: &str) -> R<()> {
        if self.project_v1 && entry != "src/main.atto" {
            return Err(error("E_MANIFEST", "project v1 entry must match declared main"));
        }
        self.check_project_source(entry)
    }
    /// Exported namespaces with their entry files, relative to the manifest.
    pub fn namespace_entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.namespaces.iter().map(|(name, path)| (name.as_str(), path.as_str()))
    }
    pub fn identity(&self) -> String { format!("{}@{}", self.name, self.version) }
    /// Exact export lookup; no basename, folder, or case-fold fallback.
    pub fn namespace_entry(&self, name: &str) -> R<&str> {
        self.namespaces.get(name).map(String::as_str)
            .ok_or_else(|| error("E_UNBOUND", format!("namespace '{name}' is not exported")))
    }
    pub fn exported_subpath(&self, subpath: &str) -> R<(&str, &str)> {
        let namespace = self.exports.get(subpath)
            .ok_or_else(|| error("E_UNBOUND", format!("package subpath '{subpath}' is not exported")))?;
        Ok((namespace, self.namespace_entry(namespace)?))
    }
    /// Local self-package selection. The canonical provider name is kept
    /// separate from the caller's lexical binding. A subpath is explicit,
    /// and a qualified root selector may use a unique final-component match.
    pub(crate) fn select_local_namespace(&self, selector: &str, name: &str) -> R<(&str, &str)> {
        if selector == self.name {
            if let Some((key, path)) = self.namespaces.get_key_value(name) {
                return Ok((key.as_str(), path.as_str()));
            }
            if let Some((_, leaf)) = name.rsplit_once('.') {
                let mut matches = self.namespaces.iter().filter(|(key, _)|
                    key.rsplit('.').next() == Some(leaf));
                if let Some((key, path)) = matches.next() {
                    if matches.next().is_some() {
                        return Err(error("E_DUPLICATE", "ambiguous namespace final-component match"));
                    }
                    return Ok((key.as_str(), path.as_str()));
                }
            }
            return Err(error("E_UNBOUND", format!("namespace '{name}' is not exported")));
        }
        if let Some(subpath) = selector.strip_prefix(self.name.as_str()).and_then(|s| s.strip_prefix('/')) {
            if !self.name.starts_with('@') {
                return Err(error("E_UNSUPPORTED", "legacy package subpaths require explicit registry identity"));
            }
            return self.exported_subpath(subpath);
        }
        Err(error("E_UNSUPPORTED", "external packages require an authenticated dependency resolver"))
    }
    fn check_provider(&self, path: &str, source: &str) -> R<()> {
        let Some((name, _)) = self.namespaces.iter().find(|(_, entry)| entry.as_str() == path) else { return Ok(()); };
        if name == "default" {
            let tokens = crate::lexer::lex(source)?;
            let word = |i: usize, text: &str| matches!(tokens.get(i).map(|t| &t.tok), Some(crate::lexer::Tok::Ident(s)) if s == text);
            if word(0, "use") && !(word(1, "default") && word(2, "namespace")) {
                return Err(error("E_MANIFEST", format!("'{path}' is the default namespace, so its header is 'use default namespace;' or none")));
            }
            return Ok(());
        }
        let declared = linker::declared_namespace(source, path)?;
        if declared.as_deref() != Some(name.as_str()) {
            return Err(error("E_MANIFEST", format!("namespace '{name}' provider '{path}' has a different or absent namespace header")));
        }
        Ok(())
    }
}

/// Recognize only the closed local project schema v1 profile. This is not
/// a general TOML parser: no nonempty import paths, alternate roots, entry
/// points or build profiles are silently ignored. Existing identity checks
/// are shared with the legacy package format.
fn parse_project_v1(manifest: &str) -> R<PackageManifest> {
    let mut section = "";
    let mut tables = BTreeSet::new();
    let mut keys = BTreeSet::new();
    let mut name = None;
    let mut version = None;
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.starts_with('[') {
            section = match line {
                "[project]" => "project",
                "[source]" => "source",
                "[entrypoints]" => "entrypoints",
                "[build]" => "build",
                _ => return Err(error("E_MANIFEST", "unsupported project v1 table")),
            };
            if !tables.insert(section) {
                return Err(error("E_MANIFEST", "duplicate project v1 table"));
            }
            continue;
        }
        let (key, raw_value) = line.split_once('=')
            .ok_or_else(|| error("E_MANIFEST", "expected project v1 key=value"))?;
        let key = key.trim();
        if !keys.insert((section, key)) {
            return Err(error("E_MANIFEST", "duplicate project v1 key"));
        }
        let value = raw_value.trim();
        match (section, key) {
            ("", "schema_version") if manifest_string(value)? == "1" => {},
            ("project", "name") => name = Some(manifest_string(value)?.to_string()),
            ("project", "version") => version = Some(manifest_string(value)?.to_string()),
            ("project", "root") if manifest_string(value)? == "." => {},
            ("source", "roots") if value == r#"["src"]"# => {},
            ("source", "import_paths") if value == "[]" => {},
            ("entrypoints", "main") if manifest_string(value)? == "src/main.atto" => {},
            ("build", "library_profile") if manifest_string(value)? == "std" => {},
            _ => return Err(error("E_MANIFEST", "unsupported project v1 key or value")),
        }
    }
    if keys.len() != 8 || tables.len() != 4 {
        return Err(error("E_MANIFEST", "incomplete project v1 manifest"));
    }
    let name = name.ok_or_else(|| error("E_MANIFEST", "missing project name"))?;
    let version = version.ok_or_else(|| error("E_MANIFEST", "missing project version"))?;
    if !package_name_ok(&name) || !version_ok(&version) || name.len() + version.len() + 1 > 128 {
        return Err(error("E_MANIFEST", "invalid package name, version or identity length"));
    }
    Ok(PackageManifest {
        name, version, namespaces: BTreeMap::new(), exports: BTreeMap::new(), dependencies: BTreeMap::new(), sources: BTreeSet::new(), project_v1: true,
    })
}

/// Strict bounded TOML subset, retaining existing [package] manifests.
/// Keys are bare identifiers or quoted literal keys; no escape expansion,
/// dotted TOML keys, arrays, inline tables, duplicate tables or unknown fields.
pub fn parse_package_manifest(manifest: &str) -> R<PackageManifest> {
    if manifest.len() > MAX_MANIFEST || !manifest.bytes().all(|b| matches!(b, 9 | 13 | 10 | b' '..=b'~'))
        || manifest.split(char::from(10)).any(|line| line.strip_suffix(char::from(13)).unwrap_or(line).contains(char::from(13)))
        || manifest.ends_with(char::from(13)) {
        return Err(error("E_MANIFEST", "manifest exceeds budget or contains unsupported bytes"));
    }
    // Dispatch only on an initial schema_version key; malformed variants
    // remain fail closed rather than falling back to legacy parsing.
    if manifest.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with('#'))
        .and_then(|line| line.split_once('=')).is_some_and(|(key, _)| key.trim() == "schema_version") {
        return parse_project_v1(manifest);
    }
    let mut section = "";
    let mut tables = BTreeSet::new();
    let (mut name, mut version): (Option<String>, Option<String>) = (None, None);
    let mut namespaces = BTreeMap::new();
    let mut exports = BTreeMap::new();
    let mut dependencies = BTreeMap::new();
    let mut sources = BTreeSet::new();
    for (i, raw) in manifest.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.starts_with('[') {
            section = match line {
                "[package]" => "package", "[namespaces]" => "namespaces", "[exports]" => "exports",
                "[dependencies]" => "dependencies", "[sources]" => "sources",
                _ => return Err(error("E_MANIFEST", format!("unsupported table at line {}", i + 1))),
            };
            if !tables.insert(section) { return Err(error("E_MANIFEST", "duplicate manifest table")); }
            continue;
        }
        let (key, value) = line.split_once('=')
            .ok_or_else(|| error("E_MANIFEST", format!("expected key=value at line {}", i + 1)))?;
        let key = key.trim();
        let quoted = key.starts_with('"');
        let key = if quoted {
            key.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                .ok_or_else(|| error("E_MANIFEST", "malformed quoted manifest key"))?
        } else { key };
        if section == "dependencies" {
            // An unquoted key cannot hold a package name.
            let entry = package_graph::parse_dependency(key, value)?;
            if dependencies.len() >= package_graph::MAX_PACKAGES || dependencies.insert(key.to_string(), entry).is_some() {
                return Err(error("E_PACKAGE_MANIFEST", format!("dependency '{key}' is listed twice, or there are too many")));
            }
            continue;
        }
        let value = manifest_string(value)?;
        match section {
            "sources" => {
                package_graph::check_source(key, value)?;
                if sources.len() >= package_graph::MAX_PACKAGES || !sources.insert(key.to_string()) {
                    return Err(error("E_PACKAGE_MANIFEST", format!("source '{key}' is listed twice, or there are too many")));
                }
            },
            "package" => match key {
                "name" if name.is_none() => name = Some(value.to_string()),
                "version" if version.is_none() => version = Some(value.to_string()),
                _ => return Err(error("E_MANIFEST", "unknown or duplicate package key")),
            },
            "namespaces" => {
                if (key != "default" && !namespace_name_ok(key)) || (!quoted && key.contains('.')) {
                    return Err(error("E_MANIFEST", "invalid namespace export name; quote dotted keys"));
                }
                let path = namespace_entry(value)?;
                if namespaces.len() >= MAX_FILES || namespaces.values().any(|prior| prior == &path)
                    || namespaces.insert(key.to_string(), path).is_some() {
                    return Err(error("E_MANIFEST", "duplicate namespace name, provider path or excessive namespace exports"));
                }
            },
            "exports" => {
                if !quoted || key.len() > 256 || key.split('/').count() > 16
                    || !key.split('/').all(package_segment) || !namespace_name_ok(value)
                    || exports.len() >= MAX_FILES || exports.insert(key.to_string(), value.to_string()).is_some() {
                    return Err(error("E_MANIFEST", "invalid, duplicate or excessive public subpath"));
                }
            },
            _ => return Err(error("E_MANIFEST", "manifest key outside supported table")),
        }
    }
    let name = name.ok_or_else(|| error("E_MANIFEST", "missing [package].name"))?;
    let version = version.ok_or_else(|| error("E_MANIFEST", "missing [package].version"))?;
    if !package_name_ok(&name) || !version_ok(&version) || name.len() + version.len() + 1 > 128 {
        return Err(error("E_MANIFEST", "invalid package name, version or identity length"));
    }
    if exports.values().any(|name| !namespaces.contains_key(name)) {
        return Err(error("E_MANIFEST", "public subpath must reference a declared namespace"));
    }
    Ok(PackageManifest { name, version, namespaces, exports, dependencies, sources, project_v1: false })
}

pub fn parse_package_identity(manifest: &str) -> R<String> {
    Ok(parse_package_manifest(manifest)?.identity())
}

/// One package's folder. Linux reads through directory handles, so no file is
/// opened again by path after it was checked. Other systems check the path and
/// then open it, which does not hold against someone replacing files meanwhile.
struct PackageFolder {
    path: PathBuf,
    /// SHA-256 of every file of a locked package, which its lock entry covers.
    locked: Option<BTreeMap<String, [u8; 32]>>,
    #[cfg(target_os = "linux")]
    handle: crate::secure_fs::LockedRoot,
}

impl PackageFolder {
    fn open(root: &Path) -> R<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self { handle: crate::secure_fs::LockedRoot::open(root)?, path: root.to_path_buf(), locked: None });
        #[cfg(not(target_os = "linux"))]
        {
            let meta = fs::symlink_metadata(root).map_err(|e| io_error("cannot inspect package root", e))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(error("E_IMPORT_PATH", "package root must be a directory, not a symlink"));
            }
            let path = fs::canonicalize(root).map_err(|e| io_error("cannot canonicalize package root", e))?;
            Ok(Self { path, locked: None })
        }
    }

    fn manifest(&self) -> R<String> {
        let text = self.read_manifest()?;
        self.check_digest(".atto.pkg.toml", &text)?;
        Ok(text)
    }

    /// What is compiled must be what the lock's digest was checked against.
    fn check_digest(&self, relative: &str, text: &str) -> R<()> {
        match &self.locked {
            Some(files) if files.get(relative) != Some(&crate::sha256::sha256(text.as_bytes())) =>
                Err(error("E_PACKAGE_DIGEST", format!("'{relative}' of the locked package in '{}' changed during the build", self.path.display()))),
            _ => Ok(()),
        }
    }

    fn read_manifest(&self) -> R<String> {
        #[cfg(target_os = "linux")]
        return self.handle.read(".atto.pkg.toml", MAX_MANIFEST, "E_MANIFEST");
        #[cfg(not(target_os = "linux"))]
        {
            let path = self.path.join(".atto.pkg.toml");
            let meta = fs::symlink_metadata(&path).map_err(|e| io_error("missing .atto.pkg.toml", e))?;
            if !meta.is_file() || meta.file_type().is_symlink() || meta.len() as usize > MAX_MANIFEST {
                return Err(error("E_MANIFEST", "manifest must be a bounded, regular non-symlink file"));
            }
            fs::read_to_string(&path).map_err(|e| io_error("cannot read .atto.pkg.toml", e))
        }
    }

    /// The package's source files, without those of a package inside it.
    fn sources(&self) -> R<Vec<String>> {
        let (mut out, mut folders, mut seen) = (Vec::new(), vec![String::new()], 0);
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(self.path.join(&folder)).map_err(|e| io_error("cannot list a package folder", e))? {
                let entry = entry.map_err(|e| io_error("cannot list a package folder", e))?;
                seen += 1;
                if seen > MAX_PACKAGE_ENTRIES {
                    return Err(error("E_SOURCE_LIMIT", format!(
                        "the package has more than {MAX_PACKAGE_ENTRIES} files and folders. Import the file that declares the name")));
                }
                let name = entry.file_name();
                // No import can name these, and a link is not followed.
                let Some(name) = name.to_str().filter(|name| !name.starts_with('.')) else { continue };
                let kind = entry.file_type().map_err(|e| io_error("cannot inspect a package file", e))?;
                let path = format!("{folder}{name}");
                if kind.is_dir() {
                    if !entry.path().join(".atto.pkg.toml").exists() { folders.push(path + "/"); }
                } else if kind.is_file() && linker::path_ok(&path) {
                    out.push(path);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    fn source(&self, relative: &str) -> R<String> {
        let text = self.read_source(relative)?;
        self.check_digest(relative, &text)?;
        Ok(text)
    }

    fn read_source(&self, relative: &str) -> R<String> {
        if let Some(nested) = crate::project_root_import::nested_package(&self.path, Path::new(relative)) {
            return Err(error("E_IMPORT_PATH", format!(
                "'{relative}' is in the package '{}'. List it in [dependencies] and import it with pkg", nested.display())));
        }
        #[cfg(target_os = "linux")]
        return self.handle.read(relative, crate::SOURCE_CAP, "E_IMPORT_PATH");
        #[cfg(not(target_os = "linux"))]
        {
            let physical = checked_path(&self.path, relative)?;
            crate::project_root_import::require_exact_spelling(&self.path, Path::new(relative))
                .map_err(|e| error("E_IMPORT_PATH", e.to_string()))?;
            let size = fs::metadata(&physical)
                .map_err(|e| io_error("cannot inspect package source", e))?
                .len();
            if size > crate::SOURCE_CAP as u64 {
                return Err(error("E_SOURCE_LIMIT", "source file exceeds browser compiler limit"));
            }
            let src = fs::read_to_string(&physical).map_err(|e| io_error("cannot read package source file", e))?;
            if src.len() > crate::SOURCE_CAP {
                return Err(error("E_SOURCE_LIMIT", "package source file is too large"));
            }
            Ok(src)
        }
    }
}

/// Verify every physical path component and containment, not just string
/// prefixes. No source read is permitted through a symlink or outside root.
#[cfg(not(target_os = "linux"))]
fn checked_path(root: &Path, relative: &str) -> R<PathBuf> {
    if !linker::path_ok(relative) {
        return Err(error("E_IMPORT_PATH", "noncanonical package source path"));
    }
    let mut candidate = root.to_path_buf();
    for component in relative.split('/') {
        candidate.push(component);
        let meta = fs::symlink_metadata(&candidate).map_err(|e| io_error("missing package source component", e))?;
        if meta.file_type().is_symlink() {
            return Err(error("E_IMPORT_PATH", "package source path includes a symbolic link"));
        }
    }
    let physical = fs::canonicalize(&candidate).map_err(|e| io_error("cannot canonicalize package source", e))?;
    if !physical.starts_with(root) || !physical.is_file() {
        return Err(error("E_IMPORT_PATH", "package source escapes root or is not a regular file"));
    }
    Ok(physical)
}

const MAX_LOCKED_BYTES: u64 = 256 * 1024 * 1024;

/// SHA-256 of every file below a locked package's folder. A symlink, a special
/// file or a name that a lock cannot hold is an error, and nothing is skipped.
fn file_digests(folder: &Path, prefix: &str, files: &mut BTreeMap<String, [u8; 32]>, bytes: &mut u64) -> R<()> {
    let bad = |why: String| error("E_PACKAGE_DIGEST", why);
    for entry in fs::read_dir(folder).map_err(|e| io_error("cannot list a locked package", e))? {
        let entry = entry.map_err(|e| io_error("cannot list a locked package", e))?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| bad(format!("a file name below '{}' is not UTF-8", folder.display())))?;
        let path = format!("{prefix}{name}");
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| io_error("cannot inspect a locked package", e))?;
        if meta.is_dir() {
            file_digests(&entry.path(), &format!("{path}/"), files, bytes)?;
        } else if meta.is_file() {
            *bytes += meta.len();
            if files.len() >= dependency_lock::MAX_TREE_FILES || *bytes > MAX_LOCKED_BYTES {
                return Err(bad(format!("the locked package in '{}' is too large to verify", folder.display())));
            }
            let content = fs::read(entry.path()).map_err(|e| io_error("cannot read a locked package", e))?;
            files.insert(path, crate::sha256::sha256(&content));
        } else {
            return Err(bad(format!("'{path}' of a locked package is a symlink or a special file")));
        }
    }
    Ok(())
}

/// Check a locked package's files before any of them is parsed.
fn verify_locked(found: &mut PackageFolder, pin: &LockedPackage) -> R<()> {
    let mut files = BTreeMap::new();
    file_digests(&found.path, "", &mut files, &mut 0)?;
    let digest = dependency_lock::tree_digest_of(&files).map_err(|d| error("E_PACKAGE_DIGEST", d.message))?;
    if digest != pin.tree_sha256 {
        return Err(error("E_PACKAGE_DIGEST", format!("the files of {} in '{}' differ from .atto.lock", pin.id(), found.path.display())));
    }
    found.locked = Some(files);
    Ok(())
}

/// The lock beside the root manifest, checked against the `.zpkg.lock` it names.
fn read_dependency_lock(root: &Path) -> R<Option<dependency_lock::Lock>> {
    let bad = |why: &str| error("E_PACKAGE_LOCK", format!(".atto.lock {why}"));
    let read = |name: &str| -> R<Option<Vec<u8>>> {
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= dependency_lock::MAX_LOCK_BYTES as u64 =>
                fs::read(&path).map(Some).map_err(|e| io_error("cannot read a lock", e)),
            Ok(_) => Err(error("E_PACKAGE_LOCK", format!("{name} must be a regular file of at most 256 KiB"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error("cannot inspect a lock", e)),
        }
    };
    let Some(bytes) = read(".atto.lock")? else { return Ok(None) };
    let text = String::from_utf8(bytes).map_err(|_| bad("is not UTF-8"))?;
    let lock = dependency_lock::parse(&text).map_err(|d| bad(&format!("is not valid: {}", d.message)))?;
    match (&lock.uses_sha256, read(".zpkg.lock")?) {
        (None, None) => Ok(Some(lock)),
        (None, Some(_)) => Err(bad("is out of date: it does not name the .zpkg.lock beside it")),
        (Some(_), None) => Err(bad("names a .zpkg.lock that does not exist")),
        (Some(want), Some(bytes)) if *want == crate::sha256::hex_digest(&bytes) => Ok(Some(lock)),
        (Some(_), Some(_)) => Err(bad("is out of date: .zpkg.lock changed after it was made")),
    }
}

/// Follow one link of the user's dependency folder, `$ATTO_HOME/deps` or
/// `~/.atto/deps`. Only the last component may be a link, and the folder is
/// never searched for another version. The lock's digest decides what is used.
fn installed_folder(link: &str) -> R<Option<PackageFolder>> {
    let bad = |why: &str| error("E_PACKAGE_LOCK", format!("cannot find the dependency folder: {why}"));
    let home = match std::env::var_os("ATTO_HOME") {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| bad("neither ATTO_HOME nor HOME is set"))?).join(".atto"),
    };
    if !home.is_absolute() { return Err(bad("ATTO_HOME is not an absolute path")); }
    let mut at = home.join("deps");
    let mut parts = link.split('/').peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(meta) if parts.peek().is_some() && !meta.is_dir() =>
                return Err(error("E_PACKAGE_LOCK", format!("'{}' must be a real folder", at.display()))),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error("cannot inspect the dependency folder", e)),
        }
    }
    match fs::canonicalize(&at) {
        Ok(folder) => PackageFolder::open(&folder).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error("cannot follow a link in the dependency folder", e)),
    }
}

/// The folder of a dependency, or `None` when it holds no package. None of the
/// components that the manifest or lock named may be a symlink, and each must
/// have the letter case that is on disk.
fn dependency_folder(folder: &str, named: usize) -> R<Option<PackageFolder>> {
    let path = Path::new(folder);
    let mut above = path;
    for _ in 0..named { above = above.parent().unwrap_or(above); }
    let below = path.strip_prefix(above).unwrap_or(path);
    let mut at = above.to_path_buf();
    for part in below.components() {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(meta) if meta.file_type().is_symlink() =>
                return Err(error("E_PACKAGE_MANIFEST", format!("the dependency folder '{}' is a symlink", at.display()))),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => return Ok(None),
            Err(e) => return Err(io_error("cannot inspect a dependency folder", e)),
        }
    }
    crate::project_root_import::require_exact_spelling(above, below)
        .map_err(|e| error("E_PACKAGE_MISSING", format!("dependency folder '{folder}': {e}")))?;
    match fs::symlink_metadata(path.join(".atto.pkg.toml")) {
        Ok(_) => PackageFolder::open(path).map(Some),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => Ok(None),
        Err(e) => Err(io_error("cannot inspect a dependency's manifest", e)),
    }
}

/// Read only the entry and reachable import graph, never scan unrelated
/// directories. Every path is checked against the root of the package that
/// contains it. `[dependencies]` may name other folders; the whole graph is
/// checked before any source is read.
pub fn compile_package(root: &Path, entry: &str) -> R<Vec<u8>> {
    compile_package_with_warnings(root, entry, &mut Vec::new())
}

/// Like `compile_package`. Each entry that it adds to `warnings` is one line for
/// the user, also when the program then does not compile.
pub fn compile_package_with_warnings(root: &Path, entry: &str, warnings: &mut Vec<String>) -> R<Vec<u8>> {
    compile_package_impl(root, entry, None, warnings).map_err(package_graph::readable)
}

fn compile_package_impl(root: &Path, entry: &str, pins: Option<&LockedSources>, warnings: &mut Vec<String>) -> R<Vec<u8>> {
    let _session = crate::attributes::session();
    if !linker::path_ok(entry) {
        return Err(error("E_IMPORT_PATH", "entry path must be canonical and package-relative"));
    }
    let own = PackageFolder::open(root)?;
    let manifest = own.manifest()?;
    if let Some(pins) = pins {
        if crate::sha256::hex_digest(manifest.as_bytes()) != pins.manifest_sha256 {
            return Err(error("E_LOCK_HASH", "package manifest does not match authenticated lock digest"));
        }
    }
    let metadata = parse_package_manifest(&manifest)?;
    // The pins cover this package's files only.
    if pins.is_some() { metadata.refuse_dependencies()?; }
    metadata.check_project_entry(entry)?;
    let name = metadata.name.clone();
    // A locked source snapshot has its own lock and no dependencies.
    let lock = if pins.is_some() { None } else { read_dependency_lock(&own.path)? };
    let folder = if metadata.dependencies.is_empty() { String::new() } else {
        fs::canonicalize(&own.path).map_err(|e| io_error("cannot canonicalize package root", e))?
            .to_str().ok_or_else(|| error("E_IMPORT_PATH", "non-UTF8 package folder"))?
            .replace(std::path::MAIN_SEPARATOR, "/")
    };
    let mut folders = BTreeMap::from([(name, own)]);
    let graph = PackageGraph::resolve(&folder, metadata, lock.as_ref(), &mut |Place { folder: at, named, locked }| {
        let found = match at.strip_prefix("deps:") {
            Some(link) => installed_folder(link)?,
            None => dependency_folder(at, named)?,
        };
        let Some(mut found) = found else { return Ok(None) };
        if let Some(pin) = locked { verify_locked(&mut found, pin)?; }
        let manifest = parse_package_manifest(&found.manifest()?)
            .map_err(|d| error(d.code, format!("{at}/.atto.pkg.toml: {}", d.message)))?;
        folders.insert(manifest.name.clone(), found);
        Ok(Some(manifest))
    }).map_err(|d| d.in_file(".atto.pkg.toml"))?;
    warnings.extend(graph.warnings());
    let load = |linked: &str| {
        let (owner, relative) = graph.owner(linked);
        let src = folders.get(&owner.manifest.name)
            .ok_or_else(|| error("E_INTERNAL", "a checked package has no folder"))?
            .source(relative)?;
        if let Some(pins) = pins {
            let want = pins
                .files
                .get(relative)
                .ok_or_else(|| error("E_LOCK_HASH", format!("missing pinned source digest for '{relative}'")))?;
            if crate::sha256::hex_digest(src.as_bytes()) != *want {
                return Err(error(
                    "E_LOCK_HASH",
                    format!("source content changed after trusted lock for '{relative}'"),
                ));
            }
        }
        Ok(src)
    };
    // Only the pinned files exist for a locked build.
    let list = |package: &str| -> R<Vec<String>> {
        match pins {
            Some(pins) => Ok(pins.files.keys().cloned().collect()),
            None => folders.get(package).ok_or_else(|| error("E_INTERNAL", "a checked package has no folder"))?.sources(),
        }
    };
    compile_with_namespaces(&graph, entry, load, list, |loaded| match pins {
        Some(pins) if pins.files.len() != loaded.len() =>
            Err(error("E_LOCK_HASH", "trusted lockfile contains unexpected/unreachable source pins")),
        _ => Ok(()),
    })
}

/// Compile an editable, unpinned local project snapshot. The manifest names
/// only this project; no registry, disk, or URL dependency authority exists.
pub(crate) fn compile_local_snapshot(
    metadata: &PackageManifest,
    entry: &str,
    mut load: impl FnMut(&str) -> R<String>,
) -> R<Vec<u8>> {
    let _session = crate::attributes::session();
    metadata.refuse_dependencies()?;
    metadata.check_project_entry(entry)?;
    let source = load(entry)?;
    // Resolve the entry's compiler-owned imports against the registry.
    // Provider source must not gain access to the entry's builtin modules
    // after the linker combines the graph.
    let (source, builtin_modules) = crate::library::expand_project_entry(&source)?;
    let graph = PackageGraph::resolve("", metadata.clone(), None, &mut |_| Ok(None))?;
    // No folder can be listed here, so only imported files share their names.
    compile_with_namespaces(&graph, entry, |path| {
        if path == entry {
            return Ok(source.clone());
        }
        let provider = load(path)?;
        if !builtin_modules.is_empty() {
            for token in crate::lexer::lex(&provider)? {
                if matches!(&token.tok, crate::lexer::Tok::Ident(name) if builtin_modules.contains(name)) {
                    return Err(Diagnostic::new(token.pos, "E_VISIBILITY",
                        "provider cannot access a builtin imported by the entry"));
                }
            }
        }
        Ok(provider)
    }, |_| Ok(Vec::new()), |_| Ok(()))
}

/// Files that a program was compiled from, and the digests of their bytes.
#[derive(Default)]
struct Loaded { files: BTreeMap<String, String>, digests: BTreeMap<String, String> }

/// Compile what the entry reaches by imports. If that fails, look for files of
/// the same namespaces that declare what is missing (atto-spec
/// 2026-12-31-same-namespace-access) and compile the larger program.
/// `load` gets linked paths, `list` a package name; `accept` sees the files
/// that are about to be compiled.
fn compile_with_namespaces(
    graph: &PackageGraph,
    entry: &str,
    mut load: impl FnMut(&str) -> R<String>,
    mut list: impl FnMut(&str) -> R<Vec<String>>,
    accept: impl Fn(&BTreeMap<String, String>) -> R<()>,
) -> R<Vec<u8>> {
    let mut loaded = Loaded::default();
    load_package_graph(graph, vec![entry.to_owned()], &mut loaded, &mut load)?;
    let files = namespace_units::open_package_marks(&loaded.files, entry, graph)?;
    namespace_units::check_names(&files, graph)?;
    namespace_units::check_extension_owners(&files, graph)?;
    let first = match accept(&loaded.files).and_then(|()| compile_package_graph(graph, entry, &files, &loaded.digests, None)) {
        Ok(guest) => return Ok(guest),
        Err(first) => first,
    };
    let siblings = load_siblings(graph, &mut loaded, &mut load, &mut list)?;
    let also = |mut d: Diagnostic| {
        if !siblings.is_empty() { d.message = format!("{} (also read for the namespace: {})", d.message, siblings.join(", ")); }
        d
    };
    let files = namespace_units::open_package_marks(&loaded.files, entry, graph).map_err(also)?;
    namespace_units::check_names(&files, graph).map_err(also)?;
    namespace_units::check_extension_owners(&files, graph).map_err(also)?;
    let Some(joined) = namespace_units::join(&files, entry, graph, &first).map_err(also)? else { return Err(first) };
    if crate::borrow_export::enabled() {
        return Err(error("E_UNSUPPORTED", "borrow facts are not recorded yet for a program that uses names of its namespace without an import"));
    }
    accept(&loaded.files)?;
    compile_package_graph(graph, entry, &joined.files, &loaded.digests, Some(&joined.entry_names))
        .map_err(|d| also(joined.original(d)))
}

/// Add the files whose declarations the loaded ones use without an import, and
/// what those need. Returns their paths.
fn load_siblings(
    graph: &PackageGraph,
    loaded: &mut Loaded,
    load: &mut impl FnMut(&str) -> R<String>,
    list: &mut impl FnMut(&str) -> R<Vec<String>>,
) -> R<Vec<String>> {
    let mut candidates: BTreeMap<String, Vec<(String, namespace_units::Names)>> = BTreeMap::new();
    let mut pending: Vec<String> = loaded.files.keys().cloned().collect();
    let mut added = Vec::new();
    while let Some(user) = pending.pop() {
        let metadata = &graph.owner(&user).0.manifest;
        let package = metadata.name.clone();
        if !candidates.contains_key(&package) {
            // A file that cannot be read has no known names, and an import of
            // it reports why.
            let files = list(&package)?.into_iter().filter_map(|file| {
                let path = graph.linked_path(&package, &file);
                let source = crate::package_imports::lower(&load(&path).ok()?, &path, graph).ok()?;
                let source = linker::resolve_manifest_imports(&source, &path, metadata).ok()?;
                let names = namespace_units::Names::read(&path, &source, graph).ok()?;
                Some((path, names))
            }).collect();
            candidates.insert(package.clone(), files);
        }
        let names = namespace_units::Names::read(&user, &loaded.files[&user], graph)?;
        for (path, other) in &candidates[&package] {
            if loaded.files.contains_key(path) || !names.need(other) { continue; }
            let before: BTreeSet<String> = loaded.files.keys().cloned().collect();
            load_package_graph(graph, vec![path.clone()], loaded, load)?;
            pending.extend(loaded.files.keys().filter(|file| !before.contains(*file)).cloned());
            added.push(path.clone());
        }
    }
    Ok(added)
}

/// `load` gets linked paths: see `PackageGraph::linked_path`.
fn load_package_graph(
    graph: &PackageGraph,
    mut pending: Vec<String>,
    Loaded { files: loaded, digests }: &mut Loaded,
    load: &mut impl FnMut(&str) -> R<String>,
) -> R<()> {
    while let Some(relative) = pending.pop() {
        let (owner, own_path) = graph.owner(&relative);
        let metadata = &owner.manifest;
        metadata.check_project_source(own_path)?;
        if loaded.contains_key(&relative) {
            continue;
        }
        if loaded.len() >= MAX_FILES {
            return Err(error("E_SOURCE_LIMIT", "too many reachable package source files"));
        }
        let original = load(&relative)?;
        if crate::borrow_export::enabled() {
            digests.insert(relative.clone(), crate::sha256::hex_digest(original.as_bytes()));
        }
        let here = |d: Diagnostic| d.in_file(&relative);
        let src = crate::package_imports::lower(&original, &relative, graph).map_err(here)?;
        let src = linker::resolve_manifest_imports(&src, &relative, metadata).map_err(here)?;
        metadata.check_provider(own_path, &src).map_err(here)?;
        for child in linker::import_paths(&src, &relative).map_err(here)? {
            // Compiler-embedded allocation libraries never live in the
            // caller's writable package tree or authenticated lockfile.
            if child.starts_with("__atto_builtin/alloc/") { continue; }
            pending.push(child);
        }
        loaded.insert(relative, src);
    }
    Ok(())
}

fn compile_package_graph(
    graph: &PackageGraph,
    entry: &str,
    loaded: &BTreeMap<String, String>,
    digests: &BTreeMap<String, String>,
    joined: Option<&BTreeMap<String, BTreeSet<String>>>,
) -> R<Vec<u8>> {
    let identities: BTreeMap<&str, String> = graph.packages.iter()
        .map(|(name, package)| (name.as_str(), package.manifest.identity())).collect();
    let units: Vec<LinkUnit<'_>> = loaded
        .iter()
        .map(|(path, source)| LinkUnit {
            path,
            source,
            package: &identities[graph.owner(path).0.manifest.name.as_str()],
        })
        .collect();
    match joined {
        Some(names) => linker::compile_joined(entry, &units, digests, names),
        None => linker::compile_linked_with_digests(entry, &units, digests),
    }
}

/// Discover the *nearest* package manifest above an entry file and return its
/// canonical root plus canonical relative entry path. This is opt-in host-only
/// behavior, not an implicit side effect of compile(source).
pub fn discover_package_root(entry: &Path) -> R<(PathBuf, String)> {
    use std::path::Component;
    let absolute = if entry.is_absolute() {
        entry.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| io_error("cannot inspect current directory", e))?
            .join(entry)
    };
    // Do not traverse user-supplied path aliases or symlink components before
    // determining the physical package root. Absolute and relative canonical
    // spellings are supported; '../' input paths are deliberately rejected.
    let mut prefix = PathBuf::new();
    for item in absolute.components() {
        match item {
            Component::ParentDir => return Err(error("E_IMPORT_PATH", "entry path may not contain parent-directory traversal")),
            Component::CurDir => continue,
            _ => prefix.push(item.as_os_str()),
        }
        if prefix.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(&prefix) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(error("E_IMPORT_PATH", "entry path contains a symbolic link"));
            }
            Ok(_) => {}
            Err(e) => return Err(io_error("cannot inspect entry path component", e)),
        }
    }
    let physical = fs::canonicalize(&absolute).map_err(|e| io_error("cannot canonicalize package entry", e))?;
    if !physical.is_file() {
        return Err(error("E_IMPORT_PATH", "package entry is not a regular source file"));
    }
    let mut current = physical
        .parent()
        .ok_or_else(|| error("E_IMPORT_PATH", "package entry has no parent directory"))?;
    for _ in 0..MAX_MANIFEST_ANCESTORS {
        let marker = current.join(".atto.pkg.toml");
        match fs::symlink_metadata(&marker) {
            Ok(_) => {
                let relative = physical
                    .strip_prefix(current)
                    .map_err(|_| error("E_IMPORT_PATH", "entry escapes discovered package"))?
                    .to_str()
                    .ok_or_else(|| error("E_IMPORT_PATH", "non-UTF8 package relative entry path"))?
                    .replace(std::path::MAIN_SEPARATOR, "/");
                if !linker::path_ok(&relative) {
                    return Err(error("E_IMPORT_PATH", "discovered entry path is not a canonical Atto source"));
                }
                return Ok((current.to_path_buf(), relative));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_error("cannot inspect ancestor package manifest", e)),
        }
        current = current
            .parent()
            .ok_or_else(|| error("E_MANIFEST", "no .atto.pkg.toml above the entry source"))?;
    }
    Err(error("E_MANIFEST", "package root discovery exceeded ancestor budget"))
}

/// Find the nearest manifest and compile through the same checked local
/// resolver used by explicit --package-root. No implicit dependency registry.
pub fn compile_discovered(entry: &Path) -> R<Vec<u8>> {
    compile_discovered_with_warnings(entry, &mut Vec::new())
}

/// Like `compile_discovered`; see `compile_package_with_warnings`.
pub fn compile_discovered_with_warnings(entry: &Path, warnings: &mut Vec<String>) -> R<Vec<u8>> {
    let (root, relative) = discover_package_root(entry)?;
    compile_package_with_warnings(&root, &relative, warnings)
}

/// A small, non-registry, SHA-256-verified local source lock. Authenticity
/// comes ONLY from a trusted expected lockfile digest supplied by the caller;
/// an unsigned lockfile stored alongside mutable sources is not a trust root.
#[derive(Clone, Debug)]
struct LockedSources {
    manifest_sha256: String,
    files: BTreeMap<String, String>,
}
fn valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|x| x.is_ascii_digit() || (b'a'..=b'f').contains(&x))
}
fn lock_string(s: &str) -> R<String> {
    let x = s.trim();
    if x.len() < 2 || !x.starts_with('"') || !x.ends_with('"') || x[1..x.len() - 1].contains('"') || x[1..x.len() - 1].contains('\\') {
        return Err(error("E_LOCK", "source lockfile values must be simple quoted strings"));
    }
    Ok(x[1..x.len() - 1].to_string())
}
fn parse_source_lock(contents: &str) -> R<LockedSources> {
    if contents.len() > MAX_MANIFEST * 4 || contents.contains('\0') {
        return Err(error("E_LOCK", "source lockfile exceeds budget or contains NUL"));
    }
    let mut phase = 0;
    let mut manifest = None;
    let mut files = BTreeMap::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line {
            "[lock]" if phase == 0 => {
                phase = 1;
                continue;
            }
            "[files]" if phase == 1 => {
                phase = 2;
                continue;
            }
            _ if line.starts_with('[') => return Err(error("E_LOCK", "unexpected or duplicate lock section")),
            _ => {}
        }
        let (key, value) = line.split_once('=').ok_or_else(|| error("E_LOCK", "expected lockfile key=value"))?;
        let value = lock_string(value)?;
        if !valid_sha256(&value) {
            return Err(error("E_LOCK", "SHA-256 source digest must be 64 lowercase hex characters"));
        }
        if phase == 1 && key.trim() == "manifest_sha256" && manifest.is_none() {
            manifest = Some(value);
        } else if phase == 2 {
            let path = lock_string(key)?;
            if !linker::path_ok(&path) {
                return Err(error("E_LOCK", "lockfile source path is not canonical"));
            }
            if files.len() >= MAX_FILES || files.insert(path, value).is_some() {
                return Err(error("E_LOCK", "duplicate or excessive source locks"));
            }
        } else {
            return Err(error("E_LOCK", "unknown or duplicate trusted lock key"));
        }
    }
    Ok(LockedSources {
        manifest_sha256: manifest.ok_or_else(|| error("E_LOCK", "missing manifest digest"))?,
        files,
    })
}

/// Hash-authenticated bounded source snapshot. The *expected lock SHA-256*
/// MUST arrive over an independently trusted channel. A caller who accepts
/// an arbitrary lock digest read from the same untrusted directory has no
/// authentication. Files are still loaded through the Linux FD-rooted
/// resolver and are content-pinned before linking.
pub fn compile_package_locked(root: &Path, entry: &str, expected_lock_sha256: &str) -> R<Vec<u8>> {
    if !valid_sha256(expected_lock_sha256) {
        return Err(error("E_LOCK", "expected trusted lock digest must be a lowercase SHA-256"));
    }
    #[cfg(target_os = "linux")]
    let lock_text = crate::secure_fs::LockedRoot::open(root)?.read(".atto.pkg.lock", MAX_MANIFEST * 4, "E_LOCK")?;
    #[cfg(not(target_os = "linux"))]
    let lock_text = {
        let physical = fs::canonicalize(root).map_err(|e| io_error("cannot canonicalize lockfile root", e))?;
        let file = physical.join(".atto.pkg.lock");
        let meta = fs::symlink_metadata(&file).map_err(|e| io_error("cannot inspect lockfile", e))?;
        if !meta.is_file() || meta.file_type().is_symlink() || meta.len() as usize > MAX_MANIFEST * 4 {
            return Err(error("E_LOCK", "source lockfile is not a regular bounded file"));
        }
        fs::read_to_string(file).map_err(|e| io_error("cannot read source lockfile", e))?
    };
    if crate::sha256::hex_digest(lock_text.as_bytes()) != expected_lock_sha256 {
        return Err(error("E_LOCK_HASH", "source lockfile does not match trusted SHA-256"));
    }
    let pins = parse_source_lock(&lock_text)?;
    compile_package_impl(root, entry, Some(&pins), &mut Vec::new())
}

/// Immutable source input supplied by a caller holding an authenticated lock.
#[derive(Clone, Copy, Debug)]
pub struct SnapshotSource<'a> {
    pub path: &'a str,
    pub source: &'a str,
}

/// Compile a complete, hash-authenticated source graph without filesystem IO.
/// The caller must independently authenticate the expected SHA-256 lock hash.
/// Every provided source must be reachable from the entry and pinned by the
/// lock. This avoids filesystem TOCTOU within the compiler itself.
pub fn compile_locked_snapshot(
    entry: &str,
    manifest: &str,
    lockfile: &str,
    expected_lock_sha256: &str,
    inputs: &[SnapshotSource<'_>],
) -> R<Vec<u8>> {
    let _session = crate::attributes::session();
    if !linker::path_ok(entry) {
        return Err(error("E_IMPORT_PATH", "snapshot entry path is not canonical"));
    }
    if !valid_sha256(expected_lock_sha256) {
        return Err(error("E_LOCK", "trusted snapshot digest must be lowercase SHA-256"));
    }
    if crate::sha256::hex_digest(lockfile.as_bytes()) != expected_lock_sha256 {
        return Err(error("E_LOCK_HASH", "snapshot lockfile digest mismatch"));
    }
    let pins = parse_source_lock(lockfile)?;
    if crate::sha256::hex_digest(manifest.as_bytes()) != pins.manifest_sha256 {
        return Err(error("E_LOCK_HASH", "snapshot manifest content mismatch"));
    }
    let metadata = parse_package_manifest(manifest)?;
    metadata.refuse_dependencies()?;
    metadata.check_project_entry(entry)?;
    let identity = metadata.identity();
    if inputs.is_empty() || inputs.len() > MAX_FILES || inputs.len() != pins.files.len() {
        return Err(error("E_LOCK_HASH", "snapshot file count differs from trusted lock"));
    }
    let mut sources = BTreeMap::new();
    for input in inputs {
        metadata.check_project_source(input.path)?;
        if !linker::path_ok(input.path) {
            return Err(error("E_IMPORT_PATH", "snapshot source path is not canonical"));
        }
        if input.source.len() > crate::SOURCE_CAP {
            return Err(error("E_SOURCE_LIMIT", "snapshot source exceeds compiler limit"));
        }
        let want = pins
            .files
            .get(input.path)
            .ok_or_else(|| error("E_LOCK_HASH", format!("untrusted snapshot source '{}'", input.path)))?;
        if crate::sha256::hex_digest(input.source.as_bytes()) != *want {
            return Err(error(
                "E_LOCK_HASH",
                format!("snapshot source content mismatch for '{}'", input.path),
            ));
        }
        let source = linker::resolve_manifest_imports(input.source, input.path, &metadata)?;
        metadata.check_provider(input.path, &source)?;
        if sources.insert(input.path, source).is_some() {
            return Err(error("E_DUPLICATE", "duplicate snapshot source path"));
        }
    }
    if sources.len() != pins.files.len() {
        return Err(error("E_LOCK_HASH", "missing snapshot source"));
    }
    let mut seen = BTreeSet::new();
    let mut pending = vec![entry.to_string()];
    while let Some(path) = pending.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if seen.len() > MAX_FILES {
            return Err(error("E_SOURCE_LIMIT", "snapshot graph too large"));
        }
        let source = sources
            .get(path.as_str())
            .ok_or_else(|| error("E_LOCK_HASH", format!("snapshot omitted reachable source '{path}'")))?;
        for child in linker::import_paths(source, &path)? {
            // Snapshot membership includes owned package files only. The
            // compiler independently supplies vetted built-in source.
            if child.starts_with("__atto_builtin/alloc/") { continue; }
            pending.push(child);
        }
    }
    if seen.len() != sources.len() {
        return Err(error("E_LOCK_HASH", "snapshot includes sources unreachable from its entry"));
    }
    let units: Vec<LinkUnit<'_>> = sources
        .iter()
        .map(|(path, source)| LinkUnit {
            path,
            source,
            package: &identity,
        })
        .collect();
    linker::compile_linked_with_digests(entry, &units, &pins.files)
}


/// Verify immutable source bytes against the existing authenticated lock
/// format before exposing any registry namespace metadata. The expected lock
/// digest is caller-authenticated, not learned from the mutable snapshot.
/// Unlike compile_locked_snapshot, registry exports need not all be reachable
/// from a single entry; the registry manifest limits their visibility.
pub(crate) fn verify_registry_snapshot<'a>(
    manifest: &str, lockfile: &str, expected_lock_sha256: &str,
    inputs: &[SnapshotSource<'a>],
) -> R<BTreeMap<&'a str, &'a str>> {
    if manifest.len() > MAX_MANIFEST || !valid_sha256(expected_lock_sha256) {
        return Err(error("E_LOCK", "invalid bounded registry manifest or trusted digest"));
    }
    if lockfile.len() > MAX_MANIFEST * 4 {
        return Err(error("E_LOCK", "registry lock exceeds budget"));
    }
    if crate::sha256::hex_digest(lockfile.as_bytes()) != expected_lock_sha256 {
        return Err(error("E_LOCK_HASH", "registry lock digest mismatch"));
    }
    let pins = parse_source_lock(lockfile)?;
    if crate::sha256::hex_digest(manifest.as_bytes()) != pins.manifest_sha256 {
        return Err(error("E_LOCK_HASH", "registry manifest digest mismatch"));
    }
    if inputs.is_empty() || inputs.len() > MAX_FILES || inputs.len() != pins.files.len() {
        return Err(error("E_LOCK_HASH", "registry snapshot file inventory mismatch"));
    }
    let mut sources = BTreeMap::new();
    for input in inputs {
        if !linker::path_ok(input.path) || input.path.starts_with("__atto_") {
            return Err(error("E_IMPORT_PATH", "invalid registry source path"));
        }
        if input.source.len() > crate::SOURCE_CAP {
            return Err(error("E_SOURCE_LIMIT", "registry source exceeds compiler limit"));
        }
        let want = pins.files.get(input.path)
            .ok_or_else(|| error("E_LOCK_HASH", "registry source not pinned"))?;
        if crate::sha256::hex_digest(input.source.as_bytes()) != *want {
            return Err(error("E_LOCK_HASH", "registry source content mismatch"));
        }
        if sources.insert(input.path, input.source).is_some() {
            return Err(error("E_DUPLICATE", "duplicate registry source"));
        }
    }
    Ok(sources)
}
