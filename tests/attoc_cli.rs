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
