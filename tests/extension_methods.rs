//! Extension methods on int, bool and string (atto-spec S-69).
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
    assert_eq!(found.len(), 11);
    for (name, source) in found {
        let wasm = compile(&source).unwrap_or_else(|d| panic!("{name}: {d}"));
        assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0", "{name}");
        assert_eq!(wasm, compile(&source).unwrap(), "{name}");
    }
}

#[test]
fn rejected_programs_report_the_intended_code_and_line() {
    let found = fixtures("reject-");
    assert_eq!(found.len(), 35);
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
    assert_eq!(found.len(), 14);
    for (name, main) in found {
        let wasm = one_hop(&main, &files).unwrap_or_else(|d| panic!("{name}: {d}"));
        assert_eq!(wasm, one_hop(&main, &files).unwrap(), "{name}");
        // The transitive linker does not link constants of any kind.
        if name.contains("constant") { continue; }
        transitive(&with_support(&main, &files)).unwrap_or_else(|(_, d)| panic!("{name}: transitive: {d}"));
    }
}

#[test]
fn both_file_linkers_reject_with_the_same_code() {
    let (found, files) = (import_fixtures("reject-"), support());
    assert_eq!(found.len(), 23);
    for (name, main) in found {
        let expected = main.lines().next().unwrap().strip_prefix("// expect-error: ").unwrap();
        let (code, line) = expected.split_once(':').map_or((expected, None), |(c, l)| (c, Some(l.parse::<u32>().unwrap())));
        let first = one_hop(&main, &files).expect_err(&name);
        assert_eq!(first.code, code, "{name}: {first}");
        if let Some(line) = line { assert_eq!(first.pos.line, line, "{name}: {first}"); }
        // Compiler-owned and package sources never reach the project graph.
        if name.contains("-source") || name.contains("constant") { continue; }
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

const INTS: &str = "use namespace ints;\n\
    pub extension mtd (int self) step(): int { return self.half() + one(); }\n\
    pub extension mtd (string self) loud(): string { return self + \"!\"; }\n\
    extension mtd (int self) half(): int { return Integer.div_trunc(self, 2); }\n\
    fnc one(): int { return 1; }\n\
    pub fnc double(int n): int { return n * 2; }\n";

fn package(main: &str, files: &[(&str, &str)]) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    use atto_compiler::linker::{compile_linked, LinkUnit};
    let units: Vec<_> = std::iter::once(&("main.atto", main)).chain(files)
        .map(|&(path, source)| LinkUnit { path, source, package: "demo@1.0.0" }).collect();
    compile_linked("main.atto", &units)
}

/// Package mode has its own linker, which joins files as source text.
#[test]
fn packages_link_imported_extensions() {
    let middle = ("middle.atto", "use namespace middle;\nimport extension step from './ints.atto';\n\
        pub fnc twice(int n): int { return n.step().step(); }\n");
    for (main, files) in [
        ("import extension step, loud as shout from './ints.atto';\n\
          pub fnc main(): int { stdio.println('a'.shout()); return 82.step(); }", vec![("ints.atto", INTS)]),
        ("import namespace ints from './ints.atto';\npub fnc main(): int { return ints.step(82); }", vec![("ints.atto", INTS)]),
        ("import fnc double, extension step from './ints.atto';\n\
          extension mtd (int self) double(): int { return self + 1; }\n\
          pub fnc main(): int { return double(20).step().double(); }", vec![("ints.atto", INTS)]),
        ("import fnc twice from './middle.atto';\npub fnc main(): int { return twice(160); }", vec![("ints.atto", INTS), middle]),
    ] {
        let wasm = package(main, &files).unwrap_or_else(|d| panic!("{main}: {d}"));
        assert_eq!(wasm, package(main, &files).unwrap(), "{main}");
    }
    let leak = "import fnc twice from './middle.atto';\npub fnc main(): int { return twice(1).step(); }";
    assert_eq!(package(leak, &[("ints.atto", INTS), middle]).unwrap_err().code, "E_TYPE");
}

#[test]
fn packages_reject_invalid_extension_imports() {
    let one = "pub fnc main(): int { return 1; }";
    for (code, head, body) in [
        ("E_PRIVATE", "import extension half", one),
        ("E_PRIVATE", "import namespace ints", "pub fnc main(): int { return ints.half(4); }"),
        ("E_IMPORT_KIND", "import extension double", one),
        ("E_IMPORT_KIND", "import fnc step", "pub fnc main(): int { return step(1); }"),
        ("E_IMPORT_KIND", "import fnc { step }", "pub fnc main(): int { return step(1); }"),
        ("E_UNBOUND", "import extension missing", one),
        ("E_TYPE", "import namespace ints", "pub fnc main(): int { return 1.step(); }"),
        ("E_DUPLICATE", "import extension step", "extension mtd (int self) step(): int { return 1; }\npub fnc main(): int { return 1; }"),
        ("E_EXTENSION_SHADOWS_MEMBER", "import extension loud as trim", one),
        ("E_SCOPE", "import extension step", "define module M as\n pub extension mtd (int self) x(): int { return 1; }\nend\npub fnc main(): int { return 1; }"),
        ("E_SCOPE", "import extension step", "define class M as\n extension mtd (int self) x(): int { return 1; }\nend\npub fnc main(): int { return 1; }"),
    ] {
        let main = format!("{head} from './ints.atto';\n{body}");
        let d = package(&main, &[("ints.atto", INTS)]).expect_err(&main);
        assert_eq!(d.code, code, "{main}: {d}");
    }
    let module = "define pub module Lib as\n pub extension mtd (int self) step(): int { return 1; }\nend\n";
    let main = "import module Lib from './lib.atto';\npub fnc main(): int { return Lib.step(1); }";
    assert_eq!(package(main, &[("lib.atto", module)]).unwrap_err().code, "E_SCOPE");
}

/// Compile a package from disk, as `attoc --package-root` does.
fn package_on_disk(name: &str, main: &str, files: &[(&str, &str)]) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    let root = std::env::temp_dir().join(format!("atto-extension-{}-{name}", std::process::id()));
    std::fs::create_dir_all(root.join("src/support")).unwrap();
    std::fs::write(root.join(".atto.pkg.toml"), "[package]\nname = \"demo\"\nversion = \"1.0.0\"\n").unwrap();
    for (path, source) in std::iter::once(&("main.atto", main)).chain(files) {
        std::fs::write(root.join("src").join(path), source).unwrap();
    }
    let result = atto_compiler::package_resolver::compile_package(&root, "src/main.atto");
    std::fs::remove_dir_all(&root).unwrap();
    result
}

