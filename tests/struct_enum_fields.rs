//! Structs and records with enums as fields, through the real `attoc`.
//! struct_enum_fields.mjs compiles the fixtures and runs the built guests.
use std::process::Command;

#[test]
fn structs_hold_enums_of_plain_values() {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tests/struct_enum_fields.mjs", env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}
