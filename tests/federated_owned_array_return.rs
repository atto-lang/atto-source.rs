use atto_compiler::{compile,lexer,collection_layout_guest};
use atto_compiler::ast::Type;
use atto_compiler::check::{TExpr,TStmt};
#[test]
fn closed_owner_return_has_one_allocation_one_transfer_and_bounded_offsets(){
    for n in 0..=32 {
        let values=(0..n).map(|i|i.to_string()).collect::<Vec<_>>().join(",");
        let source=format!("fnc make_cells(): Array<int> {{ val Array<int> original = [{values}]; return rt take original; }} pub fnc main(): int {{ val Array<int> received = make_cells(); return received.size; }}");
        let p=collection_layout_guest::try_lower(&lexer::lex(&source).unwrap()).unwrap().unwrap();
        assert_eq!(p.main,1);assert_eq!(p.funcs.len(),2);
        let callee=&p.funcs[0];let caller=&p.funcs[1];
        assert!(callee.params.is_empty());assert_eq!(callee.ret,Type::Array(0));assert_eq!(callee.locals,vec![Type::Array(0)]);
        assert_eq!(callee.body.len(),n+3);
        assert!(matches!(&callee.body[0],TStmt::Set(0,e) if matches!(&e.e,TExpr::CollectionAlloc(b) if *b==((n+1)*8) as u32)));
        for j in 0..=n {
            assert!(matches!(&callee.body[j+1],TStmt::CollectionStore{array,offset,..} if matches!(&array.e,TExpr::Local(0)) && *offset==(j*8) as u32));
        }
        assert!(matches!(callee.body.last().unwrap(),TStmt::Return(Some(e)) if matches!(&e.e,TExpr::Local(0))));
        assert_eq!(caller.body.len(),2);
        assert!(matches!(&caller.body[0],TStmt::Set(0,e) if matches!(&e.e,TExpr::Call(0,a) if a.is_empty())));
        assert!(matches!(&caller.body[1],TStmt::Return(Some(e)) if matches!(&e.e,TExpr::CollectionLoad{array,offset:0} if matches!(&array.e,TExpr::Local(0)))));
        assert!(compile(&source).unwrap().starts_with(b"\0asm"));
    }
}
