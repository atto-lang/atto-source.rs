//! `define const` and `import const` (atto-spec language/file-module-const-v1.md
//! and constant-imports-v1.md), through the real `attoc`. file_constants.mjs
//! compiles the fixtures and runs the built guests.
use std::process::Command;

#[test]
fn constants_compile_run_and_fail_as_the_spec_says() {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tests/file_constants.mjs", env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}
