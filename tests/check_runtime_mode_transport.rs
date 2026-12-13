//! Exact native compiler transport checks. No guest execution or permission grant.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn default_runtime_policy_is_check_only_and_preserves_source_verdict() {
    let root = Fixture(std::env::temp_dir().join(format!(
        "atto-check-transport-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    )));
    fs::create_dir(&root.0).unwrap();
    fs::write(root.0.join("valid.atto"), "pub fnc main(): int { return 42; }\n").unwrap();
    fs::write(root.0.join("invalid.atto"), "pub fnc main(): int { return true; }\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_attoc"))
            .current_dir(&root.0)
            .args(args)
            .output()
            .unwrap()
    };
    for (source, code) in [("valid.atto", 0), ("invalid.atto", 1)] {
        let direct = run(&["--check", source]);
        let forwarded = run(&["--permission-check=runtime", "--check", source]);
        assert_eq!(direct.status.code(), Some(code), "{direct:?}");
        assert_eq!(forwarded.status.code(), Some(code), "{forwarded:?}");
        assert_eq!(forwarded.stdout, direct.stdout);
        assert_eq!(forwarded.stderr, direct.stderr);
    }

    for args in [
        vec!["--permission-check=compile", "--check", "valid.atto"],
        vec!["--permission-check=runtime", "--permission-check=runtime", "--check", "valid.atto"],
        vec!["--permission-check=runtime", "--allow-all", "--check", "valid.atto"],
        vec!["--verify=strict", "--permission-check=runtime", "--check", "valid.atto"],
        vec!["--permission-check=runtime", "--check", "valid.atto", "--index", "unexpected.jsonl"],
        vec!["--permission-check=runtime", "--allow-read=*", "--check", "valid.atto"],
        vec!["--permission-check=runtime", "--deny-read=*", "--check", "valid.atto"],
        vec!["--permission-check=runtime", "valid.atto", "-o", "unexpected.wasm"],
        vec!["--permission-check=runtime", "--check", "valid.atto", "-o", "unexpected.wasm"],
    ] {
        let result = run(&args);
        assert_eq!(result.status.code(), Some(2), "{args:?}: {result:?}");
        assert!(!root.0.join("unexpected.wasm").exists());
    }
    let files = fs::read_dir(&root.0).unwrap().count();
    assert_eq!(files, 2, "check-only transport must not publish artifacts");
}
