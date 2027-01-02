//! Generators of several frame sizes, built by the real `attoc` and run. The
//! cases are in generator-execution.mjs.
use std::process::Command;

#[test]
fn generator_guests_run_and_reuse_their_frames() {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tests/generator-execution.mjs", env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}
