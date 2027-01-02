//! Files of one namespace use each other's top-level names, through the real
//! `attoc`. The cases are in the two scripts, which also run the guests.
use std::process::Command;

fn run(script: &str) {
    let out = Command::new("node").current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([script, env!("CARGO_BIN_EXE_attoc")]).output().expect("node");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    print!("{text}");
}

#[test]
fn files_of_a_namespace_share_their_names() { run("tests/namespace-access.mjs"); }

#[test]
fn a_program_in_two_files_is_the_same_program() { run("tests/namespace-split.mjs"); }
