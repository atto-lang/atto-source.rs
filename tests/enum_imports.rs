//! `import enum` and enums behind an imported namespace, through the real
//! `attoc`. enum_imports.mjs compiles the fixtures and runs the built guests.
use std::process::Command;

#[test]
fn imported_enums_compile_run_and_fail_as_the_spec_says() {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tests/enum_imports.mjs", env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}
