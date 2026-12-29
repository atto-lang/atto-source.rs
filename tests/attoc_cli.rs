//! CLI smoke tests exercise the actual attoc binary and shared .atto fixtures.
use std::process::Command;

fn attoc(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .expect("attoc must be launchable")
}

#[test]
fn check_only_accepts_valid_atto_without_emitting_wasm() {
    let output = attoc(&["--check", "tests/fixtures/pass/01-answer.atto"]);
    assert!(output.status.success(), "{:?}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.is_empty(), "--check must not emit binary output");
    assert!(output.stderr.is_empty());
}

#[test]
fn check_only_preserves_compiler_diagnostics_and_exit_codes() {
    let output = attoc(&["--check", "tests/fixtures/fail/02-param-reassign.atto"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty(), "failed checking must have diagnostics");
}

#[test]
fn cli_help_and_bad_arguments_do_not_generate_artifacts() {
    for flag in ["--help", "-h"] {
        let output = attoc(&[flag]);
        assert!(output.status.success());
        assert!(output.stdout.starts_with(b"usage: attoc"));
    }
    let output = attoc(&["--check", "tests/fixtures/pass/01-answer.atto", "-o", "out.wasm"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}

#[test]
fn default_compile_still_emits_wasm_to_stdout() {
    let output = attoc(&["tests/fixtures/pass/01-answer.atto"]);
    assert!(output.status.success(), "{:?}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.starts_with(b"\0asm\x01\0\0\0"));
}

#[test]
fn portable_jsonl_preserves_typed_unresolved_value() {
    use std::fs;
    use std::path::PathBuf;

    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!(
        "attoc-portable-provenance-{}",
        std::process::id()
    ));
    fs::create_dir(&root).expect("fresh test directory");
    let _cleanup = Cleanup(root.clone());
    let cases = [
        ("valid.atto", "pub fnc main(): int { return 7; }\n", 0),
        ("invalid.atto", "pub fnc main(): int { return missing_name; }\n", 1),
        ("unicode.atto", "// café\npub fnc main(): int { return missing_name; }\n", 1),
        ("unsupported.atto", "pub fnc main(): int { return 1+2; }\n", 2),
    ];
    for (file, source, expected) in cases {
        fs::write(root.join(file), source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_attoc"))
            .current_dir(&root)
            .args(["--diagnostic-format=jsonl", "--check", file])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(expected), "{file}: {out:?}");
        assert!(out.stdout.is_empty(), "{file}: emitted an artifact");
        let stderr = String::from_utf8(out.stderr).unwrap();
        match expected {
            0 => assert!(stderr.is_empty()),
            1 => {
                let start = source.find("missing_name").unwrap();
                let end = start + "missing_name".len();
                assert_eq!(stderr, format!(
                    "{{\"schemaVersion\":1,\"code\":\"ATTO-E-NAME-UNRESOLVED\",\"severity\":\"error\",\"phase\":\"resolve\",\"message\":\"Cannot resolve name 'missing_name'.\",\"subject\":\"missing_name\",\"primary\":{{\"file\":\"{file}\",\"startByte\":{start},\"endByte\":{end}}},\"related\":[],\"fixes\":[]}}\n"
                ));
            }
            2 => {
                assert!(stderr.contains("\"code\":\"ATTO-E-CAPABILITY-UNSUPPORTED\""));
                assert!(stderr.contains("\"subject\":null,\"primary\":null"));
                assert_eq!(stderr.lines().count(), 1);
            }
            _ => unreachable!(),
        }
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), source);
    }
    assert_eq!(fs::read_dir(&root).unwrap().count(), 4);
}

#[test]
fn explicit_set_preserves_scalar_copy_and_mutability() {
    use std::fs;
    use std::path::PathBuf;
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }
    let root = std::env::temp_dir().join(format!("attoc-set-literal-{}",std::process::id()));
    fs::create_dir(&root).unwrap();
    let _cleanup = Cleanup(root.clone());
    for (name, source, success) in [
        ("copy", "pub fnc main(): int { let mut int v = 21; const int y = v; set v <- 20; return v+y+1; }", true),
        ("fixed", "pub fnc main(): int { const int v = 21; set v <- 20; return v; }", false),
        ("wrong_type", "pub fnc main(): int { let bool v = true; set v <- 20; return 42; }", false),
        ("nonliteral", "pub fnc main(): int { let int v = 21; set v <- v+1; return v; }", true),
        ("self_transfer", "pub fnc main(): int { let int v = 21; set v <- v; return v; }", false),
    ] {
        let path = root.join(format!("{name}.atto"));
        let artifact = root.join(format!("{name}.wasm"));
        fs::write(&path, source).unwrap();
        let out = attoc(&[path.to_str().unwrap(), "-o", artifact.to_str().unwrap()]);
        assert_eq!(out.status.success(), success, "{name}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(artifact.exists(), success, "{name}: artifact admission");
        if success {
            assert!(fs::read(&artifact).unwrap().starts_with(b"\0asm"));
            let expected = if name == "nonliteral" { "22" } else { "42" };
            assert!(std::process::Command::new("node")
                .args(["-e", "const m = new WebAssembly.Module(require('fs').readFileSync(process.argv[1])); if (new WebAssembly.Instance(m).exports.main() !== BigInt(process.argv[2])) process.exit(1)"])
                .arg(&artifact).arg(expected).status().unwrap().success());
        } else {
            assert_eq!(out.status.code(), Some(1));
            assert!(!out.stderr.is_empty());
        }
    }
}

#[test]
fn implicit_local_profile_keeps_legacy_and_rejects_scope_escape() {
    let class = "define class Cell as pub let int number = 21; end\n";
    let good = format!("{class}pub fnc main(): int {{ const Cell v = new Cell(); const Cell y = v; const z = y; return v.number+y.number+z.number; }}");
    assert!(atto_compiler::compile(&good).is_err());
    assert!(atto_compiler::compile_implicit_local_loans_v1(&good).unwrap().starts_with(b"\0asm"));
    for body in [
        "const Cell v = new Cell(); const Cell y = v; const Cell w = take! v; return w.number;",
        "const Cell v = new Cell(); const Cell y = v; const Cell w = take! y; return w.number;",
        "const Cell v = new Cell(); const Cell y = v; y.number = 42; return y.number;",
        "const Cell v = new Cell(); val Cell y = v; return y.number;",
        "const Cell v = new Cell(); const Cell y = v; block { const Cell v = new Cell(); } return y.number;",
    ] {
        let source=format!("{class}pub fnc main(): int {{ {body} }}");
        assert!(atto_compiler::compile_implicit_local_loans_v1(&source).is_err(),"{body}");
    }
    let returned=format!("{class}fnc bad(): Cell {{ const Cell v = new Cell(); const Cell y = v; return v; }} pub fnc main(): int {{ return 0; }}");
    assert!(atto_compiler::compile_implicit_local_loans_v1(&returned).is_err());
}

#[test]
fn implicit_local_profile_scoped_scalar_update_and_lexical_fences() {
    let class = "define class Cell as pub let int number = 21; end\n";
    let make = |body:&str| format!("{class}pub fnc main(): int {{ {body} }}");
    let good=make("const Cell v = new Cell(); let int n = 0; block { const Cell y = v; set n = y.number; } const Cell w = take! v; return n+w.number;");
    assert!(atto_compiler::compile_implicit_local_loans_v1(&good).unwrap().starts_with(b"\0asm"));
    for (body,code) in [
        ("const Cell v = new Cell(); const Cell y = v; const Cell w = take! v; return w.number;", "E_BORROW"),
        ("const Cell v = new Cell(); const Cell y = v; const Cell w = take! y; return w.number;", "E_BORROW"),
        ("const Cell v = new Cell(); const Cell y = v; y.number = 42; return y.number;", "E_BORROW"),
        ("const Cell v = new Cell(); const Cell y = v; const z = y; const Cell w = take! v; return w.number;", "E_BORROW"),
        ("let Cell v = new Cell(); const Cell y = v; set v = 42; return y.number;", "E_LOCAL_LOAN_PROFILE"),
        ("const Cell v = new Cell(); const Cell w = take! v; const Cell y = v; return y.number;", "E_MOVED"),
    ] {
        let err=atto_compiler::compile_implicit_local_loans_v1(&make(body)).unwrap_err();
        assert_eq!(err.code,code,"{body}: {err:?}");
    }
}
