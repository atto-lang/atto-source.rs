use std::{fs,process::Command};

#[test]
fn portable_jsonl_check_matches_shared_sources_and_utf8_ranges() {
    let root=std::env::temp_dir().join(format!("atto-jsonl-v1-{}",std::process::id()));
    fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
    let _cleanup=Cleanup(root.clone());
    let run=|name:&str,source:Option<&str>|{
        let path=root.join(name);
        if let Some(source)=source{fs::write(&path,source).unwrap();}
        Command::new(env!("CARGO_BIN_EXE_attoc"))
            .args(["--diagnostic-format=jsonl","--check"]).arg(path).output().unwrap()
    };
    let positive=run("valid.atto",Some("pub fnc main(): int {\n  return 42;\n}\n"));
    assert!(positive.status.success());
    assert!(positive.stdout.is_empty()&&positive.stderr.is_empty());
    for (name,source) in [
        ("unresolved.atto","pub fnc main(): int {\n  return nonexistent_symbol;\n}\n"),
        ("unicode.atto","// é 😀\r\npub fnc main(): int {\r\n  return nonexistent_symbol;\r\n}\r\n"),
        ("repeated.atto","pub fnc main(): int { /* é 😀 nonexistent_symbol */ return nonexistent_symbol; }")
    ] {
        let out=run(name,Some(source));
        assert_eq!(out.status.code(),Some(1));
        assert!(out.stdout.is_empty());
        let start=source.rfind("nonexistent_symbol").unwrap();
        let end=start+"nonexistent_symbol".len();
        let expected=format!("{{\"schemaVersion\":1,\"code\":\"ATTO-E-NAME-UNRESOLVED\",\"severity\":\"error\",\"phase\":\"resolve\",\"message\":\"Cannot resolve name 'nonexistent_symbol'.\",\"subject\":\"nonexistent_symbol\",\"primary\":{{\"file\":\"{name}\",\"startByte\":{start},\"endByte\":{end}}},\"related\":[],\"fixes\":[]}}\n");
        assert_eq!(out.stderr,expected.as_bytes());
    }
    let missing=run("missing_file.atto",None);
    assert_eq!(missing.status.code(),Some(2));
    assert!(missing.stdout.is_empty());
    let stderr=String::from_utf8(missing.stderr).unwrap();
    assert!(stderr.contains("\"code\":\"ATTO-E-IO\""));
    assert!(!stderr.contains("missing_file"));
    let linked=run("linked.atto",Some("pub fnc main(): int { return nonexistent_symbol + 1; }"));
    assert_eq!(linked.status.code(),Some(2));
    assert!(linked.stdout.is_empty());
    assert!(String::from_utf8(linked.stderr).unwrap().contains("\"code\":\"ATTO-E-CAPABILITY-UNSUPPORTED\""));
    let syntax=run("syntax.atto",Some("pub fnc main(): int { return ; }"));
    assert_eq!(syntax.status.code(),Some(2));
    assert!(String::from_utf8(syntax.stderr).unwrap().contains("\"code\":\"ATTO-E-CAPABILITY-UNSUPPORTED\""));

    for source in [
        "\u{feff}pub fnc main(): int { return 42; }",
        "// \0 comment\npub fnc main(): int { return 42; }",
        "// \0 comment\npub fnc main(): int { return nonexistent_symbol; }",
    ] {
        let out = run("invalid_transport.atto", Some(source));
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(stderr.lines().count(), 1);
        assert!(stderr.contains("\"code\":\"ATTO-E-IO\""));
        assert_eq!(fs::read_to_string(root.join("invalid_transport.atto")).unwrap(), source);
    }
}
