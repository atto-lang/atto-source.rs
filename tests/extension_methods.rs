//! File-local extension methods on int and bool (atto-spec S-64, slice 1).
//! Guest results are checked by tests/extension_methods_guest.mjs.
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

/// Imported files admit only `fnc`, so a dependency cannot activate an
/// extension in its importer, whether or not the importer uses it.
#[test]
fn a_dependency_cannot_activate_an_extension() {
    let dependency = "pub extension mtd (int self) one(): int { return 1; }\npub fnc two(): int { return 2; }";
    for main in [
        "import fnc two from \"./dep.atto\"; pub fnc main(): int { return two(); }",
        "import fnc two from \"./dep.atto\"; pub fnc main(): int { return 5.one() + two(); }",
        "import namespace dep from \"./dep.atto\"; pub fnc main(): int { return 5.one() + dep.two(); }",
    ] {
        let d = compile_with_imports(main, Path::new("main.atto"),
            |_| Ok::<_, io::Error>(dependency.to_owned())).unwrap_err();
        assert_eq!(d.code, "E_UNSUPPORTED", "{main}: {d}");
        assert!(d.message.contains("imported files support only"), "{main}: {d}");
    }
}

/// The file linker parses its input before extension headers are lowered, and
/// already refuses attached `mtd` declarations the same way. Until it learns
/// both, the combination must stay a rejection.
#[test]
fn an_importing_file_cannot_declare_extensions_yet() {
    let main = "import fnc two from \"./dep.atto\";\n\
        extension mtd (int self) plus_one(): int { return self + 1; }\n\
        pub fnc main(): int { return two().plus_one(); }";
    let d = compile_with_imports(main, Path::new("main.atto"),
        |_| Ok::<_, io::Error>("pub fnc two(): int { return 2; }".to_owned())).unwrap_err();
    assert_eq!((d.code, d.pos.line), ("E_TOPLEVEL", 2), "{d}");
}
