//! Text and enums with fields as actor mail, as real guests (docs/BYTE_MAIL_V1.md).
use std::process::Command;

#[test]
fn text_and_enums_with_fields_are_mail() {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tests/byte_mail.mjs", env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}
