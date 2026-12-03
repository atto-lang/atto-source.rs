//! Stack-safety boundary checks for syntax-only lambda declarations.
//! Deeply nested types/lambdas must return a diagnostic, never abort rustc.

use atto_compiler::{lexer, parser::Parser};

fn parse(expr: &str) -> Result<atto_compiler::ast::Program, atto_compiler::Diagnostic> {
    let source = format!("pub fnc main(): int {{ val f = {expr}; return 0; }}");
    Parser::new(lexer::lex(&source)?).parse_program()
}

#[test]
fn nested_type_annotations_are_bounded_before_stack_exhaustion() {
    for depth in [60, 150] {
        let mut ty = "int".to_string();
        for _ in 0..depth { ty = format!("Box<{ty}>"); }
        for expr in [
            format!("|x| : {ty} -> x"),
            format!("|x| -> {ty} {{ return x; }}"),
        ] {
            let diagnostic = parse(&expr).expect_err("deep lambda type must reject");
            assert_eq!(diagnostic.code, "E_NESTING", "depth={depth}: {diagnostic}");
        }
    }
}

#[test]
fn nested_lambda_bodies_are_bounded_before_stack_exhaustion() {
    for depth in [40, 150] {
        let expr = format!("{}1", "|x| -> ".repeat(depth));
        let diagnostic = parse(&expr).expect_err("deep lambdas must reject");
        assert_eq!(diagnostic.code, "E_NESTING", "depth={depth}: {diagnostic}");
    }
}

#[test]
fn ordinary_lambda_annotations_and_nested_expressions_still_parse() {
    for expr in [
        "|x| : Foo<Bar<Baz>> -> x",
        "|x| -> |y| : int -> x + y",
        "|x| -> |y| -> |z| -> x + y + z",
    ] {
        parse(expr).unwrap_or_else(|e| panic!("{expr}: {e}"));
    }
}

#[test]
fn nested_lambda_budget_preserves_shallow_and_rejects_deep_heads() {
    for head in ["|x| -> ", "-> "] {
        let valid=format!("{}1",head.repeat(8));
        parse(&valid).unwrap_or_else(|e|panic!("{head}: {e}"));
        assert_eq!(parse(&format!("{}1",head.repeat(9))).unwrap_err().code,"E_NESTING","{head}");
    }
    // A bare '<T>' after a typed lambda arrow denotes a competing result
    // annotation, not a nested expression. Delimit nested typed bodies.
    for head in ["<int> |int x| -> ", "int • |int x| -> "] {
        let nested=|n:usize|(0..n).fold("1".to_string(),|body,_|format!("{head}({body})"));
        parse(&nested(3)).unwrap_or_else(|e|panic!("{head}: {e}"));
        assert_eq!(parse(&nested(9)).unwrap_err().code,"E_NESTING","{head}");
    }
    assert!(parse("<int> |int x| -> <int> |int y| -> 1").is_err());
    for depth in [8,9,40,150] {
        let source=format!("pub suspends fnc main(): int {{ val f = {}1; return 0; }}",
            "susp |x| -> ".repeat(depth));
        let result=Parser::new(lexer::lex(&source).unwrap()).parse_program();
        if depth==8 {assert!(result.is_ok(),"{result:?}");}
        else {assert_eq!(result.unwrap_err().code,"E_NESTING");}
    }
}

#[test]
fn annotated_outer_lambda_distinguishes_nested_head_from_duplicate_annotation() {
    for outer in ["<int> |int x| -> ", "int • |int x| -> ", "|x| : int -> "] {
        for inner in ["<int> |int y| -> y", "int • |int y| -> y", "<Foo<Bar>> |y| -> y"] {
            let expr = format!("{outer}{inner}");
            let parsed = parse(&expr).unwrap_or_else(|d| panic!("{expr}: {d}"));
            let atto_compiler::ast::Stmt::Bind { init, .. } = &parsed.funcs[0].body[0] else { panic!("expected binding") };
            let atto_compiler::ast::ExprKind::Lambda { body: atto_compiler::ast::LambdaBody::Expression(body), return_type, .. } = &init.kind else { panic!("expected outer lambda") };
            assert_eq!(return_type.as_deref(), Some("int"));
            assert!(matches!(&body.kind, atto_compiler::ast::ExprKind::Lambda { return_type: Some(_), .. }));
        }
        let expr = format!("{outer}<int> x");
        assert_eq!(parse(&expr).unwrap_err().code, "E_SYNTAX");
    }
}
