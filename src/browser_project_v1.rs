//! Versioned, bounded, closed-world project input for the browser compiler.
//! Wire format (little endian): b"ATP1", u16 file count, u16 entry index,
//! then count records of u16 path length, u32 source length, UTF-8 path,
//! UTF-8 source. No trailing bytes. All lengths include bytes, not characters.
//! Only the existing checked direct-import linker is executable.
use crate::{compile_with_import_origin, Diagnostic, Pos, SOURCE_CAP};
use std::{collections::BTreeMap, io, path::Path};

const MAX_FILES: usize = 16;
const MAX_PATH: usize = 256;

fn error(code: &'static str, msg: &str) -> Diagnostic {
    Diagnostic::new(Pos { line: 1, col: 1 }, code, msg)
}
fn malformed() -> Diagnostic {
    error("E_PROJECT_FORMAT", "invalid or truncated project request")
}
fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8], Diagnostic> {
    if n > input.len() { return Err(malformed()); }
    let (head, tail) = input.split_at(n);
    *input = tail;
    Ok(head)
}
fn u16le(input: &mut &[u8]) -> Result<usize, Diagnostic> {
    let bytes = take(input, 2)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]) as usize)
}
fn u32le(input: &mut &[u8]) -> Result<usize, Diagnostic> {
    let bytes = take(input, 4)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
}
fn utf8(bytes: &[u8]) -> Result<&str, Diagnostic> {
    std::str::from_utf8(bytes).map_err(|_| error("E_UTF8", "project record is not valid UTF-8"))
}
fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= MAX_PATH && path.ends_with(".atto")
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != ".."
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')))
        && path.rsplit('/').next().is_some_and(|p| p.len() > ".atto".len())
}

/// Parse and validate the entire request before invoking the compiler. Only
/// exact canonical logical paths from the supplied file map may be loaded.
/// Never use ambient filesystem, package registry, or network resolution.
pub fn compile_request(input: &[u8]) -> Result<Vec<u8>, Diagnostic> {
    compile_request_located(input).map_err(|e| e.diagnostic)
}

/// ATM1 is a u16 UTF-8 manifest length and manifest bytes after the magic,
/// followed by an ordinary ATP1 frame. Both parts share SOURCE_CAP.
pub fn compile_package_request(input: &[u8]) -> Result<Vec<u8>, Diagnostic> {
    compile_package_request_located(input).map_err(|error| error.diagnostic)
}

/// The same, with the ordinal of the source record that an error is in.
pub fn compile_package_request_located(mut input: &[u8]) -> Result<Vec<u8>, ProjectDiagnostic> {
    use crate::package_resolver::{compile_local_snapshot, parse_package_manifest, MAX_MANIFEST};

    if input.len() > SOURCE_CAP {
        return Err(error("E_SOURCE_LIMIT", "project request exceeds input capacity").into());
    }
    if take(&mut input, 4)? != b"ATM1" {
        return Err(malformed().into());
    }
    let manifest_len = u16le(&mut input)?;
    if manifest_len > MAX_MANIFEST {
        return Err(error("E_MANIFEST", ".atto.pkg.toml exceeds 8 KiB").into());
    }
    let manifest = utf8(take(&mut input, manifest_len)?)?;
    let (entry, files) = decode_request(input)?;
    let metadata = parse_package_manifest(manifest)?;
    compile_local_snapshot(&metadata, entry, |path| {
        files.get(path).map(|(source, _)| (*source).to_owned()).ok_or_else(|| {
            Diagnostic::new(Pos { line: 1, col: 1 }, "E_IMPORT_PATH",
                format!("package source '{path}' was not supplied"))
        })
    }).map_err(|diagnostic| located(&files, diagnostic, None))
}

/// Conservative pre-link file provenance. Ordinals are zero-based input
/// record indices, not sorted map order. None is deliberately unattributed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectDiagnostic {
    pub diagnostic: Diagnostic,
    pub file_index: Option<u16>,
}

impl From<Diagnostic> for ProjectDiagnostic {
    fn from(diagnostic: Diagnostic) -> Self {
        Self { diagnostic, file_index: None }
    }
}

