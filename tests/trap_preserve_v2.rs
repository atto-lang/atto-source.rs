use atto_compiler::{compile, lexer::{lex, Tok}};

#[test]
fn exact_suffix_and_whitespace() {
    for spelling in ["trap!? f()", "trap!? (f())", "trap!?\tf()", "trap!?\nf()"] {
        let tokens = lex(spelling).unwrap();
        assert_eq!(tokens[0].tok, Tok::Ident("trap!?".into()));
    }
    for spelling in ["trap!?f()", "trap!?(f())", "trap!?/*x*/ f()", "trap!?"] {
        assert_eq!(lex(spelling).unwrap_err().code, "E_SYNTAX", "{spelling}");
    }
    assert_eq!(lex("trapped!? f()").unwrap()[0].tok, Tok::Ident("trapped".into()));
    assert_eq!(lex("\"trap!?\"").unwrap()[0].tok, Tok::Str("trap!?".into()));
    assert_eq!(lex("// trap!?f()\n42").unwrap()[0].tok, Tok::Int(Some(42)));
    assert_eq!(lex("trap!=x").unwrap()[1].tok, Tok::NotEq);
}

const OPTIONAL: &str = "fnc maybe(): Option<int> { return None; }";
fn program(expr: &str, ty: &str) -> String {
    format!("{OPTIONAL}\npub fnc main(): int {{ val {ty} result = {expr}; return 42; }}")
}
#[test]
fn preserve_and_normalize_have_distinct_static_types() {
    let src = program("trap!? maybe()", "Result<Option<int>,Error>");
    let bytes = compile(&src).expect("preserve must use existing typed Result lowering");
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    for expr in ["trap! maybe()", "trap maybe()"] {
        assert!(compile(&program(expr, "Result<int,Error>")).is_ok(), "{expr}");
        assert!(compile(&program(expr, "Result<Option<int>,Error>")).is_err(), "{expr}");
    }
    assert!(compile(&program("trap!? maybe()", "Result<int,Error>")).is_err());
    assert!(compile(&program("trap! ? maybe()", "Result<int,Error>")).is_err());
}
#[test]
fn preserve_scalar_is_same_type() {
    for expr in ["trap! 42", "trap!? 42", "trap 42"] {
        let src = format!("pub fnc main(): int {{ val Result<int,Error> r = {expr}; return 42; }}");
        assert!(compile(&src).is_ok(), "{expr}");
    }
}
