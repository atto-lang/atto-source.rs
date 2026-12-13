use atto_compiler::{compile, diag::portable_name_v1};

#[test]
fn real_unresolved_value_has_exact_original_byte_span() {
    for source in [
        "pub fnc main(): int { return missing; }",
        "pub fnc main(): int {\r\n  // 😀 missing\r\n  return missing;\r\n}",
        "pub fnc main(): int { /* 😀 */ return missing; }",
    ] {
        assert_eq!(compile(source).unwrap_err().code, "E_UNBOUND");
        let record = portable_name_v1(source, "src/main.atto").unwrap().unwrap();
        let start = source.rfind("missing").unwrap();
        assert!(record.contains("\"code\":\"ATTO-E-NAME-UNRESOLVED\""));
        assert!(record.contains("\"subject\":\"missing\""));
        assert!(record.contains(&format!("\"startByte\":{start},\"endByte\":{}", start + 7)));
        assert!(record.contains("\"related\":[],\"fixes\":[]"));
    }
}

#[test]
fn acceptance_and_unmapped_rejection_are_distinct() {
    assert!(portable_name_v1("pub fnc main(): int { return 42; }", "main.atto").unwrap().is_none());
    assert!(portable_name_v1("pub fnc main(): int { return true; }", "main.atto").is_err());
    assert!(portable_name_v1("pub fnc main(): int { return missing; }", "../main.atto").is_err());
}

#[test]
fn cli_emits_only_complete_stderr_record_for_mapped_rejection() {
    let file = std::env::temp_dir().join(format!("atto-portable-name-{}.atto", std::process::id()));
    for (source, expected) in [
        ("pub fnc main(): int { return missing; }", 1),
        ("pub fnc main(): int { return 42; }", 0),
        ("pub fnc main(): int { return true; }", 2),
    ] {
        std::fs::write(&file, source).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_attoc"))
            .arg("--portable-name-diagnostics-v1").arg(&file).arg("main.atto").output().unwrap();
        assert_eq!(output.status.code(), Some(expected));
        assert!(output.stdout.is_empty());
        if expected == 1 {
            let record = String::from_utf8(output.stderr).unwrap();
            assert_eq!(record.lines().count(), 1);
            assert!(record.ends_with('\n'));
            assert!(record.contains("\"phase\":\"resolve\""));
        } else { assert!(output.stderr.is_empty()); }
    }
    std::fs::remove_file(file).unwrap();
}