type FileMap<'a> = BTreeMap<&'a str, (&'a str, u16)>;

/// The record an error is in: the one already proven, or the file that the
/// linker or the checker named.
fn located(files: &FileMap<'_>, diagnostic: Diagnostic, proven: Option<u16>) -> ProjectDiagnostic {
    let file_index = proven.or_else(|| diagnostic.file.as_deref()
        .and_then(|path| files.get(path)).map(|(_, ordinal)| *ordinal));
    ProjectDiagnostic { diagnostic, file_index }
}

fn decode_request(mut input: &[u8]) -> Result<(&str, FileMap<'_>), ProjectDiagnostic> {
    if input.len() > SOURCE_CAP {
        return Err(error("E_SOURCE_LIMIT", "project request exceeds input capacity").into());
    }
    if take(&mut input, 4)? != b"ATP1" { return Err(malformed().into()); }
    let count = u16le(&mut input)?;
    let entry = u16le(&mut input)?;
    if count == 0 || count > MAX_FILES || entry >= count { return Err(malformed().into()); }
    let mut files = BTreeMap::new();
    let mut entry_file = "";
    for i in 0..count {
        let path_len = u16le(&mut input)?;
        let source_len = u32le(&mut input)?;
        if path_len == 0 || path_len > MAX_PATH {
            return Err(error("E_IMPORT_PATH", "invalid project file path length").into());
        }
        let path = utf8(take(&mut input, path_len)?)?;
        let source = utf8(take(&mut input, source_len)?)?;
        if !valid_path(path) {
            return Err(error("E_IMPORT_PATH", "invalid canonical project file path").into());
        }
        if files.insert(path, (source, i as u16)).is_some() {
            return Err(error("E_DUPLICATE", "duplicate project file path").into());
        }
        if i == entry { entry_file = path; }
    }
    if !input.is_empty() { return Err(malformed().into()); }
    Ok((entry_file, files))
}

/// An immediate import edge with its original caller coordinates.
/// File indices are zero-based ATP1 record ordinals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectEdge {
    pub importer: u16,
    pub dependency: u16,
    pub pos: Pos,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectGraphPlan {
    pub entry: u16,
    /// Reachable units in dependency-first order. Shared units appear once.
    pub postorder: Vec<u16>,
    /// Each immediate edge is retained, even for previously visited targets.
    pub edges: Vec<ProjectEdge>,
}

/// Plan the reachable direct-function graph from the same bounded ATP1 frame.
/// This is a native planning API only: it does not emit a guest or enable
/// transitive compilation. Unused records retain existing ATP1 semantics.
pub fn plan_request(input: &[u8]) -> Result<ProjectGraphPlan, ProjectDiagnostic> {
    let (entry, files) = decode_request(input)?;
    crate::import_link::plan_project_graph(entry, &files)
}

pub fn compile_request_located(input: &[u8]) -> Result<Vec<u8>, ProjectDiagnostic> {
    let (entry_file, files) = decode_request(input)?;
    let (source, _) = files.get(entry_file).ok_or_else(malformed)?;
    let mut origin = None;
    compile_with_import_origin(source, Path::new(entry_file), |path| {
        path.to_str().and_then(|p| files.get(p)).map(|(s, _)| (*s).to_owned())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "project file not supplied"))
    }, &mut origin).map_err(|diagnostic| {
        let file_index = origin.as_deref().and_then(Path::to_str)
            .and_then(|p| files.get(p)).map(|(_, i)| *i);
        located(&files, diagnostic, file_index)
    })
}


/// Whether a file that the program reaches declares or imports a type, module
/// or constant. What else is in the project does not matter.
fn uses_types(entry: &str, files: &FileMap<'_>) -> bool {
    let (mut open, mut seen) = (vec![entry.to_owned()], std::collections::BTreeSet::new());
    while let Some(path) = open.pop() {
        let Some((source, _)) = files.get(path.as_str()) else { continue };
        if crate::namespace_units::names_types(source) { return true; }
        // A file whose imports cannot be read hides what else it reaches.
        let Ok(imports) = crate::linker::import_paths(source, &path) else {
            return files.values().any(|(source, _)| crate::namespace_units::names_types(source));
        };
        if seen.insert(path) { open.extend(imports.into_iter().filter(|path| !seen.contains(path))); }
    }
    false
}

/// Several files that also declare or import types or modules. The linker of packages
/// knows those; the one for functions above refuses every such project.
fn compile_types(entry: &str, files: &FileMap<'_>) -> Result<Vec<u8>, ProjectDiagnostic> {
    let metadata = crate::package_resolver::parse_package_manifest("[package]\nname = \"project\"\nversion = \"0.0.0\"\n")?;
    crate::package_resolver::compile_local_snapshot(&metadata, entry, |path| {
        files.get(path).map(|(source, _)| (*source).to_owned())
            .ok_or_else(|| error("E_IMPORT", &format!("project file '{path}' not supplied")))
    }).map_err(|diagnostic| located(files, diagnostic, None))
}

/// Opt-in transitive profile; existing compile_request keeps the one-hop
/// contract. The same ATP1 frame and diagnostic ordinals apply.
pub fn compile_request_transitive_located(input: &[u8]) -> Result<Vec<u8>, ProjectDiagnostic> {
    let _session = crate::attributes::session();
    let (entry, files) = decode_request(input)?;
    let linked = match crate::import_link::link_project_graph(entry,&files) {
        Err(_) if files.len() > 1 && uses_types(entry, &files) =>
            return compile_types(entry, &files),
        linked => linked?,
    };
    if files.len() == 1 && crate::typed_overflow_wasm_v1::division_handler(&linked.tokens) {
        let (source, ordinal) = files.get(entry).ok_or_else(malformed)?;
        return crate::compile_inner(source, Some(Path::new(entry))).map_err(|diagnostic| {
            ProjectDiagnostic { diagnostic, file_index: Some(*ordinal) }
        });
    }
    let mut checked_origin = None;
    let result = crate::compile_prelexed_mode(linked.tokens,Some(Path::new(entry)),false,false,None,
        Some((&linked.bodies,&mut checked_origin)));
    result.map_err(|diagnostic| {
        let file_index = match checked_origin {
            Some((name,pos,true)) if pos == diagnostic.pos => linked.bodies.get(&name)
                .and_then(|(path,_,_)| path.to_str())
                .and_then(|path| files.get(path)).map(|(_,i)| *i),
            _ => None,
        };
        located(&files, diagnostic, file_index)
    })
}
