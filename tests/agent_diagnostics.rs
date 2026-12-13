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
    assert_eq!(ordinary.detail.as_deref(), Some(&DiagnosticDetail::TypeMismatch {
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
    assert_eq!(ordinary.detail.as_deref(), Some(&DiagnosticDetail::MovedValueAccess));
    let (_, v1) = report_v1(source, "main.atto", &"a".repeat(40)).unwrap();
    let (_, v2) = report_v2(source, "main.atto", &"a".repeat(40)).unwrap();
    assert!(v1.contains("\"rule\":null"));
    assert!(v2.contains("\"rule\":\"strict_ownership\""));
    assert!(v2.contains("\"expected\":null,\"actual\":null,\"fixes\":[]"));
    let unrelated = atto_compiler::Diagnostic::new(atto_compiler::Pos::default(), "E_MOVED", "test");
    assert_eq!(unrelated.detail, None);
}


#[test]
fn exact_recheck_runs_original_and_candidate_and_retains_failure() {
    use atto_compiler::diag::{recheck_v1, report_v2};
    let old = "pub fnc main(): int { return true; }";
    let good = "pub fnc main(): int { return 42; }";
    let bad = "pub fnc main(): int { return missing; }";
    let sha = "a".repeat(40);
    let plan = "b".repeat(64);
    for (candidate, accepted) in [(good, true), (bad, false)] {
        let (ok, receipt) = recheck_v1(old, candidate, "main.atto", &sha, &plan).unwrap();
        assert_eq!(ok, accepted);
        let (_, before) = report_v2(old, "main.atto", &sha).unwrap();
        let (_, after) = report_v2(candidate, "main.atto", &sha).unwrap();
        assert!(receipt.contains(&format!("\"before\":{before},\"after\":{after}")));
        assert!(receipt.contains(&format!("\"plan_sha256\":\"{plan}\"")));
        assert!(receipt.contains("\"mode\":\"closed-browser-posix-v1\""));
        assert!(receipt.contains("\"profile_compliance\":\"NOT_VERIFIED\""));
    }
    assert!(recheck_v1(good,bad,"main.atto",&sha,&plan).is_err());
    assert!(recheck_v1(old,old,"main.atto",&sha,&plan).is_err());
    assert!(recheck_v1(old,good,"main.atto",&sha,&"0".repeat(64)).is_err());
    assert!(recheck_v1(old,&" ".repeat(atto_compiler::SOURCE_CAP+1),"main.atto",&sha,&plan).is_err());
}

#[test]
fn recheck_cli_distinguishes_candidate_rejection_and_transport_failure() {
    let root = std::env::temp_dir().join(format!("atto-recheck-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let old = root.join("old.atto");
    let new = root.join("new.atto");
    let original = "pub fnc main(): int { return true; }";
    std::fs::write(&old, original).unwrap();
    let invoke = || std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
        .arg("--diagnostics-recheck-v1").arg(&old).arg(&new)
        .arg("main.atto").arg("a".repeat(40)).arg("b".repeat(64)).output().unwrap();
    for (candidate, code) in [
        ("pub fnc main(): int { return 42; }", 0),
        ("pub fnc main(): int { return missing; }", 1),
        (original, 2),
    ] {
        std::fs::write(&new, candidate).unwrap();
        let result = invoke();
        assert_eq!(result.status.code(), Some(code));
        if code != 2 {
            let json = String::from_utf8(result.stdout).unwrap();
            assert!(json.contains(&format!("\"source_sha256\":\"{}\"",hex_digest(candidate.as_bytes()))));
        } else {
            assert!(result.stdout.is_empty());
        }
        assert_eq!(std::fs::read_to_string(&old).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), candidate);
    }
    std::fs::remove_dir_all(root).unwrap();
}


#[test]
fn direct_and_cli_transport_source_admission_agree() {
    use atto_compiler::diag::{report_v2, recheck_v1};
    let git = "a".repeat(40);
    let plan = "b".repeat(64);
    let original = "pub fnc main(): int { return true; }";
    let valid = "pub fnc main(): int { return 42; }";
    let malformed = [
        format!("\u{feff}{valid}"),
        format!("{valid}\0"),
        format!("// comment with NUL \0\n{valid}"),
        " ".repeat(atto_compiler::SOURCE_CAP + 1),
    ];
    let root = std::env::temp_dir().join(format!("atto-diagnostic-admission-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let bad = root.join("bad.atto");
    let old = root.join("old.atto");
    std::fs::write(&old, original).unwrap();
    for text in &malformed {
        assert!(report_v1(text, "main.atto", &git).is_err());
        assert!(report_v2(text, "main.atto", &git).is_err());
        assert!(recheck_v1(text, valid, "main.atto", &git, &plan).is_err());
        assert!(recheck_v1(original, text, "main.atto", &git, &plan).is_err());
        std::fs::write(&bad, text).unwrap();
        for mode in ["--diagnostics-v1", "--diagnostics-v2"] {
            let r = std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
                .arg(mode).arg(&bad).arg("main.atto").arg(&git).output().unwrap();
            assert_eq!(r.status.code(), Some(2)); assert!(r.stdout.is_empty());
        }
        let r = std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
            .arg("--diagnostics-recheck-v1").arg(&old).arg(&bad)
            .arg("main.atto").arg(&git).arg(&plan).output().unwrap();
        assert_eq!(r.status.code(), Some(2)); assert!(r.stdout.is_empty());
        assert_eq!(std::fs::read_to_string(&old).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), *text);
    }
    assert!(report_v2(valid, "main.atto", &git).unwrap().0);
    assert!(!report_v2(original, "main.atto", &git).unwrap().0);
    assert!(recheck_v1(original, valid, "main.atto", &git, &plan).unwrap().0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn diagnostic_representation_stays_below_large_error_threshold() {
    assert!(std::mem::size_of::<atto_compiler::Diagnostic>() < 128,
        "Diagnostic grew to {} bytes", std::mem::size_of::<atto_compiler::Diagnostic>());
    assert!(std::mem::size_of::<atto_compiler::browser_project_v1::ProjectDiagnostic>() < 128);
    let diagnostic = compile("pub fnc main(): int { return true; }").unwrap_err();
    assert_eq!(diagnostic.clone(), diagnostic);
}
