//! Leading result annotations, bounded ordinary-lambda slice.
//! Explicit ordinary parameter annotations remain fail-closed until AST types
//! are retained across every checker and lowering consumer.
use atto_compiler::{ast::{ExprKind, Stmt}, lexer, parser::Parser};

fn source(expr: &str, call: &str) -> String {
    format!("pub fnc main(): int {{ val f = {expr}; return {call}; }}")
}

#[test]
fn leading_spellings_preserve_return_annotation() {
    for (expr, call, arity) in [
        ("<int> || -> 42", "f()", 0),
        ("int • || -> 42", "f()", 0),
        ("<int> |x| -> x * 2", "f(21)", 1),
        ("int • |x| -> x * 2", "f(21)", 1),
        ("int • |x| -> { return x * 2; }", "f(21)", 1),
    ] {
        let src = source(expr, call);
        let parsed = Parser::new(lexer::lex(&src).unwrap()).parse_program().unwrap();
        let Stmt::Bind { init, .. } = &parsed.funcs[0].body[0] else { panic!("expected bind") };
        let ExprKind::Lambda { params, return_type, .. } = &init.kind else { panic!("expected lambda") };
        assert_eq!(params.len(), arity, "{expr}");
        assert_eq!(return_type.as_deref(), Some("int"), "{expr}");
        let bytes = atto_compiler::compile(&src).unwrap_or_else(|d| panic!("{expr}: {d}"));
        assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
        assert_eq!(atto_compiler::compile(&src).unwrap(), bytes);
    }
}

#[test]
fn leading_result_mismatch_is_rejected_by_checker() {
    for expr in ["<int> || -> true", "int • || -> true"] {
        let src = source(expr, "f()");
        let parsed = Parser::new(lexer::lex(&src).unwrap()).parse_program().unwrap();
        let Stmt::Bind { init, .. } = &parsed.funcs[0].body[0] else { panic!("expected bind") };
        assert!(matches!(init.kind, ExprKind::Lambda { .. }));
        assert_eq!(atto_compiler::compile(&src).unwrap_err().code, "E_TYPE", "{expr}");
    }
}

#[test]
fn leading_heads_require_pipes_and_single_result_annotation() {
    for expr in [
        "<int> x -> x", "int • x -> x", "int <- |x| -> x",
        "<int> |x| : int -> x", "int • |x| => int -> x",
        "<int> |x| -> <int> x", "int • || { return 42; }",
        "<int> -> 42",
    ] {
        let src = source(expr, "f(21)");
        let error = Parser::new(lexer::lex(&src).unwrap()).parse_program();
        assert!(error.is_err(), "{expr}");
    }
}

#[test]
fn explicit_ordinary_formals_are_not_erased() {
    for expr in ["<int> |int x| -> x", "int • |x: int| -> x"] {
        let src = source(expr, "f(21)");
        let diagnostic = Parser::new(lexer::lex(&src).unwrap()).parse_program().unwrap_err();
        assert_eq!(diagnostic.code, "E_UNSUPPORTED", "{expr}: {diagnostic}");
    }
}
