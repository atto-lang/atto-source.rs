//! Source-only nominal graph frontend, pinned from the Atto Cranelift compiler.
//! Native backends independently lower the checked source graph.
mod event_sourced_calls;
mod event_sourced_reader;
mod frontend;
mod functional_pipelines;
mod index_nominal_v1;
mod module_link;
mod module_names;
mod sha256;

pub use frontend::nominal::{
    ERROR_SCHEMA, ERROR_HAS_FIELDS, IO_ERROR_SCHEMA, DB_ERROR_SCHEMA, SELECT_RESULT_SCHEMA, CliOp, SupervisorSelection, ActorProtocol, ActorValueLayout, ActorValueShape, GenericActorSignature, MAIL_SCHEMA, PIPE_ERROR_SCHEMA, RESULT_SCHEMAS, PipeActorSignature, REPLY_ERROR_SCHEMA, REQUEST_ERROR_SCHEMA, ActorInterface, ActorKind, Reference, ActorSignature, ActorStateField, ActorType, Binary, CoverSite, Inventory, DoubleOp, Function, MailDefault, MailField, MailActorProgram, MailActorSignature, SEND_ERROR_SCHEMA, STATE_TEXT_ARRAY, FlatShape, HttpOp, BytesOp, NioOp, NIO_PAIR_SCHEMA, Instruction, StreamStage, TrapLayers, LoopScratch, ProcessOp,
    Program, Says, TaskSignature, Ty, Unary, Value, Widths, actor_messages, actor_outside, actor_sites, entry_sites, loop_can_exit, check, parse, parse_covered,
};
pub use functional_pipelines::{LinkedImportKind, LinkedUnit};

use std::io::Read;
use std::path::Path;

/// Parse the actual declared .atto package graph. The entry and every linked
/// module are bounded, no-follow admitted and checked by the typed source reader.
pub fn parse_file(path: &Path) -> Result<Program, String> {
    compile_graph(path, parse)
}

/// As [`parse_file`], with the source of each file that defines an event-sourced actor and
/// that the program imports. The program itself has only a class that sends commands to it.
pub fn parse_file_with_actors(path: &Path) -> Result<(Program, Vec<String>), String> {
    fn find(units: &[LinkedUnit], files: &mut std::collections::BTreeSet<std::path::PathBuf>) {
        for unit in units {
            if let (true, Some(file)) = (event_sourced_calls::is_callable(&unit.source), &unit.source_identity) {
                files.insert(file.clone());
            }
            find(&unit.imports, files);
        }
    }
    compile_graph(path, |body, units| {
        let program = parse(body, units)?;
        let mut files = std::collections::BTreeSet::new();
        find(units, &mut files);
        let sources = files.iter().map(|file| module_link::load_source(file)).collect::<Result<_, _>>()?;
        Ok((program, sources))
    })
}

/// A program of one file, for tools that do not follow imports.
pub fn read_single_file(path: &Path) -> Result<String, String> {
    let (source, body, _) = read_graph(path)?;
    if body != source {
        return Err("E_COVERAGE_UNSUPPORTED: imported modules are not instrumented".into());
    }
    Ok(source)
}

/// What atto-index stores about the program at `path`: facts, and why it is
/// refused if it is. `unit` names the file in the index.
pub fn index_file(
    path: &Path,
    unit: &str,
    compiler_git_sha: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let mut bytes = Vec::new();
    open_source_file(path)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("source exceeds 1 MiB limit".into());
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| "source is not valid UTF-8")?;
    index_nominal_v1::check(path, source, unit, compiler_git_sha)
}

/// A refused program is compiled again with the files of its namespaces that
/// declare the names it uses without an import, if there are any.
fn compile_graph<T>(
    path: &Path,
    compile: impl Fn(&str, &[LinkedUnit]) -> Result<T, String>,
) -> Result<T, String> {
    let (source, body, imports) = read_graph(path)?;
    let error = match compile(&body, &imports) {
        Ok(program) => return Ok(program),
        Err(error) => error,
    };
    match module_link::load_with_namespaces(path, &source) {
        Ok(None) => Err(error),
        Ok(Some(program)) => compile(&program.body, &program.units).map_err(|error| {
            let files: Vec<_> = program
                .siblings
                .iter()
                .map(|path| path.display().to_string())
                .collect();
            format!("{error}\nalso read for the namespace: {}", files.join(", "))
        }),
        Err(other) => Err(format!(
            "{error}\nlooking for other files of the namespace: {other}"
        )),
    }
}

