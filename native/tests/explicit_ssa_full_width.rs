#![cfg(target_os = "linux")]
use oreslang_source_rs::compile_explicit_ssa_i64;
use std::{
    fs,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn full_width_checked_ssa_native_abi() {
    let source = concat!(
        "pub fnc scalar_sum(int a, int b): int { mut int x = a; set x += b; return x; } ",
        "pub fnc scalar_delta(int a, int b): int { mut int x = a; const old = x; ",
        "set x += b; return x - old; }"
    );
    let object =
        compile_explicit_ssa_i64(source).expect("compile actual native checked SSA object");
    assert!(object.starts_with(b"\x7fELF"));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "atto-ssa-full-width-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir(&dir).unwrap();
    struct Clean(std::path::PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _clean = Clean(dir.clone());
    fs::write(dir.join("guest.o"), object).unwrap();
    fs::write(
        dir.join("driver.c"),
        include_str!("fixtures/ssa_full_width_driver.c"),
    )
    .unwrap();
    let link = Command::new("cc")
        .current_dir(&dir)
        .args([
            "-std=c11", "-Wall", "-Wextra", "-Werror", "driver.c", "guest.o", "-o", "probe",
        ])
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let values = [
        i64::MIN,
        i64::MIN + 1,
        -(1_i64 << 53) - 1,
        -256,
        -1,
        0,
        1,
        256,
        (1_i64 << 53) + 1,
        i64::MAX - 1,
        i64::MAX,
    ];
    let (mut admitted, mut overflow) = (0, 0);
    for a in values {
        for b in values {
            for mode in ["sum", "delta"] {
                let output = Command::new(dir.join("probe"))
                    .current_dir(&dir)
                    .arg(mode)
                    .arg(a.to_string())
                    .arg(b.to_string())
                    .output()
                    .unwrap();
                match i64::try_from(i128::from(a) + i128::from(b)) {
                    Ok(sum) => {
                        let expected = if mode == "sum" { sum } else { b };
                        assert!(output.status.success(), "{mode} {a} {b}: {:?}", output);
                        assert_eq!(
                            output.stdout,
                            format!("{expected}\n").into_bytes(),
                            "{mode} {a} {b}"
                        );
                        assert!(output.stderr.is_empty());
                        admitted += 1;
                    }
                    Err(_) => {
                        use std::os::unix::process::ExitStatusExt;
                        assert!(
                            output.status.signal().is_some(),
                            "expected native trap: {mode} {a} {b}: {:?}",
                            output
                        );
                        assert!(output.stdout.is_empty());
                        overflow += 1;
                    }
                }
            }
        }
    }
    assert_eq!((admitted, overflow), (186, 56));
    // Driver usage errors are distinct from a guest arithmetic trap.
    let malformed: &[&[&str]] = &[
        &[],
        &["unknown", "1", "2"],
        &["sum", "9223372036854775808", "0"],
        &["sum", "-9223372036854775809", "0"],
        &["sum", "1x", "0"],
        &["sum", "", "0"],
    ];
    for args in malformed {
        let output = Command::new(dir.join("probe"))
            .current_dir(&dir)
            .args(args.iter().copied())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty() && output.stderr.is_empty());
    }
    println!(
        "SSA_FULL_WIDTH_ABI_PASS admitted={admitted} overflow={overflow} malformed={}",
        malformed.len()
    );
}
