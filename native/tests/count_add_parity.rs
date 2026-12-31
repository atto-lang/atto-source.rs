#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use std::{fs, process::Command};
#[test]
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn emitted_count_addition() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../parity/counts");
    let object =
        oreslang_source_rs::compile_checked_i64(include_str!("../../parity/counts/add.atto"))
            .unwrap();
    let dir = std::env::temp_dir().join(format!("atto-count-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("guest.o"), object).unwrap();
    assert!(Command::new("cc")
        .current_dir(&dir)
        .args(["-std=c11", "-O2", "-no-pie"])
        .arg(root.join("driver.c"))
        .args(["guest.o", "-o", "driver"])
        .status()
        .unwrap()
        .success());
    let out = Command::new("timeout")
        .current_dir(&dir)
        .args(["30", "./driver"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"count addition values=86 overflow=35\n");
}
