use atto_compiler::{ast::Type, check::{self,TExpr,TStmt}, lexer, parser::Parser};
use std::fs;

fn typed() -> check::TProgram {
    let source = fs::read_to_string("tests/fixtures/pass/180-standalone-state-critical.atto").unwrap();
    let parsed = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    check::check(&parsed).unwrap()
}

#[test]
fn critical_write_retains_guard_and_protected_opcodes_in_typed_ir() {
    let program = typed();
    let increment = program.funcs.iter().find(|f| f.name == "Counter.increment").unwrap();
    let mut found = false;
    for statement in &increment.body {
        if let TStmt::StateCriticalWrite(body) = statement {
            assert_eq!(body.len(), 1);
            let TStmt::StateFieldWrite { obj, ty, value, .. } = &body[0] else {
                panic!("state assignment was erased into ordinary FieldSet");
            };
            assert!(matches!(obj.ty, Type::Class(_)));
            assert_eq!(*ty, Type::Int);
            assert!(matches!(&value.e, TExpr::Bin(..)));
            found = true;
        }
    }
    assert!(found, "protected write must remain a distinct typed scope");
}

#[test]
fn critical_read_is_not_lowered_to_ordinary_field_get() {
    let program = typed();
    let read = program.funcs.iter().find(|f| f.name == "Counter.read_count").unwrap();
    let result = read.body.iter().find_map(|stmt| match stmt {
        TStmt::Return(Some(value)) => Some(value), _ => None,
    }).expect("read_count must return a state projection");
    assert!(matches!(result.e, TExpr::StateFieldRead { .. }),
        "critical-read must preserve typed ownership authority through IR");
}

#[test]
fn state_constructor_can_still_initialize_storage_without_a_guest_lease() {
    let program = typed();
    let constructor = program.funcs.iter().find(|f| f.name == "Counter.new").unwrap();
    assert!(constructor.body.iter().any(|stmt| matches!(stmt,TStmt::FieldSet {..})));
    assert!(!constructor.body.iter().any(|stmt| matches!(stmt,TStmt::StateFieldWrite {..})),
        "creation must not forge a state write loan");
}

#[test]
fn critical_read_block_never_escalates_to_exclusive_state_write() {
    let source = r#"
define state Counter as
  state { let int count: 0; }
  pub bad(): void {
    handle_state(critical-read |s| -> {});
  }
end
pub fnc main(): int { return 0; }
"#;
    let diagnostic = atto_compiler::compile(source).unwrap_err();
    assert_eq!(diagnostic.code, "E_STATE_BORROW", "{diagnostic}");
}

#[test]
fn current_main_revalidates_protected_schema_at_public_ast_boundary() {
    use atto_compiler::ast::{Constructor, FieldBinding, FieldMode, FieldVisibility};
    let source = fs::read_to_string("tests/fixtures/pass/180-standalone-state-critical.atto").unwrap();
    let original = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    assert!(check::check(&original).is_ok());
    for variant in 0..16 {
        let mut parsed = original.clone();
        let c = parsed.classes.iter_mut().find(|c| c.name == "Counter").unwrap();
        match variant {
            0 => c.fields[0].visibility = FieldVisibility::Public,
            1 => c.fields[0].visibility = FieldVisibility::Package,
            2 => c.fields[0].mode = FieldMode::Final,
            3 => c.fields[0].binding = FieldBinding::Let,
            4 => c.fields[0].referent_mutable = true,
            5 => c.fields[0].init = None,
            6 => c.fields[0].ty = Type::Str,
            7 => c.fields[0].ty = Type::Float,
            8 => c.fields.clear(),
            9 => c.methods[0].is_static = true,
            10 => c.methods[0].name = "handle_state".into(),
            11 => c.methods[0].params[0].name = "s".into(),
            12 => c.ctor = Some(Constructor { pos: c.pos, params: vec![], body: vec![] }),
            13 => { let f = c.fields[0].clone(); c.fields.resize(129, f); }
            14 => { let m = c.methods[0].clone(); c.methods.resize(65, m); }
            _ => { let m = c.methods[0].clone(); c.methods.push(m); }
        }
        match check::check(&parsed) {
            Err(d) => assert_eq!(d.code, "E_STATE_BORROW", "schema {variant}: {d}"),
            Ok(_) => panic!("forged schema {variant} admitted"),
        }
    }
}

#[test]
fn rewritten_critical_write_cannot_bypass_parser_effect_restrictions() {
    use atto_compiler::ast::{Expr, ExprKind, Stmt};
    let source = fs::read_to_string("tests/fixtures/pass/180-standalone-state-critical.atto").unwrap();
    let original = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    assert!(check::check(&original).is_ok());
    for variant in 0..8 {
        let mut parsed = original.clone();
        let c = parsed.classes.iter_mut().find(|c| c.name == "Counter").unwrap();
        let method = c.methods.iter_mut().find(|m| m.name == "increment").unwrap();
        let Stmt::StateWrite { body, pos } = &mut method.body[0] else { panic!("expected critical scope"); };
        let pos = *pos;
        let literal = Expr { kind: ExprKind::Int(Some(1)), pos };
        let call = Expr { kind: ExprKind::Call("stdio.println".into(), vec![literal.clone()]), pos };
        match variant {
            0 => body.push(Stmt::Return(None, pos)),
            1 => body.push(Stmt::Expr(call.clone())),
            2 => body.push(Stmt::Loop { body: vec![], pos }),
            3 => body.push(Stmt::StateWrite { body: vec![], pos }),
            4 => body.push(Stmt::Assign { name: "amount".into(), value: literal, pos }),
            _ => {
                let Stmt::FieldAssign { target, value, .. } = &mut body[0] else { panic!("expected state assignment"); };
                match variant {
                    5 => target.kind = ExprKind::Var("amount".into()),
                    6 => *value = call,
                    _ => value.kind = ExprKind::StateRead("count".into()),
                }
            }
        }
        let diagnostic = check::check(&parsed).unwrap_err();
        assert_eq!(diagnostic.code, "E_STATE_BORROW", "critical variant {variant}: {diagnostic}");
    }
}
