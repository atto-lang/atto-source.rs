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
fn explicit_literal_set_preserves_scalar_copy_and_mutability() {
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
        ("nonliteral", "pub fnc main(): int { let int v = 21; set v <- v+1; return v; }", false),
    ] {
        let path = root.join(format!("{name}.atto"));
        let artifact = root.join(format!("{name}.wasm"));
        fs::write(&path, source).unwrap();
        let out = attoc(&[path.to_str().unwrap(), "-o", artifact.to_str().unwrap()]);
        assert_eq!(out.status.success(), success, "{name}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(artifact.exists(), success, "{name}: artifact admission");
        if success {
            assert!(fs::read(&artifact).unwrap().starts_with(b"\0asm"));
        } else {
            assert_eq!(out.status.code(), Some(1));
            assert!(!out.stderr.is_empty());
        }
    }
}
