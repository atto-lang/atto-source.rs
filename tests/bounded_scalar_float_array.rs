use atto_compiler::{compile, lexer, collection_layout_guest};
use atto_compiler::ast::Type;
use atto_compiler::check::{TExpr,TStmt};

#[test]
fn typed_float_cells_never_use_integer_payloads() {
    let source="pub fnc main(): int { val Array<float> w = [0.5, 2.0]; w[0] = w[0] * w.get(1); if w[0] neq 1.0 do return 7; fi return 42; }";
    let tokens=lexer::lex(source).expect("lex");
    let program=collection_layout_guest::try_lower(&tokens).expect("typed").expect("collection");
    assert!(program.heap);
    assert_eq!(program.main,0);
    let body=&program.funcs[0].body;
    assert!(matches!(&body[1],TStmt::CollectionStore{offset:0,value,..} if value.ty==Type::Int));
    for (i,offset) in [(2,8),(3,16),(4,8)] {
        assert!(matches!(&body[i],TStmt::CollectionStore{offset:o,value,..} if *o==offset && value.ty==Type::Float));
    }
    let TStmt::CollectionStore{value,..}=&body[4] else {panic!("store")};
    let TExpr::Bin(_,left,right)=&value.e else {panic!("typed arithmetic")};
    assert!(matches!(&left.e,TExpr::CollectionLoad{offset:8,..}) && left.ty==Type::Float);
    assert!(matches!(&right.e,TExpr::CollectionLoad{offset:16,..}) && right.ty==Type::Float);
    assert!(compile(source).unwrap().starts_with(b"\0asm"));
}

#[test]
fn invalid_index_and_type_fail_before_artefact() {
    for source in [
        "pub fnc main(): int { val Array<float> w = [1]; return 42; }",
        "pub fnc main(): int { val Array<float> w = [1.0]; w[0] = 1; return 42; }",
        "pub fnc main(): int { val Array<float> w = [1.0]; w[-1] = 2.0; return 42; }",
        "pub fnc main(): int { val Array<float> w = [1.0]; if w[4294967296] neq 1.0 do return 7; fi return 42; }",
        "pub fnc main(): int { val Array<float> w = [1.0]; if w.get(1) neq 1.0 do return 7; fi return 42; }",
        "pub fnc main(): int { val Array<float> w = [1.0]; w[0] = other(); return 42; }",
        "pub fnc main(): int { val Array<float> w = []; w[0] = 1.0; return 42; }",
    ] { assert!(compile(source).is_err(),"{source}"); }
}

#[test]
fn fp64_statement_delimiters_are_paired_on_the_typed_path() {
    let fixture = |guard: &str| format!(
        "pub fnc main(): int {{ val Array<float> w = [1.0]; {guard} return 42; }}"
    );
    for guard in [
        "if w[0] eq 1.0 do return 7; fi",
        "do if w[0] eq 1.0 then return 7; fi",
        "if w[0] eq 1.0 { return 7; }",
        "if w[0] eq 1.0 then return 7; fi", // legacy input
    ] {
        let tokens = lexer::lex(&fixture(guard)).unwrap();
        assert!(collection_layout_guest::try_lower(&tokens).unwrap().is_some());
    }
    for guard in [
        "do if w[0] eq 1.0 do return 7; fi",
        "if w[0] eq 1.0 { return 7; fi",
        "if w[0] eq 1.0 { return 7; } fi",
        "do w[0] = 1.0;",
    ] {
        let tokens = lexer::lex(&fixture(guard)).unwrap();
        assert!(collection_layout_guest::try_lower(&tokens).is_err(), "{guard}");
    }
}