/// The source of the entry, and its body and units.
fn read_graph(path: &Path) -> Result<(String, String, Vec<LinkedUnit>), String> {
    if path.extension().and_then(|extension| extension.to_str()) != Some("atto") {
        return Err("E_NOMINAL_SOURCE: canonical .atto source required".into());
    }
    let file = open_source_file(path)?;
    let mut bytes = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("source exceeds 1 MiB limit".into());
    }
    let source = std::str::from_utf8(&bytes).map_err(|_| "source is not valid UTF-8")?;
    frontend::reject_source_unicode_controls(source)?;
    let (body, imports) = if let Some(header) = module_link::source_with_import_header(source)? {
        module_link::load_nominal_linked_units(path, header)?
    } else {
        (source.to_owned(), Vec::new())
    };
    Ok((source.to_owned(), body, imports))
}

/// Validate a declaration-only unit through the same package graph and
/// complete source ownership/type checker, without fabricating an entry.
pub fn check_file(path: &Path) -> Result<(), String> {
    compile_graph(path, check)
}

/// Report the same checked single-file ownership graph over authenticated source bytes.
pub fn borrow_report_file(path: &Path, compiler_git_sha: &str, digest: impl Fn(&[u8]) -> String) -> Result<String, String> {
    if path.extension().and_then(|extension| extension.to_str()) != Some("atto") {
        return Err("canonical .atto source required".into());
    }
    let mut bytes = Vec::new();
    open_source_file(path)?.take(65537).read_to_end(&mut bytes).map_err(|err| err.to_string())?;
    let source = std::str::from_utf8(&bytes).map_err(|_| "invalid source UTF-8")?;
    if module_link::source_with_import_header(source)?.is_some() {
        return Err("borrow report currently requires a single-file source graph".into());
    }
    frontend::nominal::borrow_report(source, path.to_str().ok_or("invalid source path")?,
        &digest(&bytes), compiler_git_sha, "llvm")
}

// Resolve source paths through openat directory descriptors with O_NOFOLLOW at
// EVERY component, not just the leaf. A symlink swap between path validation
// and open must not redirect compiler input outside the expected tree.
#[cfg(unix)]
fn open_source_file(path: &std::path::Path) -> Result<std::fs::File, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    let mut directory = std::fs::File::open(if path.is_absolute() { "/" } else { "." })
        .map_err(|e| format!("source root: {e}"))?;
    let mut segments = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => segments.push(name),
            // No ambiguous escape or normalization through ".." is accepted.
            Component::ParentDir | Component::Prefix(_) => {
                return Err("source parent traversal is unsupported".into());
            }
        }
    }
    if segments.is_empty() {
        return Err("source file path is empty".into());
    }

    for (index, segment) in segments.iter().enumerate() {
        let name = CString::new(segment.as_bytes()).map_err(|_| "source path contains NUL")?;
        let final_component = index + 1 == segments.len();
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | if final_component {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: directory is an owned live descriptor; name is a valid NUL-
        // terminated segment. File::from_raw_fd takes ownership of successful fd.
        let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            let error = std::io::Error::last_os_error();
            if final_component && error.raw_os_error() == Some(libc::ELOOP) {
                return Err("source must be a regular file (symlinks forbidden)".into());
            }
            return Err(format!("source path component denied: {error}"));
        }
        directory = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    if !directory.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("source must be a regular file".into());
    }
    Ok(directory)
}

#[cfg(not(unix))]
fn open_source_file(path: &std::path::Path) -> Result<std::fs::File, String> {
    if std::fs::symlink_metadata(path)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
    {
        return Err("source symlinks forbidden".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("source must be a regular file".into());
    }
    Ok(file)
}
