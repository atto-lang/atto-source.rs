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
fn explicit_ordinary_formals_are_retained_and_checked() {
    for expr in ["<int> |int x| -> x * 2", "int • |x: int| -> x * 2"] {
        let src = source(expr, "f(21)");
        let parsed = Parser::new(lexer::lex(&src).unwrap()).parse_program().unwrap();
        let Stmt::Bind { init, .. } = &parsed.funcs[0].body[0] else { panic!("expected bind") };
        let ExprKind::Lambda { params, parameter_types, .. } = &init.kind else { panic!("expected lambda") };
        assert_eq!(params, &["x"]);
        assert_eq!(parameter_types, &[Some("int".to_owned())]);
        let checked = atto_compiler::check::lambda_types::check_noncapturing(init, None, None).unwrap();
        assert_eq!(checked.params, [("x".into(), atto_compiler::ast::Type::Int)]);
        assert!(atto_compiler::compile(&src).is_ok());
        assert!(atto_compiler::compile(&src.replace("val f", "const f")).is_ok());
        assert!(atto_compiler::compile(&source(expr, "f(true)")).is_err());
        let bad = atto_compiler::check::lambda_types::check_noncapturing(
            init, Some(&[atto_compiler::ast::Type::Bool]), None).unwrap_err();
        assert_eq!(bad.code, "E_TYPE");
    }
}

#[test]
fn metadata_shape_and_unsupported_width_fail_closed() {
    let parsed = Parser::new(lexer::lex(&source("<int> |int x| -> x", "f(21)")).unwrap())
        .parse_program().unwrap();
    let Stmt::Bind { init, .. } = &parsed.funcs[0].body[0] else { panic!("expected bind") };
    let mut malformed = init.clone();
    let ExprKind::Lambda { parameter_types, .. } = &mut malformed.kind else { panic!("expected lambda") };
    parameter_types.clear();
    let error = atto_compiler::check::lambda_types::check_noncapturing(
        &malformed, Some(&[atto_compiler::ast::Type::Int]), None).unwrap_err();
    assert_eq!(error.code, "E_ARITY");
    for expr in ["<int> |i8 x| -> x", "int • |x: void| -> 42"] {
        assert!(atto_compiler::compile(&source(expr, "f(21)")).is_err(), "{expr}");
    }
}

#[test]
fn mixed_declared_and_inferred_formals_use_the_same_checked_signature() {
    let src = source("<int> |int x, y| -> x + y", "f(20, 22)");
    assert!(atto_compiler::compile(&src).is_ok());
    assert!(atto_compiler::compile(&source("<int> |int x, y| -> x + y", "f(true, 22)")).is_err());
}

#[test]
fn const_int_literal_captures_lift_to_checked_direct_parameters() {
    for prefix in ["<int>", "int •"] {
        for (locals, params, body, args, arity) in [
            ("const offset = 2;", "|int x|", "x + offset", "40", 2),
            ("const offset = 42;", "||", "offset", "", 1),
            ("const a = 20; const b = 2;", "|int x|", "a + b + x", "20", 3),
            ("const x = 99;", "|int x|", "x + 2", "40", 1),
        ] {
            let src = format!("pub fnc main(): int {{ {locals} const f = {prefix} {params} -> {body}; return f({args}); }}");
            let ast = Parser::new(lexer::lex(&src).unwrap()).parse_program().unwrap();
            let ir = atto_compiler::check::check(&ast).unwrap_or_else(|d| panic!("{src}: {d}"));
            assert_eq!(ir.funcs[1].params, vec![atto_compiler::ast::Type::Int; arity], "{src}");
            assert!(!ir.heap && ir.imports.is_empty(), "{src}");
            assert!(atto_compiler::compile(&src).is_ok(), "{src}");
        }
    }
}

#[test]
fn const_capture_profile_rejects_nonliteral_mutable_and_escaping_bindings() {
    for prefix in ["<int>", "int •"] {
        for locals in ["val offset = 2;", "let offset = 2;", "const offset = 1 + 1;", ""] {
            let src = format!("pub fnc main(): int {{ {locals} const f = {prefix} |int x| -> x + offset; return f(40); }}");
            assert!(atto_compiler::compile(&src).is_err(), "{src}");
        }
        let src = format!("pub fnc main(): int {{ const offset = 2; const f = {prefix} |int x| -> x + offset; val g = f; return 42; }}");
        assert!(atto_compiler::compile(&src).is_err(), "{src}");
    }
}
