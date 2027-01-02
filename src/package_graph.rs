//! Packages that a package names in `[dependencies]`, as one checked graph.
//!
//! Rules: atto-spec language/package-dependencies-v1.md. This file reads no
//! disk: the caller supplies each folder's manifest and the parsed
//! `.atto.lock`, which alone says where a version without a path is.
use crate::diag::{Diagnostic, Pos};
use crate::dependency_lock::{Lock, LockedPackage, Source};
use crate::package_resolver::PackageManifest;
use std::collections::{BTreeMap, BTreeSet};

type R<T> = Result<T, Diagnostic>;

/// Packages in one build, the root included.
pub const MAX_PACKAGES: usize = 256;
/// Linked files of a dependency live below this folder, which no source may name.
pub(crate) const PREFIX: &str = "__atto_pkg/";

/// How a file of another package imports a linked file. The root's files have no
/// prefix of their own, so inside a dependency they would look like its files:
/// an empty package name marks them.
pub(crate) fn import_path(linked: &str) -> String {
    if linked.starts_with(PREFIX) { format!("+{linked}") } else { format!("+{PREFIX}/{linked}") }
}

/// The linked path that `import_path` wrote; `None` for any other import.
pub(crate) fn imported_path(import: &str) -> Option<&str> {
    let linked = import.strip_prefix('+')?;
    let file = linked.strip_prefix(PREFIX)?;
    Some(file.strip_prefix('/').unwrap_or(linked))
}

pub(crate) fn error(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Pos { line: 1, col: 1 }, code, message)
}

/// The three components of `@org.project.package`. One that holds a dot is in
/// single quotes, as in `@org.'project.1'.foo`, and comes back without them.
pub(crate) fn components(name: &str) -> Option<Vec<&str>> {
    let part_ok = |part: &str| {
        let bytes = part.as_bytes();
        (1..=64).contains(&bytes.len())
            && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
            && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    };
    let mut rest = name.strip_prefix('@')?;
    let mut parts = Vec::with_capacity(3);
    loop {
        let (part, after) = match rest.strip_prefix('\'') {
            Some(inside) => {
                let (part, after) = inside.split_once('\'')?;
                if part.len() > 128 || !part.contains('.') || !part.split('.').all(part_ok) { return None; }
                (part, after)
            }
            None => {
                let (part, after) = rest.split_at(rest.find('.').unwrap_or(rest.len()));
                if !part_ok(part) { return None; }
                (part, after)
            }
        };
        parts.push(part);
        if after.is_empty() { break; }
        rest = after.strip_prefix('.')?;
    }
    (parts.len() == 3).then_some(parts)
}

/// A package name in lower case, as a manifest, lock or import writes it.
pub fn name_ok(name: &str) -> bool { components(name).is_some() }

/// The name of a source in `[sources]`.
fn source_name_ok(name: &str) -> bool {
    name.len() <= 32 && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Check one row of `[sources]`: a name and an `https://` address. A build
/// downloads nothing, so it needs to know only which names exist.
pub(crate) fn check_source(name: &str, url: &str) -> R<()> {
    let bad = |why: &str| Err(error("E_PACKAGE_MANIFEST", format!("source '{name}': {why}")));
    if matches!(name, "zed" | "npm") { return bad("'zed' and 'npm' always mean the public registries"); }
    if !source_name_ok(name) { return bad("a name has up to 32 lower-case letters, digits and '-', and starts with a letter"); }
    let Some(rest) = url.strip_prefix("https://") else { return bad("the address starts with https://") };
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || rest.contains(['@', '?', '#', ' ']) {
        return bad("the address has a host, and no user name, password, query or fragment");
    }
    Ok(())
}

/// `MAJOR.MINOR.PATCH` in decimal, without leading zeros.
pub fn version_ok(version: &str) -> bool {
    version.split('.').count() == 3 && version.split('.').all(|part| {
        (1..=9).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0'))
    })
}

/// One value of `[dependencies]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dependency {
    pub path: Option<String>,
    pub version: Option<String>,
    /// `npm` or a name in the root's `[sources]`; `None` is the Zed registry.
    /// An import must name the same source.
    pub source: Option<String>,
}

