use oreslang_source_rs::{compile_checked_i64, compile_checked_u64, compile_static_admitted_i64};

#[test]
fn static_admission_rejects_eager_overflow() {
    for body in [
        "return 9223372036854775807 + 1;",
        "return -9223372036854775808 - 1;",
        "return 3037000500 * 3037000500;",
        "const x: int = -9223372036854775808; return -x;",
        "const x: int = 9223372036854775807; return x + 1;",
        "const unused: int = 9223372036854775807 + 1; return 42;",
        "return (9223372036854775807 + 1) * 0;",
        "return ignore(9223372036854775807 + 1);",
        "return ignore(1) + (9223372036854775807 + 1);",
    ] {
        let src =
            format!("pub fnc main(): int {{ {body} }} fnc ignore(int n): int {{ return n; }}");
        let err = compile_static_admitted_i64(&src).expect_err("statically known overflow");
        assert!(err.starts_with("checked_overflow:"), "{body}: {err}");
    }
}

#[test]
fn safe_and_unknown_inputs_still_emit_checked_objects() {
    for src in [
        "pub fnc main(): int { return 9223372036854775807 - 1; }",
        "pub fnc main(): int { return -9223372036854775808 + 1; }",
        "pub fnc main(): int { return (-7) * (-6); }",
        "pub fnc main(): int { const x: int = 40; return x + 2; }",
        "pub fnc main(): int { return inc(41); } fnc inc(int x): int { return x + 1; }",
    ] {
        let bytes = compile_static_admitted_i64(src).expect("checked object");
        assert_eq!(
            bytes,
            compile_checked_i64(src).unwrap(),
            "unchanged emitter: {src}"
        );
    }
}

#[test]
fn runtime_checked_profile_retains_trap_admission() {
    let src = "pub fnc main(): int { return 9223372036854775807 + 1; }";
    assert!(compile_checked_i64(src).is_ok());
    assert!(
        oreslang_source_rs::compile(src).is_ok(),
        "legacy wrapping mode"
    );
    // This u64 constant is outside signed i64 but valid in the unsigned profile.
    assert!(compile_checked_u64("pub fnc main(): u64 { return 18446744073709551615; }").is_ok());
}

#[cfg(target_os = "linux")]
#[test]
fn admitted_source_links_and_executes_real_native_object() {
    use std::{
        fs,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("atto-static-i64-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    struct Clean(std::path::PathBuf);
    impl Drop for Clean {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _clean = Clean(dir.clone());
    let object = dir.join("guest.o");
    let guest = dir.join("guest");
    let source = "pub fnc main(): int { const x: int = 9223372036854775807; return x - 9223372036854775765; }";
    let bytes = compile_static_admitted_i64(source).unwrap();
    assert!(bytes.starts_with(b"\x7fELF"));
    fs::write(&object, bytes).unwrap();
    let link = Command::new("cc")
        .arg(&object)
        .arg("-o")
        .arg(&guest)
        .output()
        .unwrap();
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    assert_eq!(Command::new(&guest).status().unwrap().code(), Some(42));
}
