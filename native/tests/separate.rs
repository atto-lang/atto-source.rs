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
