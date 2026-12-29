//! Regression for recovered lazy ADT dispatch in current-main typed IR.
use atto_compiler::{check::{self, TExpr, TStmt, TE}, lexer, parser::Parser, compile};

#[test]
fn bare_adt_payloads_are_projected_only_inside_reached_candidates() {
    let source = r#"
        fnc value(): Option<int> { return Some(42); }
        pub fnc main(): int {
            return match value() over
                Some(n) when n > 100 -> 0,
                Some(n) when n eq 42 -> n,
                Some() -> 1,
                None -> 0
            end;
        }
    "#;
    let ast = Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    let program = check::check(&ast).unwrap();
    let main = &program.funcs[program.main as usize];
    let dispatch = main.body.iter().find_map(|s| match s {
        TStmt::Block(body) => Some(body),
        _ => None,
    }).expect("checked match block");
    assert_eq!(dispatch.len(), 7);
    assert!(matches!(&dispatch[0], TStmt::Set(_, _)));
    assert!(matches!(&dispatch[1], TStmt::Set(_, TE { e: TExpr::Bool(false), .. })));
    for (i, candidate) in dispatch[2..6].iter().enumerate() {
        let TStmt::If(test, None) = candidate else { panic!("candidate must be conditionally reached"); };
        assert_eq!(test.len(), 1);
        let body = &test[0].1;
        assert_eq!(matches!(body.first(), Some(TStmt::Set(_, TE { e: TExpr::AdtPayload(_), .. }))), i < 2);
    }
    assert!(matches!(dispatch.last(), Some(TStmt::Unreachable)));
    let wasm = compile(source).unwrap();
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
}