/// A quoted string at the start of `text`, and what follows it.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('"')?;
    let (value, rest) = rest.split_at(rest.find('"')?);
    (!value.contains('\\')).then_some((value, &rest[1..]))
}

/// Parse `"1.4.2"` or `{ path = "../baz", version = "1.0.0" }`.
pub(crate) fn parse_dependency(name: &str, value: &str) -> R<Dependency> {
    let bad = |why: &str| error("E_PACKAGE_MANIFEST", format!("dependency '{name}': {why}"));
    if !name_ok(name) {
        return Err(bad("a package name is \"@org.project.package\", in lower case"));
    }
    let ends = |rest: &str| rest.trim().is_empty() || rest.trim().starts_with('#');
    let mut found = Dependency::default();
    let mut npm = None;
    let value = value.trim();
    if let Some((version, rest)) = quoted(value) {
        if !ends(rest) { return Err(bad("unexpected text after the version")); }
        found.version = Some(version.to_owned());
    } else {
        let form = "write \"1.4.2\" or { path = \"../folder\" }";
        let mut rest = value.strip_prefix('{').ok_or_else(|| bad(form))?.trim_start();
        loop {
            let (key, after) = rest.split_once('=').ok_or_else(|| bad(form))?;
            let (text, after) = quoted(after.trim_start()).ok_or_else(|| bad("values are strings without '\\'"))?;
            let slot = match key.trim() {
                "path" => &mut found.path,
                "version" => &mut found.version,
                "source" => &mut found.source,
                "npm" => &mut npm,
                other => return Err(bad(&format!("unknown key '{other}'"))),
            };
            if slot.replace(text.to_owned()).is_some() { return Err(bad("a key is written twice")); }
            rest = after.trim_start();
            if let Some(next) = rest.strip_prefix(',') { rest = next.trim_start(); continue; }
            let after = rest.strip_prefix('}').ok_or_else(|| bad(form))?;
            if !ends(after) { return Err(bad("unexpected text after '}'")); }
            break;
        }
    }
    if let Some(version) = found.version.as_deref().filter(|v| !version_ok(v)) {
        return Err(bad(&format!("'{version}' is not an exact version such as 1.4.2")));
    }
    if found.version.is_none() && found.path.is_none() { return Err(bad("it needs a path or a version")); }
    match found.source.as_deref() {
        None => {}
        Some(_) if found.path.is_some() => return Err(bad("a path has no source")),
        Some("zed") => found.source = None,
        Some(other) if source_name_ok(other) => {}
        Some(_) => return Err(bad("a source is zed, npm or a name from [sources]")),
    }
    if found.source.is_none() && name.contains('\'') {
        return Err(bad("only a package from another source than zed has a dot inside a component"));
    }
    let npm_part = |part: &str| part.bytes().enumerate().all(|(i, b)|
        b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && matches!(b, b'.' | b'_' | b'-'))) && !part.is_empty();
    if npm.is_some_and(|npm: String| found.source.as_deref() != Some("npm")
        || !npm.strip_prefix('@').and_then(|n| n.split_once('/')).is_some_and(|(org, name)| npm_part(org) && npm_part(name))) {
        return Err(bad("'npm' is a name such as \"@org/name\", with source = \"npm\""));
    }
    if let Some(path) = &found.path {
        let part_ok = |part: &str| !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
        if path.len() > 256 || !path.split('/').all(part_ok) {
            return Err(bad("the path is relative and uses '/', letters, digits, '_', '-' and '.'"));
        }
    }
    Ok(found)
}

/// Fold `.` and `..` of `path`, as text, onto the absolute folder `base`.
/// Also returns the folders that `path` itself names, which may not be symlinks.
pub(crate) fn join(base: &str, path: &str) -> Option<(String, usize)> {
    let mut parts: Vec<&str> = base.split('/').collect();
    let mut kept = parts.len();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => { if parts.len() <= 1 { return None; } parts.pop(); kept = kept.min(parts.len()); }
            name => parts.push(name),
        }
    }
    Some((parts.join("/"), parts.len() - kept))
}

