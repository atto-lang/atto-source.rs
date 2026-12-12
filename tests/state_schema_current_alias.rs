use atto_compiler::{ast::Type, check, lexer, parser::Parser};
use std::fs;

#[test]
fn current_main_revalidates_protected_schema_at_public_ast_boundary() {
    use atto_compiler::ast::{Constructor, FieldBinding, FieldMode, FieldVisibility};
    let source = fs::read_to_string("tests/fixtures/pass/180-standalone-state-critical.atto").unwrap();
    let original = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    assert!(check::check(&original).is_ok());
    for variant in 0..24 {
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
            15 => { let m = c.methods[0].clone(); c.methods.push(m); }
            16 => c.methods[0].name = "state_ro".into(),
            17 => c.methods[0].name = "state_w".into(),
            18 => c.methods[0].name = "handle_state_ro".into(),
            19 => c.methods[0].name = "handle_state_w".into(),
            20 => c.methods[0].params[0].name = "state_ro".into(),
            21 => c.methods[0].params[0].name = "state_w".into(),
            22 => c.methods[0].params[0].name = "handle_state_ro".into(),
            _ => c.methods[0].params[0].name = "handle_state_w".into(),
        }
        match check::check(&parsed) {
            Err(d) => assert_eq!(d.code, "E_STATE_BORROW", "schema {variant}: {d}"),
            Ok(_) => panic!("forged schema {variant} admitted"),
        }
    }
}

