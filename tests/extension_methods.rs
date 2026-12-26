//! Extension methods on int and bool (atto-spec S-64).
//! Guest results are checked by tests/extension_methods_guest.mjs and
//! tests/extension_imports_guest.mjs.
use atto_compiler::{compile, compile_with_imports};
use std::{fs, io, path::Path};

fn fixtures(prefix: &str) -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/extension-methods-v1");
    let mut found: Vec<_> = fs::read_dir(dir).unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with(prefix))
        .map(|path| (path.display().to_string(), fs::read_to_string(&path).unwrap()))
        .collect();
    found.sort();
    found
}

#[test]
fn accepted_programs_compile_deterministically() {
    let found = fixtures("accept-");
    assert_eq!(found.len(), 10);
    for (name, source) in found {
        let wasm = compile(&source).unwrap_or_else(|d| panic!("{name}: {d}"));
        assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0", "{name}");
        assert_eq!(wasm, compile(&source).unwrap(), "{name}");
    }
}

#[test]
fn rejected_programs_report_the_intended_code_and_line() {
    let found = fixtures("reject-");
    assert_eq!(found.len(), 30);
    for (name, source) in found {
        let expected = source.lines().next().unwrap().strip_prefix("// expect-error: ").unwrap();
        let (code, line) = expected.rsplit_once(':').unwrap();
        let d = compile(&source).expect_err(&name);
        assert_eq!((d.code, d.pos.line.to_string().as_str()), (code, line), "{name}: {d}");
    }
}

fn import_fixtures(prefix: &str) -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/extension-methods-v1/imports");
    let mut found: Vec<_> = fs::read_dir(&dir).unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_str().unwrap().starts_with(prefix))
        .map(|path| (path.file_name().unwrap().to_str().unwrap().to_owned(), fs::read_to_string(&path).unwrap()))
        .collect();
    found.sort();
    found
}

fn support() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/extension-methods-v1/imports/support");
    let mut found: Vec<_> = fs::read_dir(dir).unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| (format!("support/{}", path.file_name().unwrap().to_str().unwrap()),
            fs::read_to_string(&path).unwrap()))
        .collect();
    found.sort();
    found
}

/// The frozen project request format shared by both project entry points.
fn pack(files: &[(&str, &str)]) -> Vec<u8> {
    let mut out = b"ATP1".to_vec();
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    for (path, source) in files {
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(&(source.len() as u32).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(source.as_bytes());
    }
    out
}

fn one_hop(main: &str, files: &[(String, String)]) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    compile_with_imports(main, Path::new("main.atto"), |path| files.iter()
        .find(|(name, _)| Path::new(name) == path).map(|(_, text)| text.clone())
        .ok_or_else(|| io::ErrorKind::NotFound.into()))
}

fn transitive(files: &[(&str, &str)]) -> Result<Vec<u8>, (Option<u16>, atto_compiler::Diagnostic)> {
    atto_compiler::browser_project_v1::compile_request_transitive_located(&pack(files))
        .map_err(|e| (e.file_index, e.diagnostic))
}

fn with_support<'a>(main: &'a str, files: &'a [(String, String)]) -> Vec<(&'a str, &'a str)> {
    std::iter::once(("main.atto", main))
        .chain(files.iter().map(|(name, text)| (name.as_str(), text.as_str()))).collect()
}

#[test]
fn imported_extensions_compile_through_both_file_linkers() {
    let (found, files) = (import_fixtures("accept-"), support());
    assert_eq!(found.len(), 12);
    for (name, main) in found {
        let wasm = one_hop(&main, &files).unwrap_or_else(|d| panic!("{name}: {d}"));
        assert_eq!(wasm, one_hop(&main, &files).unwrap(), "{name}");
        transitive(&with_support(&main, &files)).unwrap_or_else(|(_, d)| panic!("{name}: transitive: {d}"));
    }
}

#[test]
fn both_file_linkers_reject_with_the_same_code() {
    let (found, files) = (import_fixtures("reject-"), support());
    assert_eq!(found.len(), 21);
    for (name, main) in found {
        let expected = main.lines().next().unwrap().strip_prefix("// expect-error: ").unwrap();
        let (code, line) = expected.split_once(':').map_or((expected, None), |(c, l)| (c, Some(l.parse::<u32>().unwrap())));
        let first = one_hop(&main, &files).expect_err(&name);
        assert_eq!(first.code, code, "{name}: {first}");
        if let Some(line) = line { assert_eq!(first.pos.line, line, "{name}: {first}"); }
        // Compiler-owned and package sources never reach the project graph.
        if name.contains("-source") { continue; }
        let (_, second) = transitive(&with_support(&main, &files)).expect_err(&name);
        assert_eq!(second.code, code, "{name}: transitive: {second}");
        if let Some(line) = line { assert_eq!(second.pos.line, line, "{name}: transitive: {second}"); }
    }
}

const LEAF: &str = "pub extension mtd (int self) step(): int { return self + 1; }";
const MIDDLE: &str = "import extension step from './leaf.atto';\n\
    pub fnc twice(int n): int { return n.step().step(); }";

/// Rule I1: importing a file never activates what that file imported.
#[test]
fn activation_is_not_transitive() {
    let main = "import fnc twice from './middle.atto';\npub fnc main(): int { return twice(40); }";
    transitive(&[("main.atto", main), ("middle.atto", MIDDLE), ("leaf.atto", LEAF)]).unwrap();

    let leaks = main.replace("twice(40)", "twice(40).step()");
    let (_, d) = transitive(&[("main.atto", &leaks), ("middle.atto", MIDDLE), ("leaf.atto", LEAF)]).unwrap_err();
    assert_eq!((d.code, d.pos.line), ("E_TYPE", 2), "{d}");

    let reexport = "import extension step from './middle.atto';\npub fnc main(): int { return 1.step(); }";
    let (file, d) = transitive(&[("main.atto", reexport), ("middle.atto", MIDDLE), ("leaf.atto", LEAF)]).unwrap_err();
    assert_eq!((file, d.code), (Some(0), "E_UNBOUND"), "{d}");
}

/// `extension` is a kind only before a name or a group.
#[test]
fn extension_remains_an_ordinary_import_name() {
    let files = [("dep.atto".to_owned(), "pub fnc extension(int n): int { return n + 1; }".to_owned())];
    for main in [
        "import extension from './dep.atto'; pub fnc main(): int { return extension(1); }",
        "import extension as next from './dep.atto'; pub fnc main(): int { return next(1); }",
        "import fnc extension from './dep.atto'; pub fnc main(): int { return extension(1); }",
        "import namespace extension from './dep.atto'; pub fnc main(): int { return extension.extension(1); }",
    ] {
        one_hop(main, &files).unwrap_or_else(|d| panic!("{main}: {d}"));
    }
}

/// A source file cannot spell the names or records the linker generates.
#[test]
fn generated_names_cannot_be_forged() {
    let files = [("dep.atto".to_owned(), "extension mtd (int self) hidden(): int { return 1; }".to_owned())];
    for main in [
        "import namespace dep from './dep.atto'; pub fnc main(): int { return __atto_file_import_0.hidden(1); }",
        "import namespace dep from './dep.atto'; pub fnc main(): int { \
            return __atto_internal_module_20___atto_file_import_0_20_extension_int(1); }",
    ] {
        assert_eq!(one_hop(main, &files).unwrap_err().code, "E_RESERVED", "{main}");
    }
}
