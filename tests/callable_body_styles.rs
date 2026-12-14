//! End-style callable syntax is parsed by the actual compiler, not a regex stub.
use atto_compiler::compile;

#[test]
fn all_callable_brace_and_end_forms_compile_to_deterministic_wasm() {
    for src in [
        "fnc f(): int { return 5; } pub fnc main(): int { return f(); }",
        "fnc f(): int -> { return 5; } pub fnc main(): int { return f(); }",
        "fnc f() -> int { return 5; } pub fnc main(): int { return f(); }",
        "fnc f() -> int let int x = 3, x + 2 end pub fnc main(): int { return f(); }",
        "fnc f() -> int :: let int x = 3, x + 2 end pub fnc main(): int { return f(); }",
    ] {
        let bytes = compile(src).unwrap_or_else(|d| panic!("{src}: {d}"));
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
        assert_eq!(bytes, compile(src).unwrap(), "compiler output is deterministic");
    }
}

#[test]
fn end_style_does_not_make_commas_valid_in_brace_blocks() {
    let src = "pub fnc main() -> int { let int x = 3, x + 2 }";
    assert_eq!(compile(src).unwrap_err().code, "E_SEMICOLON");
}

#[test]
fn end_style_rejects_missing_end_and_ambiguous_delimiters() {
    assert_eq!(compile("pub fnc main() -> int :: let int x = 3, x + 2")
        .unwrap_err().code, "E_EOF");
    assert_eq!(compile("pub fnc main() -> int :: { return 5; } end")
        .unwrap_err().code, "E_SYNTAX");
    assert_eq!(compile("pub fnc main() -> int :: let int x = 3, x + 2, end")
        .unwrap_err().code, "E_SYNTAX");
}

#[test]
fn both_named_argument_spellings_fail_closed_until_checked_lowering() {
    use atto_compiler::{lexer, parser::Parser};
    for args in [
        "a: 4, b: 2", "a = 4, b = 2", "a: 4, b = 2",
        "4, b = 2", "a /* label gap */ = 4, b: 2",
        "a = set x <- 4, b: 2",
    ] {
        let source = format!("fnc f(int a, int b): int {{ return a*10+b; }} pub fnc main(): int {{ return f({args}); }}");
        let error = Parser::new(lexer::lex(&source).unwrap()).parse_program().err()
            .expect("named calls must not lower as positional calls");
        assert_eq!(error.code, "E_UNSUPPORTED", "{args}: {error}");
        assert!(error.to_string().contains("named arguments"), "{args}: {error}");
        assert!(compile(&source).is_err(), "compiler accepted {args}");
    }
}

#[test]
fn equality_and_pair_tokens_are_not_named_argument_separators() {
    use atto_compiler::{lexer, parser::Parser};
    let src = "fnc f(bool a): int { if a then return 42; else return 0; fi } pub fnc main(): int { return f(4 == 4); }";
    // Use the real parser, independently of the callable ABI.
    assert!(Parser::new(lexer::lex(src).unwrap()).parse_program().is_ok());
    let pair = "fnc f(int a): int { return a; } pub fnc main(): int { return f(a:=4); }";
    let error = Parser::new(lexer::lex(pair).unwrap()).parse_program().err().expect("unsupported Pair");
    assert_eq!(error.code, "E_UNSUPPORTED");
    assert!(error.to_string().contains("Pair expressions"));
    assert!(compile(pair).is_err());
}
