use atto_compiler::{lexer::lex, parser::Parser};

#[test]
fn reject_migration_forms_only_in_the_canonical_parser() {
    for (statement, help) in [
        ("queued = queued + 5;", "set name <- value"),
        ("set queued = queued + 5;", "set name <- value"),
        ("if queued < 0 then return -1; fi", "if condition do"),
    ] {
        let source = format!("pub fnc main(): int {{ let queued = 9;\n{statement}\nreturn queued; }}");
        let tokens = lex(&source).unwrap();
        Parser::new(tokens.clone()).parse_program().unwrap();
        let err = Parser::new(tokens).parse_canonical_statements().err().expect(statement);
        assert_eq!(err.code, "E_SYNTAX");
        assert_eq!(err.pos.line, 2);
        assert!(err.message.contains(help), "{err}");
    }
}

#[test]
fn declarations_rebinding_and_value_conditions_have_distinct_grammars() {
    let source = "pub fnc main(): int {
        let queued = 9;
        set queued <- queued + 5;
        if queued < 0 do return -1; fi
        return if queued == 14 then 1 else 0 fi;
    }";
    Parser::new(lex(source).unwrap()).parse_canonical_statements().unwrap();
}

fn cli(name: &str, source: &str) -> std::process::Output {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!("atto-check-{name}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("example.atto");
    fs::write(&file, source).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_attoc"))
        .current_dir(&root)
        .arg("--check-statements")
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
    result
}

#[test]
fn check_statements_accepts_shared_modules_and_never_emits_a_guest() {
    let check = |body: &str| {
        cli(
            "stream",
            &format!(
                "import module stream_watermarks from std.stream_watermarks;
        pub fnc main(): int {{
            let queued = 9;
            {body}
            guard stream_watermarks.stream_should_pause(queued, 12) {{ return -1; }}
            return queued;
        }}"
            ),
        )
    };
    let good = check("set queued <- queued + 5;");
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    let bad = check("queued = queued + 5;");
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("set name <- value"));
}

#[test]
fn specialized_lowering_requires_real_compilation_and_checks_original_tokens() {
    let source = "define record Parcel as int width; int height; end
    pub fnc main(): int {
        val box = Parcel{ width: 2, height: 3 };
        let n = box.width;
        set n <- n + box.height;
        if n < 0 do return 0; fi
        return n;
    }";
    assert!(Parser::new(lex(source).unwrap()).parse_program().is_err());
    let good = cli("record", source);
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    for (from, to, help) in [
        ("set n <-", "n =", "set name <- value"),
        ("set n <-", "set n =", "set name <- value"),
        ("0 do", "0 then", "if condition do"),
        ("return n;", "return missing;", "missing"),
    ] {
        let out = cli("record", &source.replace(from, to));
        assert_eq!(out.status.code(), Some(1), "{to}");
        let diagnostic = String::from_utf8_lossy(&out.stderr);
        assert!(diagnostic.contains(help), "{diagnostic}");
    }
}

#[test]
fn nested_value_arms_strings_comments_and_counting_loops() {
    let source = r#"pub fnc main(): int {
        // n = 42; if bad then return 0; fi
        val text = "set count = 10";
        let n = 0;
        for (let i = 0; i < 5; set i <- i + 1) do
            set n <- n + 1;
        done
        return if n == 5 then if n > 0 then 1 else 0 fi else 2 fi;
    }"#;
    let good = cli("nested", source);
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    let bad = cli("nested", &source.replace("set i <-", "i ="));
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("set name <- value"));
}