#[derive(Clone, Debug)]
pub struct Package {
    /// The package's folder, in the form the caller gave the root's.
    pub folder: String,
    pub manifest: PackageManifest,
    /// The source in the manifest that asked first; `None` also for a path.
    source: Option<String>,
    locked: bool,
}

/// The root package and everything it reaches, checked before any source is parsed.
#[derive(Clone, Debug)]
pub struct PackageGraph {
    pub root: String,
    pub packages: BTreeMap<String, Package>,
    /// Ways from a package back to itself: one for each dependency that leads
    /// back to a package above it in the walk. Every cycle of the graph shares
    /// a dependency with one of them.
    pub cycles: Vec<Vec<String>>,
}

/// Where a dependency is.
pub struct Place<'a> {
    /// A folder, or `deps:<link>` in the user's dependency folder.
    pub folder: &'a str,
    /// How many of the folder's last components the manifest or lock named.
    pub named: usize,
    /// The lock entry whose `tree_sha256` the folder must have.
    pub locked: Option<&'a LockedPackage>,
}

/// Reads the manifest of a folder. `None` means that it holds no package.
pub type Load<'a> = dyn FnMut(Place<'_>) -> R<Option<PackageManifest>> + 'a;

struct Resolver<'a, 'b> {
    graph: PackageGraph,
    root_folder: &'a str,
    lock: Option<&'a Lock>,
    used: BTreeSet<&'a str>,
    open: Vec<String>,
    load: &'a mut Load<'b>,
}

fn lock_error(why: impl std::fmt::Display) -> Diagnostic { error("E_PACKAGE_LOCK", format!(".atto.lock {why}")) }

impl PackageGraph {
    /// `lock` is the one beside the root manifest; locks of dependencies are ignored.
    pub fn resolve(folder: &str, manifest: PackageManifest, lock: Option<&Lock>, load: &mut Load<'_>) -> R<Self> {
        let root = manifest.name.clone();
        if let Some(lock) = lock.filter(|lock| lock.root != manifest.identity()) {
            return Err(lock_error(format_args!("is for '{}', but this is '{}'", lock.root, manifest.identity())));
        }
        let graph = Self { root, packages: BTreeMap::new(), cycles: Vec::new() };
        let mut resolver = Resolver { graph, root_folder: folder, lock, used: BTreeSet::new(), open: Vec::new(), load };
        resolver.visit(Package { folder: folder.to_owned(), manifest, source: None, locked: false })?;
        if let Some(extra) = lock.and_then(|lock| lock.packages.iter().find(|p| !resolver.used.contains(p.name.as_str()))) {
            return Err(lock_error(format_args!("is out of date: nothing uses '{}'", extra.name)));
        }
        Ok(resolver.graph)
    }

    /// One line for each of `cycles`: they compile, but the registry refuses such packages.
    pub fn warnings(&self) -> impl Iterator<Item = String> + '_ {
        self.cycles.iter().map(|way| format!(
            "warning: W_PACKAGE_CYCLE: {}; packages that depend on each other cannot be published", way.join(" -> ")))
    }

    /// The package that owns a linked file, and the file's path inside it.
    pub(crate) fn owner<'a>(&self, path: &'a str) -> (&Package, &'a str) {
        let (name, file) = split(path);
        let name = name.map_or_else(|| self.root.clone(), |n| format!("@{}", n.replace('Q', "'")));
        (&self.packages[&name], file)
    }

    /// How a file of another package imports `file` of package `name`.
    pub(crate) fn import_path(&self, name: &str, file: &str) -> String { import_path(&self.linked_path(name, file)) }

    /// The linked path of `file` in package `name`.
    pub(crate) fn linked_path(&self, name: &str, file: &str) -> String {
        if name == self.root { file.to_owned() } else { format!("{PREFIX}{}/{file}", name[1..].replace('\'', "Q")) }
    }
}

