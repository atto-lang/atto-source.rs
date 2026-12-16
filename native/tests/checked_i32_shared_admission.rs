//! Admission gap probe only: checked-i64 must not silently widen explicit i32.
//! Replace this gate with actual typed native execution when i32 is supported.
use oreslang_source_rs::compile_checked_i64;
use serde_json::Value;
use std::{path::Path, process::Command};

#[test]
fn shared_i32_is_not_silently_widened_by_checked_i64_pilot() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/checked-i32-guarded-guest-v1.json");
    let digest = Command::new("git")
        .arg("hash-object")
        .arg(path)
        .output()
        .expect("verify fixture identity");
    assert!(digest.status.success());
    assert_eq!(
        String::from_utf8(digest.stdout).unwrap().trim(),
        "feb5b7b3ddeb226af4a96005c87be33821390470"
    );
    let manifest: Value =
        serde_json::from_str(include_str!("fixtures/checked-i32-guarded-guest-v1.json"))
            .expect("valid pinned manifest");
    assert_eq!(manifest["status"], "SOURCE_ONLY_UNATTESTED");
    let control = compile_checked_i64("pub fnc main(): int { return 42; }")
        .expect("existing signed-i64 control compiles");
    assert!(!control.is_empty());
    let mut count = 0;
    for (group, expected) in [("positive", 10), ("negative", 8)] {
        let cases = manifest[group].as_array().expect("fixture list");
        assert_eq!(cases.len(), expected);
        for case in cases {
            let source = case["source"].as_str().expect("exact source");
            let id = case["id"].as_str().expect("case id");
            let error = compile_checked_i64(source)
                .expect_err("explicit i32 must not silently use checked-i64 ABI");
            assert!(!error.is_empty(), "{id}: missing diagnostic");
            println!("CHECKED_I32_UNSUPPORTED {id}: {error}");
            count += 1;
        }
    }
    assert_eq!(count, 18);
    println!("CHECKED_I32_ADMISSION_GAP sources=18 native_guest_execution=0");
}
