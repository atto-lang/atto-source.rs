//! `trap!` and plain `trap` both give a Result.
use atto_compiler::{compile, lexer::lex};

#[test]
fn both_spellings_give_a_result_and_never_an_option() {
    for expr in [
        "trap! 42", "trap! (42)", "trap!\t42", "trap!\n42",
        "trap!\r\n42", "trap!\x0b42", "trap!\x0c42",
        "trap 42", "trap (42)", "trap(42)", "trap\n42",
    ] {
        let source = format!("pub fnc main(): int {{ val Result<int, Error> x = {expr}; return 42; }}");
        let guest = compile(&source).expect(&source);
        assert!(guest.starts_with(b"\0asm\x01\0\0\0"), "{source}");
        let source = format!("pub fnc main(): int {{ val Option<int> x = {expr}; return 42; }}");
        let d = compile(&source).expect_err(&source);
        assert_eq!(d.code, "E_TYPE", "{source}: {d}");
    }
    for expr in ["trap!? 42", "trap!?"] {
        let source = format!("pub fnc main(): int {{ val x = {expr}; return 42; }}");
        let d = compile(&source).expect_err(&source);
        assert_eq!(d.code, "E_UNSUPPORTED", "{source}: {d}");
        assert_eq!((d.pos.line, d.pos.col), (1, 31), "{source}: {d}");
    }
}

#[test]
fn a_separated_not_belongs_to_the_operand() {
    for gap in [" ", "\n", "/* comment */"] {
        let source = format!("pub fnc main(): int {{ val Result<bool, Error> x = trap{gap}!false; return 42; }}");
        compile(&source).expect(&source);
        // `!` needs a bool, so this is not `trap! 42`.
        let source = format!("pub fnc main(): int {{ val x = trap{gap}!42; return 42; }}");
        assert_eq!(compile(&source).expect_err(&source).code, "E_TYPE", "{source}");
    }
}

#[test]
fn unrelated_bangs_and_comments_still_compile() {
    for source in [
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