/// Class and struct receivers need package mode: plain file imports do not link types.
#[test]
fn package_fixtures_report_the_intended_codes() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/extension-methods-v1/package");
    let read = |path: String| std::fs::read_to_string(path).unwrap();
    let mut support: Vec<(String, String)> = std::fs::read_dir(format!("{dir}/support")).unwrap()
        .map(|entry| format!("support/{}", entry.unwrap().file_name().to_str().unwrap()))
        .map(|name| (name.clone(), read(format!("{dir}/{name}")))).collect();
    support.sort();
    let support: Vec<(&str, &str)> = support.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
    let (mut accepted, mut rejected) = (0, 0);
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if !name.ends_with(".atto") { continue; }
        let source = read(format!("{dir}/{name}"));
        // The linker rejects files that nothing imports.
        // The files that the program reaches by its imports.
        let mut used: Vec<(&str, &str)> = Vec::new();
        let mut texts = vec![source.as_str()];
        while let Some(text) = texts.pop() {
            for &(path, body) in &support {
                let file = path.trim_start_matches("support/");
                if text.contains(&format!("/{file}\"")) && !used.iter().any(|(seen, _)| *seen == path) {
                    used.push((path, body));
                    texts.push(body);
                }
            }
        }
        match source.lines().next().unwrap().strip_prefix("// expect-error: ") {
            Some(code) => {
                let d = package_on_disk(&name, &source, &used).expect_err(&name);
                assert_eq!(d.code, code, "{name}: {d}");
                assert!(!d.message.contains("__atto") && !d.message.contains("extension self"), "{name}: {d}");
                rejected += 1;
            }
            None => {
                package_on_disk(&name, &source, &used).unwrap_or_else(|d| panic!("{name}: {d}"));
                accepted += 1;
            }
        }
    }
    assert_eq!((accepted, rejected), (20, 30));
}
