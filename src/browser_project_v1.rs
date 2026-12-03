//! Versioned, bounded, closed-world project input for the browser compiler.
//! Wire format (little endian): b"ATP1", u16 file count, u16 entry index,
//! then count records of u16 path length, u32 source length, UTF-8 path,
//! UTF-8 source. No trailing bytes. All lengths include bytes, not characters.
//! Only the existing checked direct-import linker is executable.
use crate::{compile_with_imports, Diagnostic, Pos, SOURCE_CAP};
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
pub fn compile_request(mut input: &[u8]) -> Result<Vec<u8>, Diagnostic> {
    if input.len() > SOURCE_CAP {
        return Err(error("E_SOURCE_LIMIT", "project request exceeds input capacity"));
    }
    if take(&mut input, 4)? != b"ATP1" { return Err(malformed()); }
    let count = u16le(&mut input)?;
    let entry = u16le(&mut input)?;
    if count == 0 || count > MAX_FILES || entry >= count { return Err(malformed()); }
    let mut files = BTreeMap::new();
    let mut entry_file = "";
    for i in 0..count {
        let path_len = u16le(&mut input)?;
        let source_len = u32le(&mut input)?;
        if path_len == 0 || path_len > MAX_PATH {
            return Err(error("E_IMPORT_PATH", "invalid project file path length"));
        }
        let path = utf8(take(&mut input, path_len)?)?;
        let source = utf8(take(&mut input, source_len)?)?;
        if !valid_path(path) {
            return Err(error("E_IMPORT_PATH", "invalid canonical project file path"));
        }
        if files.insert(path, source).is_some() {
            return Err(error("E_DUPLICATE", "duplicate project file path"));
        }
        if i == entry { entry_file = path; }
    }
    if !input.is_empty() { return Err(malformed()); }
    let source = files.get(entry_file).ok_or_else(malformed)?;
    compile_with_imports(source, Path::new(entry_file), |path| {
        path.to_str().and_then(|p| files.get(p)).map(|s| (*s).to_owned())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "project file not supplied"))
    })
}
