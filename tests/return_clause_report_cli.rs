//! Native producer CLI uses the same checked library path, with no artifact writes.
use std::{fs, path::PathBuf, process::Command, sync::atomic::{AtomicUsize, Ordering}};
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("atto-return-clause-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[test]
fn report_cli_matches_checked_library_and_rejects_without_output() {
    let fixture = Fixture::new();
    let path = fixture.0.join("main.atto");
    let sha = "a".repeat(40);
    let config = "b".repeat(64);
    let snapshot = "c".repeat(64);
    let invoke = |unit: &str, revision: &str| {
        Command::new(env!("CARGO_BIN_EXE_attoc"))
            .arg("--return-clause-report").arg(&path)
            .args([unit, revision, &config, &snapshot])
            .current_dir(&fixture.0).output().unwrap()
    };
    let source = "/* é */ fnc truth(): infer { return true; }\r\npub fnc main() -> infer { return 42; }";
    fs::write(&path, source).unwrap();
    let output = invoke("main.atto", &sha);
    assert!(output.status.success(), "{:?}", output.stderr);
    assert!(output.stderr.is_empty());
    let expected = atto_compiler::index_facts::emit_return_clause_report(source, "main.atto", &sha, &config, &snapshot).unwrap();
    assert_eq!(output.stdout, format!("{expected}\n").as_bytes());
    for (unit, revision) in [("../main.atto", sha.as_str()), ("main.atto", "not-a-sha")] {
        let output = invoke(unit, revision);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    for source in [
        "pub fnc main(): int { return true; }",
        "pub fnc main(): int { return missing; }",
        "pub fnc main(): int { if true { return 42; } return 0; }",
    ] {
        fs::write(&path, source).unwrap();
        let output = invoke("main.atto", &sha);
        assert!(!output.status.success(), "{source}");
        assert!(output.stdout.is_empty());
    }
    #[cfg(unix)]
    {
        // The report must not follow a symlink to unrelated source.
        fs::remove_file(&path).unwrap();
        let target = fixture.0.join("target.atto");
        fs::write(&target, source).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let output = invoke("main.atto", &sha);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        fs::remove_file(&path).unwrap();
        fs::remove_file(&target).unwrap();
    }
    fs::write(&path, [0xff, 0xfe]).unwrap();
    assert!(!invoke("main.atto", &sha).status.success());
    fs::write(&path, vec![b' '; 65537]).unwrap();
    let output = invoke("main.atto", &sha);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}
