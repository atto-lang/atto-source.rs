//! Narrow current-source forward port of the canonical trap admission guard.
use atto_compiler::{compile, lexer::lex, parser::Parser};

#[test]
fn contiguous_canonical_trap_fails_before_legacy_option_lowering() {
    for expr in [
        "trap! 42", "trap! (42)", "trap!\t42", "trap!\n42",
        "trap!\r\n42", "trap!\x0b42", "trap!\x0c42", "trap!? 42", "trap!?",
    ] {
        let source = format!("pub fnc main(): int {{ val x = {expr}; return 42; }}");
        let d = compile(&source).expect_err(&source);
        assert_eq!(d.code, "E_TRAP_BANG_RESULT_UNVERIFIED", "{source}: {d}");
        assert_eq!((d.pos.line, d.pos.col), (1, 31), "{source}: {d}");
    }
}

#[test]
fn separated_not_remains_legacy_parser_syntax_not_canonical_bang() {
    for gap in [" ", "\n", "/* comment */"] {
        let source = format!("pub fnc main(): int {{ val x = trap{gap}!false; return 42; }}");
        assert!(Parser::new(lex(&source).unwrap()).parse_program().is_ok(), "{source}");
        let d = compile(&source).expect_err("legacy trap does not support bool");
        assert_ne!(d.code, "E_TRAP_BANG_RESULT_UNVERIFIED", "{d}");
    }
}

#[test]
fn unrelated_bangs_comments_and_bare_compatibility_still_compile() {
    for source in [
        "pub fnc main(): int { val Option<int> r = trap 42; return 42; }",
        "pub fnc main(): int { val flag = !false; return flag ? 42 : 0; }",
        "pub fnc main(): int { /* trap! trap!? */ return copy! 42; }",
    ] {
        let guest = compile(source).expect(source);
        assert!(guest.starts_with(b"\0asm\x01\0\0\0"), "{source}");
    }
}

#[test]
fn canonical_trap_requires_raw_whitespace_without_consuming_comparisons() {
    for expr in ["trap!42", "trap!(42)", "trap!!42", "trap!/*comment*/42",
                 "trap!//comment\n42", "trap!eqx", "trap!"] {
        let d = lex(expr).expect_err(expr);
        assert_eq!(d.code, "E_BANG_KEYWORD_WHITESPACE", "{expr}: {d}");
        assert_eq!((d.pos.line, d.pos.col), (1, 1), "{expr}: {d}");
        let source = format!("pub fnc main(): int {{ val x = {expr}; return 42; }}");
        let d = compile(&source).expect_err(&source);
        assert_eq!(d.code, "E_BANG_KEYWORD_WHITESPACE", "{source}: {d}");
    }
    // Lexical controls only: no claim that the parser admits trap as a value.
    for expr in ["trap!=42", "trap!eq 42", "trapped!42", "trap !42",
                 "trap/*comment*/!42", "\"trap!42\"", "// trap!42\n42"] {
        assert!(lex(expr).is_ok(), "{expr}");
    }
}
