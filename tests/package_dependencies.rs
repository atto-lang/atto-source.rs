//! `[dependencies]` and `import … from pkg`, through the real `attoc`. The
//! cases are in package-dependencies.mjs, which also runs the built guests.
use std::process::Command;

#[test]
fn packages_build_run_and_fail_as_the_spec_says() {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tests/package-dependencies.mjs", env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}
