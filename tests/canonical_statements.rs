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

#[test]
fn check_statements_accepts_shared_modules_and_never_emits_a_guest() {
    use std::{fs, process::Command};
    let root = std::env::temp_dir().join(format!("atto-check-statements-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let file = root.join("stream.atto");
    let check = |body: &str| {
        fs::write(
            &file,
            format!(
                "import module stream_watermarks from std.stream_watermarks;
            pub fnc main(): int {{
                let queued = 9;
                {body}
                guard stream_watermarks.stream_should_pause(queued, 12) {{ return -1; }}
                return queued;
            }}"
            ),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_attoc"))
            .current_dir(&root)
            .arg("--check-statements")
            .arg(&file)
            .output()
            .unwrap()
    };
    let good = check("set queued <- queued + 5;");
    assert!(good.status.success(), "{}", String::from_utf8_lossy(&good.stderr));
    let bad = check("queued = queued + 5;");
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("set name <- value"));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_dir_all(root).unwrap();
}
