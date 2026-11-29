//! The native compiler recorder is a host-side sidecar, never guest code.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "atto-index-aot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&p).unwrap();
        Self(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn index_flag_preserves_exact_guest_artifacts_and_rejects_invalid_source() {
    let temp = Temp::new();
    let root = &temp.0;
    let cases = [
        "fnc helper(int x) -> int { return x + 1; } fnc main() -> int { return helper(41); }",
        "fnc main() -> int { const int x = 40; const int y = x + 2; return y; }",
    ];
    for source in cases {
        std::fs::write(root.join("case.atto"), source).unwrap();
        let plain = run(root, &["case.atto", "-o", "plain.wasm"]);
        assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));
        let indexed = run(root, &["--index", "facts.jsonl", "--index-unit", "case.atto",
            "case.atto", "-o", "indexed.wasm"]);
        assert!(indexed.status.success(), "{}", String::from_utf8_lossy(&indexed.stderr));
        let bytes = std::fs::read(root.join("plain.wasm")).unwrap();
        assert!(bytes.starts_with(b"\0asm"));
        assert_eq!(bytes, std::fs::read(root.join("indexed.wasm")).unwrap(),
            "indexing altered emitted Wasm");
        let facts = std::fs::read_to_string(root.join("facts.jsonl")).unwrap();
        assert!(facts.contains("atto-index-facts-v1"));
        assert!(facts.contains("\"outcome\":\"accepted\""));
        let checked = run(root, &["--check", "case.atto", "--index", "check.jsonl",
            "--index-unit", "case.atto"]);
        assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));
        assert_eq!(facts, std::fs::read_to_string(root.join("check.jsonl")).unwrap(),
            "check-only and code generation must record identical facts for this profile");
    }
    std::fs::write(root.join("bad.atto"), "fnc main() -> int { return missing; }").unwrap();
    let plain = run(root, &["bad.atto", "-o", "bad-plain.wasm"]);
    let indexed = run(root, &["bad.atto", "--index", "bad.jsonl", "-o", "bad-indexed.wasm"]);
    assert_eq!(plain.status.code(), Some(1));
    assert_eq!(indexed.status.code(), plain.status.code());
    assert_eq!(indexed.stderr, plain.stderr);
    assert!(!root.join("bad-plain.wasm").exists());
    assert!(!root.join("bad-indexed.wasm").exists());
    let facts = std::fs::read_to_string(root.join("bad.jsonl")).unwrap();
    assert!(facts.contains("\"outcome\":\"rejected\""));
}

#[test]
fn unsupported_index_modes_never_publish_a_sidecar(){
    let temp=Temp::new();let root=&temp.0;
    std::fs::write(root.join("case.atto"),"fnc main() -> int { return 42; }").unwrap();
    for args in [&["--verify=strict","--check","case.atto","--index","facts.jsonl"][..],
                 &["--package","case.atto","--index","facts.jsonl"][..]] {
        assert!(!run(root,args).status.success());
        assert!(!root.join("facts.jsonl").exists());
    }
}

#[test]
fn canonical_unit_identity_admission(){
    let temp=Temp::new();let root=&temp.0;
    std::fs::write(root.join("main.atto"),"fnc main(): int { return 42; }").unwrap();
    for bad in ["", "/main.atto", "./main.atto", "a/../main.atto", "a//main.atto", "a\\main.atto", "a:b.atto", "a\u{85}.atto"] {
        let out=run(root,&["--check","main.atto","--index","facts.jsonl","--index-unit",bad]);
        assert_eq!(out.status.code(),Some(2),"{bad:?}");
        assert!(!root.join("facts.jsonl").exists());
    }
    let absolute=root.join("main.atto");
    assert_eq!(run(root,&["--check",absolute.to_str().unwrap(),"--index","facts.jsonl"]).status.code(),Some(2));
    assert!(!root.join("facts.jsonl").exists());
    let out=run(root,&["--check","main.atto","--index","facts.jsonl","--index-unit","src/日本.atto"]);
    assert!(out.status.success(),"{:?}",out.stderr);
    assert!(std::fs::read_to_string(root.join("facts.jsonl")).unwrap().contains("src/日本.atto"));
}
