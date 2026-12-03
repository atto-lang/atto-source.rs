use atto_compiler::{compile,lexer,collection_layout_guest};
use atto_compiler::check::{TStmt,TExpr};
#[test]
fn dynamic_dispatch_has_one_call_and_one_store_per_admitted_arm() {
    let src="fnc selector(): int { return 1; } pub fnc main(): int { val Array<int> slots = [11,22,33]; val int i = selector(); slots[i] = 42; return slots[i]; }";
    let program=collection_layout_guest::try_lower(&lexer::lex(src).unwrap()).unwrap().unwrap();
    assert_eq!(program.main,1); assert!(program.guest_eh);
    let body=&program.funcs[1].body;
    assert!(matches!(&body[5],TStmt::Set(1,v) if matches!(&v.e,TExpr::Call(0,a) if a.is_empty())));
    let TStmt::If(arms,Some(fallback))=&body[6] else {panic!("missing dynamic dispatch")};
    assert_eq!(arms.len(),3);
    for (i,(_,statements)) in arms.iter().enumerate() {
        assert!(matches!(statements.as_slice(),[TStmt::CollectionStore{offset,..}] if *offset==((i+1)*8) as u32));
    }
    assert!(matches!(fallback.as_slice(),[TStmt::Throw(_)]));
    assert!(compile(src).unwrap().starts_with(b"\0asm"));
}
#[test]
fn dynamic_profile_rejects_unproven_names_and_calls() {
    let base="fnc selector(): int { return 1; } pub fnc main(): int { val Array<int> slots = [11,22,33]; val int i = selector(); slots[i] = 42; return slots[i]; }";
    for src in [base.replace("slots[i] =","slots[j] ="),base.replace("val int i =","val int slots ="),base.replace("i = selector()","i = other()"),base.replace("return slots[i]","return slots")] {
        assert!(compile(&src).is_err(),"{src}");
    }
}
