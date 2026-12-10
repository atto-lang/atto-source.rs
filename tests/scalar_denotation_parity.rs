//! Executable scalar denotation parity; declaration grammar is a separate gate.
use atto_compiler::{compile, lexer, parser::Parser};

#[test]
fn direct_and_transitive_scalar_denotations_preserve_wasm() {
    for (kind, good, bad) in [("int", "42", "true"), ("bool", "true", "42")] {
        let control = format!("pub fnc main(): int {{ const {kind} item = {good}; return 1; }}");
        let expected = compile(&control).expect("primitive control");
        assert!(expected.starts_with(b"\0asm"));
        for declarations in [
            format!("denote type LocalScalar = {kind};"),
            format!("denote type BaseScalar = {kind}; denote type LocalScalar = BaseScalar;"),
            format!("denote type LocalScalar = BaseScalar; denote type BaseScalar = {kind};"),
        ] {
            let valid = format!("{declarations} pub fnc main(): int {{ const LocalScalar item = {good}; return 1; }}");
            let invalid = format!("{declarations} pub fnc main(): int {{ const LocalScalar item = {bad}; return 1; }}");
            let actual = compile(&valid).unwrap_or_else(|d| panic!("{valid}: {}", d.render()));
            assert_eq!(actual, expected, "{valid}");
            assert!(Parser::new(lexer::lex(&invalid).unwrap()).parse_program().is_ok(), "{invalid}");
            assert!(compile(&invalid).is_err(), "{invalid}");
        }
    }
}

#[test]
fn unreachable_unknown_and_cycle_roots_do_not_emit_wasm() {
    for (declarations, expected) in [
        ("denote type LocalScalar = Missing;", "E_DENOTE_UNKNOWN"),
        ("denote type LocalScalar = BaseScalar; denote type BaseScalar = LocalScalar;", "E_DENOTE_CYCLE"),
    ] {
        let source = format!("{declarations} pub fnc main(): int {{ return 42; }}");
        let diagnostic = Parser::new(lexer::lex(&source).unwrap()).parse_program().expect_err("invalid alias graph");
        assert_eq!(diagnostic.code, expected);
        assert!(compile(&source).is_err());
    }
}
