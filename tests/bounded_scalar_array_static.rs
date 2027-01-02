use atto_compiler::{compile, lexer, collection_layout_guest};
use atto_compiler::check::{TExpr,TStmt};

#[test]
fn bounded_scalar_owner_uses_real_collection_ir() {
    let src = "pub fnc main(): int { val Array<int> slots = [11,22,33]; slots[1] = 42; return slots[0]; }";
    let ir=collection_layout_guest::try_lower(&lexer::lex(src).unwrap()).unwrap().unwrap();
    assert!(ir.heap);
    let body=&ir.funcs[0].body;
    assert!(matches!(&body[0], TStmt::Set(0,v) if matches!(&v.e,TExpr::CollectionAlloc(32))));
    assert!(matches!(&body[5], TStmt::CollectionStore{offset:16,..}));
    assert!(matches!(&body[6], TStmt::Return(Some(v)) if matches!(&v.e,TExpr::CollectionLoad{offset:8,..})));
    assert!(compile(src).unwrap().starts_with(b"\0asm"));
    assert_eq!(compile(src).unwrap(),compile(src).unwrap());
}

#[test]
fn invalid_static_wide_indices_never_emit_an_artifact() {
    for index in [-1i64,3,2147483648,4294967296,-4294967296,i64::MIN,i64::MAX] {
        for tail in [format!("slots[{index}] = 42; return 0;"),format!("return slots[{index}];"),format!("slots[0] = slots[{index}]; return 0;")] {
            let src=format!("pub fnc main(): int {{ val Array<int> slots = [11,22,33]; {tail} }}");
            assert_eq!(compile(&src).expect_err(&src).code,"E_LAYOUT_BOUNDS", "{src}");
        }
    }
}

#[test]
fn unproven_owner_escape_dynamic_and_budget_fail_closed() {
    let prefix="pub fnc main(): int { val Array<int> slots = [11,22,33];";
    for tail in ["slots[i] = 42; return 0;", "other[0] = 42; return 0;", "return slots;", "slots[0] = true; return 0;", "slots[0] = other[1]; return 0;"] {
        let src=format!("{prefix} {tail} }}");
        assert!(compile(&src).is_err(),"{src}");
    }
    // Past its budget the bounded profile steps aside for ordinary arrays.
    let too_many=vec!["0";33].join(",");
    let copies="slots[0] = slots[1];".repeat(129);
    let writes="slots[0] = 1;".repeat(129);
    for src in [
        format!("pub fnc main(): int {{ val Array<int> slots = [{too_many}]; return 0; }}"),
        format!("{prefix} {copies} return 0; }}"),
        format!("{prefix} {writes} return 0; }}"),
    ] {
        assert!(collection_layout_guest::try_lower(&lexer::lex(&src).unwrap()).is_err(),"{src}");
        assert!(compile(&src).unwrap().starts_with(b"\0asm"),"{src}");
    }
}
