//! Contextual factory syntax is not a collection allocation capability.
use atto_compiler::{ast::{ExprKind, Stmt}, lexer, parser::Parser, compile};

#[test]
fn factory_of_is_contextual_and_preserves_receiver_and_arguments() {
    // Set and Entry stay contextual method calls: syntax is recognized but no
    // allocation/lowering is granted.
    for name in ["Set", "Entry"] {
        let src = format!("fnc main(): int {{ let x = {name}.of(1, 2); return 0; }}");
        let p = Parser::new(lexer::lex(&src).unwrap()).parse_program().expect("factory syntax");
        let Stmt::Bind { init, .. } = &p.funcs[0].body[0] else { panic!("binding"); };
        let ExprKind::MethodCall(receiver, method, args) = &init.kind else { panic!("method call"); };
        assert!(matches!(&receiver.kind, ExprKind::Var(n) if n == name));
        assert_eq!(method, "of");
        assert_eq!(args.len(), 2);
        // The current executable checker does not implement these factories.
        // No successful compilation or fabricated collection is acceptable.
        let err = compile(&src).expect_err("no generic collection lowering");
        assert_ne!(err.code, "E_SYNTAX", "{name}: {err}");
    }
    // Map.of is recognized by the merged collection front end as a static map
    // literal, but still does not allocate in this profile.
    {
        let src = "fnc main(): int { let x = Map.of(1, 2); return 0; }";
        let p = Parser::new(lexer::lex(src).unwrap()).parse_program().expect("map factory syntax");
        let Stmt::Bind { init, .. } = &p.funcs[0].body[0] else { panic!("binding"); };
        let ExprKind::Map(entries) = &init.kind else { panic!("map literal"); };
        assert_eq!(entries.len(), 1);
        let err = compile(src).expect_err("no generic collection lowering");
        assert_ne!(err.code, "E_SYNTAX", "{err}");
    }
    // Record.of requires static field labels; positional values stay rejected.
    {
        let src = "fnc main(): int { let x = Record.of(1, 2); return 0; }";
        let err = Parser::new(lexer::lex(src).unwrap())
            .parse_program()
            .expect_err("positional Record.of is not a record literal");
        assert_eq!(err.code, "E_UNSUPPORTED", "{err}");
    }
}

#[test]
fn of_is_not_a_general_member_or_bare_field_name() {
    for expr in ["x.of(1)", "Map.of", "Set.of", "Record.of", "of(1)"] {
        let src = format!("fnc main(): int {{ let x = {expr}; return 0; }}");
        let err = Parser::new(lexer::lex(&src).unwrap()).parse_program().expect_err(expr);
        assert_eq!(err.code, "E_SYNTAX", "{expr}: {err}");
    }
}