impl<'a> Resolver<'a, '_> {
    fn visit(&mut self, package: Package) -> R<()> {
        let (name, folder) = (package.manifest.name.clone(), package.folder.clone());
        let wanted = package.manifest.dependencies.clone();
        if !wanted.is_empty() || !self.open.is_empty() {
            if !name_ok(&name) {
                return Err(error("E_PACKAGE_MANIFEST", format!(
                    "package '{name}' has or is a dependency, so its name must be \"@org.project.package\"")));
            }
            if !version_ok(&package.manifest.version) {
                return Err(error("E_PACKAGE_MANIFEST", format!("package '{name}': '{}' is not a version such as 1.0.0", package.manifest.version)));
            }
        }
        if self.graph.packages.len() >= MAX_PACKAGES {
            return Err(error("E_SOURCE_LIMIT", format!("more than {MAX_PACKAGES} packages in one build")));
        }
        self.graph.packages.insert(name.clone(), package);
        self.open.push(name.clone());
        for (wants, entry) in &wanted { self.dependency(&name, &folder, wants, entry)?; }
        self.open.pop();
        Ok(())
    }

    fn dependency(&mut self, name: &str, folder: &str, wants: &str, entry: &Dependency) -> R<()> {
        if let Some(source) = entry.source.as_deref().filter(|s| *s != "npm" && !self.graph.packages[&self.graph.root].manifest.sources.contains(*s)) {
            return Err(error("E_PACKAGE_MANIFEST", format!(
                "'{name}' wants '{wants}' from the source '{source}', which [sources] of '{}' does not define", self.graph.root)));
        }
        // 1. Where the manifest or the lock says it is.
        let leaves = || error("E_PACKAGE_MANIFEST", format!("dependency '{wants}' of '{name}': the path leaves the disk"));
        let (at, named, locked) = match &entry.path {
            Some(path) => join(folder, path).map(|(at, named)| (at, named, None)).ok_or_else(leaves)?,
            None => {
                let pin = self.pin(name, wants, entry)?;
                let (at, named) = match &pin.source {
                    Source::Vendor(path) => join(self.root_folder, path).ok_or_else(leaves)?,
                    Source::Deps(link) => (format!("deps:{link}"), 0),
                    Source::Registry(_) => return Err(lock_error(format_args!(
                        "says that '{wants}' {} is not installed. A build never downloads: run 'zed install'", pin.version))),
                };
                (at, named, Some(pin))
            }
        };
        let path = entry.path.as_deref().unwrap_or(&at);
        // 2. One folder, one version and one source for each name.
        if let Some(known) = self.graph.packages.get(wants) {
            let conflict = |why: String| Err(error("E_PACKAGE_CONFLICT", format!("'{wants}' {why}, asked for by '{name}'")));
            if known.folder != at || known.locked != locked.is_some() {
                return conflict(format!("is in two folders: '{}' and '{at}'", known.folder));
            }
            if known.source != entry.source { return conflict("comes from two sources".into()); }
            if let Some(version) = entry.version.as_deref().filter(|v| *v != known.manifest.version) {
                return conflict(format!("is version {} in this build, not {version}", known.manifest.version));
            }
            if name == wants { return Err(error("E_PACKAGE_CYCLE", format!("'{name}' depends on itself"))); }
            if let Some(from) = self.open.iter().position(|n| n == wants) {
                let mut way = self.open[from..].to_vec();
                way.push(wants.to_owned());
                self.graph.cycles.push(way);
            }
            return Ok(());
        }
        // 3. What the folder holds.
        let found = (self.load)(Place { folder: &at, named, locked })?.ok_or_else(|| error("E_PACKAGE_MISSING",
            if at.starts_with("deps:") {
                format!("'{name}' asks for '{wants}', but '{at}' is not installed. Run 'zed install'")
            } else {
                format!("'{name}' asks for '{wants}', but '{path}' has no .atto.pkg.toml")
            }))?;
        if found.name != wants {
            return Err(error("E_PACKAGE_IDENTITY", format!("'{name}' asks for '{wants}', but '{path}' holds '{}'", found.name)));
        }
        if let Some(version) = entry.version.as_deref().filter(|v| *v != found.version) {
            return Err(error("E_PACKAGE_IDENTITY", format!(
                "'{name}' asks for '{wants}' version {version}, but '{path}' holds {}", found.version)));
        }
        if let Some(pin) = locked {
            if let Some((other, _)) = found.dependencies.iter().find(|(_, d)| d.path.is_some()) {
                return Err(error("E_PACKAGE_LOCK", format!("locked package '{wants}' has a path dependency, '{other}', which its digest cannot cover")));
            }
            let listed = found.dependencies.iter().map(|(n, d)| format!("{n}@{}", d.version.as_deref().unwrap_or_default()));
            if !listed.eq(pin.deps.iter().cloned()) {
                return Err(lock_error(format_args!("is out of date: the dependencies of '{wants}' differ from its manifest")));
            }
        }
        self.visit(Package { folder: at, manifest: found, source: entry.source.clone(), locked: locked.is_some() })
    }

    /// The lock entry for a version without a path.
    fn pin(&mut self, name: &str, wants: &str, entry: &Dependency) -> R<&'a LockedPackage> {
        let version = entry.version.as_deref().unwrap_or_default();
        let lock = self.lock.ok_or_else(|| error("E_PACKAGE_LOCK", format!(
            "'{name}' asks for '{wants}' version {version}, but the root package has no .atto.lock. Run 'zed install'")))?;
        let pin = lock.packages.iter().find(|p| p.name == wants)
            .ok_or_else(|| lock_error(format_args!("is out of date: it has no '{wants}', which '{name}' asks for")))?;
        if pin.version != version {
            return Err(lock_error(format_args!("is out of date: it has '{wants}' {}, but '{name}' asks for {version}", pin.version)));
        }
        if matches!(&pin.source, Source::Deps(link) if link.contains('+') != entry.source.is_some()) {
            return Err(lock_error(format_args!("is out of date: '{wants}' comes from another source than '{name}' asks for")));
        }
        self.used.insert(pin.name.as_str());
        Ok(pin)
    }
}

