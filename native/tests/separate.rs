use oreslang_source_rs::separate::{consumer, library};

#[test]
fn interface_rejects_drift_and_hidden_calls() {
    let pkg = "@org.project.math";
    let (h, _) = library(
        "zed",
        pkg,
        "pub fnc bump(int x): int { return hidden(x); } fnc hidden(int x): int { return x+1; }",
    )
    .unwrap();
    assert!(!h.contains("hidden"));
    let src = "pub fnc main(): int { return bump(41); }";
    assert!(consumer("zed", pkg, &h, src).is_ok());
    for bad in [
        h.replace("sync", "suspends"),
        h.replace("bump", "main"),
        h.replace("bump\",1", "bump\",999"),
        format!("{h} "),
        h.replace('{', "{\"extra\":true,"),
        " ".repeat(32769),
    ] {
        assert!(consumer("zed", pkg, &bad, src).is_err());
    }
    assert!(consumer("other", pkg, &h, src).is_err());
    assert!(consumer("zed", "@org.other.math", &h, src).is_err());
    for bad in [
        src.replace("bump", "hidden"),
        src.replace("41", "41,0"),
        format!("{src} fnc bump(int x): int {{ return x; }}"),
    ] {
        assert!(consumer("zed", pkg, &h, &bad).is_err());
    }
    for name in ["../lib", "a..b", "@a.b/c"] {
        assert!(library("zed", name, "pub fnc f(): int { return 1; }").is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn source_deleted_static_link() {
    assert!(std::process::Command::new("bash")
        .env("CC_ATTO", env!("CARGO_BIN_EXE_oresc"))
        .arg("tests/separate.sh")
        .status()
        .unwrap()
        .success());
}

#[test]
fn caller_records_cover_helpers_nested_calls_and_reject_incomplete_batches() {
    use oreslang_source_rs::separate::scalar_callers;
    let pkg = "@org.project.math";
    let (h,_)=library("zed",pkg,"pub fnc a(int x): int { return x; } pub fnc b(): int { return 1; } pub fnc unused(): int { return 2; }").unwrap();
    let run = |units: &[(&str, String)]| scalar_callers("zed", pkg, &h, units);
    let src = "fnc helper(): int { return a(a(b())); } pub fnc main(): int { return helper(); }";
    let report: serde_json::Value =
        serde_json::from_str(&run(&[("app", src.into())]).unwrap()).unwrap();
    assert_eq!(report["callers"], serde_json::json!({"app":["a","b"]}));
    assert!(run(&[("app", src.into()), ("app", src.into())]).is_err());
    for bad in ["a()", "unused_arg()", "1"] {
        assert!(run(&[
            ("app", src.into()),
            ("bad", format!("pub fnc main(): int {{ return {bad}; }}"))
        ])
        .is_err());
    }
}
