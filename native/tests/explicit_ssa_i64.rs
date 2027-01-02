use oreslang_source_rs::{
    compile_checked_i64, compile_explicit_ssa_i64, compile_static_admitted_i64,
};

#[test]
fn explicit_versions_preserve_old_values_and_call_arguments() {
    for (src, expanded) in [
        ("mut int x = 40; const old = x; set x += 2; return old + x;",
         "const x: int = 40; const old = x; const __atto_scalar_rebind_0 = x + 2; return old + __atto_scalar_rebind_0;"),
        ("mut int x = 40; set x <- x + 1; set x += 1; return x;",
         "const x: int = 40; const __atto_scalar_rebind_0 = x + 1; const __atto_scalar_rebind_1 = __atto_scalar_rebind_0 + 1; return __atto_scalar_rebind_1;"),
        ("mut int x = 40; set x <- x + 1; set x += 1; return x;",
         "const x: int = 40; const __atto_scalar_rebind_0 = x + 1; const __atto_scalar_rebind_1 = __atto_scalar_rebind_0 + 1; return __atto_scalar_rebind_1;"),
        ("mut int x = 40; const __atto_scalar_rebind_0 = 2; set x += __atto_scalar_rebind_0; return x;",
         "const x: int = 40; const __atto_scalar_rebind_0 = 2; const __atto_scalar_rebind_1 = x + __atto_scalar_rebind_0; return __atto_scalar_rebind_1;"),
    ] {
        let wrap = |body: &str| format!("pub fnc main(): int {{ {body} }}");
        assert_eq!(compile_explicit_ssa_i64(&wrap(src)).unwrap(),
            compile_static_admitted_i64(&wrap(expanded)).unwrap());
    }
}

#[test]
fn explicit_set_denies_invalid_authority_and_preserves_old_profile() {
    for src in [
        "const x = 40; set x += 2; return x;",
        "val x = 40; set x <- 42; return x;",
        "set x <- 42; return x;",
        "mut int x = x; return x;",
        "mut int x = 40; x += 2; return x;",
        "mut int x = 40; mut int x = 42; return x;",
        "mut int x = 40; set x += 2; return __atto_scalar_rebind_0;",
        "mut int x = 40; set x += unknown; return x;",
        "let x = 40; return x;",
    ] {
        let source = format!("pub fnc main(): int {{ {src} }}");
        assert!(compile_explicit_ssa_i64(&source).is_err(), "{src}");
    }
    assert!(
        compile_explicit_ssa_i64("pub fnc main(int a): int { set a <- 42; return a; }").is_err()
    );
    // The ordinary profile accepts both `x += 2` and `set x += 2`, but never
    // for an immutable binding.
    compile_checked_i64("pub fnc main(): int { mut int x = 40; set x += 2; return x; }").unwrap();
    assert!(
        compile_checked_i64("pub fnc main(): int { const x = 40; set x += 2; return x; }").is_err()
    );
}

#[test]
fn eager_checked_updates_cannot_disappear() {
    for src in [
        "mut int x = 9223372036854775807; set x += 1; set x <- 42; return x;",
        "mut int x = -9223372036854775808; set x -= 1; return 42;",
        "mut int x = 3037000500; set x <- x*x; return 42;",
        "mut int x = 40; set x <- (9223372036854775807 + 1)*0; return x;",
    ] {
        let source = format!("pub fnc main(): int {{ {src} }}");
        let err = compile_explicit_ssa_i64(&source).unwrap_err();
        assert!(err.starts_with("checked_overflow:"), "{src}: {err}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn explicit_set_native_guest_executes() {
    use std::{
        fs,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("atto-explicit-ssa-{}-{nonce}", std::process::id()));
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
    let src = "pub fnc main(): int { mut int x = 20; const old = x; set x += 2; return old + x; }";
    let bytes = compile_explicit_ssa_i64(src).unwrap();
    assert!(bytes.starts_with(b"\x7fELF"));
    fs::write(&object, bytes).unwrap();
    let result = Command::new("cc")
        .arg(&object)
        .arg("-o")
        .arg(&guest)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(Command::new(&guest).status().unwrap().code(), Some(42));
}

#[test]
fn shared_checked_lowering_preserves_profile_admission_and_diagnostics() {
    // Common syntax must reach exactly the same checked emitter via both
    // parser entry points, while static admission remains opt-in.
    for body in [
        "return 42;",
        "const x: int = 40; return x + 2;",
        "return inc(41);",
        "return 9223372036854775807 - 1;",
    ] {
        let src =
            format!("pub fnc main(): int {{ {body} }} fnc inc(int x): int {{ return x + 1; }}");
        let expected = compile_checked_i64(&src).unwrap();
        assert_eq!(
            compile_static_admitted_i64(&src).unwrap(),
            expected,
            "{body}"
        );
        assert_eq!(compile_explicit_ssa_i64(&src).unwrap(), expected, "{body}");
    }
    for body in [
        "return 9223372036854775807 + 1;",
        "const unused: int = 9223372036854775807 + 1; return 42;",
        "return inc(9223372036854775807 + 1);",
    ] {
        let src =
            format!("pub fnc main(): int {{ {body} }} fnc inc(int x): int {{ return x + 1; }}");
        assert!(compile_checked_i64(&src).is_ok(), "{body}");
        let a = compile_static_admitted_i64(&src).unwrap_err();
        let b = compile_explicit_ssa_i64(&src).unwrap_err();
        assert!(a.starts_with("checked_overflow:"), "{body}: {a}");
        assert_eq!(a, b, "{body}");
    }
}