/// Split a linked path into its dependency's name and the rest. The name has no
/// `@` in front, and `Q` for a quote, which a path cannot hold. Names are in
/// lower case, so no name has a `Q` of its own.
pub(crate) fn split(path: &str) -> (Option<&str>, &str) {
    match path.strip_prefix(PREFIX).and_then(|rest| rest.split_once('/')) {
        Some((name, file)) => (Some(name), file),
        None => (None, path),
    }
}

/// Show `@acme.bar.baz/src/lib.atto` in a message, not the internal folder.
pub(crate) fn readable(mut diagnostic: Diagnostic) -> Diagnostic {
    let written = |path: &str| match path.split_once('/') {
        Some((name, file)) => format!("@{}/{file}", name.replace('Q', "'")),
        None => format!("@{path}"),
    };
    let mut parts = diagnostic.message.split(PREFIX);
    let first = parts.next().unwrap_or_default().to_owned();
    diagnostic.message = parts.fold(first, |text, part| text + &written(part));
    if let Some(path) = diagnostic.file.as_deref().and_then(|file| file.strip_prefix(PREFIX)) {
        diagnostic.file = Some(written(path).into());
    }
    diagnostic
}

impl PackageManifest {
    /// The published namespace that an import selects, and its entry file.
    /// `source` is the quoted text after `pkg`; `selector` is a namespace name.
    pub fn select<'a>(&'a self, source: &str, selector: &str) -> R<(&'a str, &'a str)> {
        let missing = |what: String| {
            let names: Vec<_> = self.namespace_entries().map(|(name, _)| name).collect();
            let list = if names.is_empty() { "nothing".to_owned() } else { names.join(", ") };
            error("E_PACKAGE_NAMESPACE", format!("'{}' has no {what}. It publishes: {list}", self.name))
        };
        let of = |key: &str| self.namespace_entries().find(|(name, _)| *name == key);
        if let Some((_, subpath)) = source.split_once('/') {
            if selector == "default" { return Err(missing(format!("default namespace at '{subpath}'"))); }
            return self.exported_subpath(subpath).map_err(|_| missing(format!("subpath '{subpath}'")));
        }
        if let Some(found) = of(selector) { return Ok(found); }
        if let Some((_, last)) = selector.rsplit_once('.') {
            let mut same = self.namespace_entries()
                .filter(|(name, _)| *name != "default" && name.rsplit('.').next() == Some(last));
            if let (Some(found), None) = (same.next(), same.next()) { return Ok(found); }
        }
        Err(missing(if selector == "default" { "default namespace".into() } else { format!("namespace '{selector}'") }))
    }
}
