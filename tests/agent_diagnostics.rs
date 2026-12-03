use atto_compiler::{compile, diag::report_v1, sha256::hex_digest};

#[test]
fn real_compiler_results_and_original_source_hash() {
    let sha = "a".repeat(40);
    for source in [
        "pub fnc main(): int { return 42; }",
        "pub fnc main(): int { return missing; }",
        "pub fnc main(): int {\n  val string s = \"😀😀\"; return nope;\n}",
    ] {
        let ordinary = compile(source);
        let (accepted, json) = report_v1(source, "src/main.atto", &sha).unwrap();
        assert_eq!(accepted, ordinary.is_ok());
        assert!(json.contains(&format!("\"source_sha256\":\"{}\"", hex_digest(source.as_bytes()))));
        assert!(json.contains("\"profile_compliance\":\"NOT_VERIFIED\""));
        if let Err(d) = ordinary {
            assert!(json.contains(&format!("\"code\":\"{}\"", d.code)));
            assert!(json.contains("\"fixes\":[],\"rule\":null"));
        } else {
            assert!(json.contains("\"diagnostics\":[]"));
        }
    }
    let (_, json) = report_v1("pub fnc main(): int { return missing; }", "src/main.atto", &sha).unwrap();
    assert!(json.contains("\"code\":\"E_UNBOUND\""));
    assert!(json.contains("\"position\":{\"line\":1,\"col\":30}"));
    let (_, unicode) = report_v1("pub fnc main(): int {\n  val string s = \"😀😀\"; return nope;\n}", "src/main.atto", &sha).unwrap();
    assert!(unicode.contains("\"position\":{\"line\":2,\"col\":31}"));
    assert!(unicode.contains("\"precision\":\"compiler_reported_start\""));
}

#[test]
fn invalid_transport_inputs_rejected() {
    let sha = "a".repeat(40);
    for unit in ["", "../x.atto", "/x.atto", "x//y.atto", "x\\y", "a:b", "a\nb"] {
        assert!(report_v1("", unit, &sha).is_err());
    }
    for invalid in ["main", &"0".repeat(40), &"A".repeat(40)] {
        assert!(report_v1("", "x.atto", invalid).is_err());
    }
    assert!(report_v1(&" ".repeat(atto_compiler::SOURCE_CAP+1), "x.atto", &sha).is_err());
}

#[test]
fn cli_rejection_has_json_and_nonzero_exit() {
    let path = std::env::temp_dir().join(format!("atto-diagnostic-cli-{}.atto", std::process::id()));
    std::fs::write(&path, "pub fnc main(): int { return missing; }").unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
        .arg("--diagnostics-v1").arg(&path).arg("src/main.atto").arg("a".repeat(40))
        .output().unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8(result.stdout).unwrap().contains("\"code\":\"E_UNBOUND\""));
}


#[test]
fn cli_acceptance_and_transport_failure_are_distinct() {
    let path = std::env::temp_dir().join(format!("atto-diagnostic-cli-ok-{}.atto", std::process::id()));
    std::fs::write(&path, "pub fnc main(): int { return 42; }").unwrap();
    let run = |git: &str| std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
        .arg("--diagnostics-v1").arg(&path).arg("src/main.atto").arg(git)
        .output().unwrap();
    let good = run(&"a".repeat(40));
    assert_eq!(good.status.code(), Some(0));
    assert!(String::from_utf8(good.stdout).unwrap().contains("\"diagnostics\":[]"));
    let bad = run("main");
    assert_eq!(bad.status.code(), Some(2));
    assert!(bad.stdout.is_empty());
    std::fs::remove_file(path).unwrap();
}


#[test]
fn typed_return_mismatch_is_real_and_v1_stays_compatible() {
    use atto_compiler::diag::{report_v2, DiagnosticDetail};
    let source = "pub fnc main(): int { return true; }";
    let ordinary = compile(source).unwrap_err();
    assert_eq!(ordinary.code, "E_TYPE");
    assert_eq!(ordinary.detail, Some(DiagnosticDetail::TypeMismatch {
        expected: "int".into(), actual: "bool".into()
    }));
    let (_, v1) = report_v1(source, "main.atto", &"a".repeat(40)).unwrap();
    let (_, v2) = report_v2(source, "main.atto", &"a".repeat(40)).unwrap();
    assert!(v1.contains("\"expected\":null,\"actual\":null"));
    assert!(v2.contains("\"schema\":\"atto-compiler-diagnostics-v2\""));
    assert!(v2.contains("\"expected\":\"int\",\"actual\":\"bool\",\"fixes\":[],\"rule\":null"));
}

#[test]
fn unclassified_errors_do_not_acquire_rule_or_types() {
    let (_, json) = atto_compiler::diag::report_v2(
        "pub fnc main(): int { return missing; }", "main.atto", &"a".repeat(40)
    ).unwrap();
    assert!(json.contains("\"expected\":null,\"actual\":null,\"fixes\":[],\"rule\":null"));
}


#[test]
fn moved_value_rule_comes_from_checker_not_error_code() {
    use atto_compiler::diag::{report_v2, DiagnosticDetail};
    let source = include_str!("fixtures/fail/46-use-after-move-binding.atto");
    let ordinary = compile(source).unwrap_err();
    assert_eq!(ordinary.code, "E_MOVED");
    assert_eq!(ordinary.detail, Some(DiagnosticDetail::MovedValueAccess));
    let (_, v1) = report_v1(source, "main.atto", &"a".repeat(40)).unwrap();
    let (_, v2) = report_v2(source, "main.atto", &"a".repeat(40)).unwrap();
    assert!(v1.contains("\"rule\":null"));
    assert!(v2.contains("\"rule\":\"strict_ownership\""));
    assert!(v2.contains("\"expected\":null,\"actual\":null,\"fixes\":[]"));
    let unrelated = atto_compiler::Diagnostic::new(atto_compiler::Pos::default(), "E_MOVED", "test");
    assert_eq!(unrelated.detail, None);
}
