use atto_compiler::{compile,lexer,collection_layout_guest};
use atto_compiler::check::{TStmt,TExpr};
use atto_compiler::ast::Type;
const BASE:&str=include_str!("shared-sequence-write-recovery-v1/negative.atto");
#[test]
fn unchanged_corpus_uses_real_try_and_store_ir(){
    let ir=collection_layout_guest::try_lower(&lexer::lex(BASE).unwrap()).unwrap().unwrap();
    let main=&ir.funcs[1];
    assert_eq!(main.ret,Type::Void);
    assert_eq!(main.locals, vec![Type::Array(0), Type::Int, Type::Bool, Type::Error, Type::Bool, Type::Bool, Type::Bool]);
    assert!(ir.guest_eh);
    assert!(matches!(main.body.first(),Some(TStmt::UnwindFrame{ret:None,..})));
    let t=main.body.iter().find(|s|matches!(s,TStmt::Try{..})).unwrap();
    let TStmt::Try{body,catch:Some(_),finally:Some(_),..}=t else{panic!("missing real catch/finally")};
    let TStmt::If(arms,Some(fallback))=&body[0] else{panic!("missing dispatch")};
    assert!(matches!(fallback.as_slice(),[TStmt::Panic(10)]));
    for (i,(_,stmts)) in arms.iter().enumerate(){
        assert!(matches!(stmts.as_slice(),[TStmt::CollectionStore{offset,value,..}] if *offset==((i+1)*8) as u32 && matches!(value.e,TExpr::I64(42))));
    }
    assert!(compile(BASE).unwrap().starts_with(b"\0asm"));
}
#[test]
fn recovery_scope_rejects_unsupported_cleanup_and_binder_escapes(){
    for source in [
        BASE.replace("catch (err)","catch (slots)"),
        BASE.replace("catch (err)","catch (stdio)"),
        BASE.replace("stdio.println(\"caught\");","stdio.println(err);"),
        BASE.replace("stdio.println(\"finally\");","return;"),
    ]{
        assert_ne!(source,BASE);
        assert!(compile(&source).is_err(),"{source}");
    }
    // A write in `finally` takes the ordinary path, as with `catch (Error err)`.
    compile(&BASE.replace("stdio.println(\"finally\");","slots[index] = 9;")).unwrap();
}

#[test]
fn every_supported_length_refines_the_dispatch_reference_at_typed_ir_boundary() {
    use atto_compiler::ast::BinOp;
    let mut branches=0;
    for len in 0usize..=32 {
        let values=(0..len).map(|v|(v as i64*17+3).to_string()).collect::<Vec<_>>().join(",");
        let src=format!("fnc selector(): int {{ return -4294967296; }} pub fnc main(): void {{ val Array<int> slots = [{values}]; val int i = selector(); try {{ slots[i] = 42; stdio.println(\"accepted\"); }} catch (err) {{ stdio.println(\"caught\"); }} finally {{ stdio.println(\"finally\"); }} return; }}");
        let ir=collection_layout_guest::try_lower(&lexer::lex(&src).unwrap()).unwrap().unwrap();
        let main=&ir.funcs[1];
        assert_eq!(ir.main,1);
        assert_eq!(main.ret,Type::Void);
        assert!(ir.heap && ir.guest_eh);
        assert!(matches!(&main.body[1],TStmt::Set(0,v) if matches!(&v.e,TExpr::CollectionAlloc(bytes) if *bytes==((len+1)*8) as u32)));
        assert!(matches!(&main.body[2],TStmt::CollectionStore{array,offset:0,value} if matches!(&array.e,TExpr::Local(0)) && matches!(&value.e,TExpr::I64(n) if *n==len as i64)));
        for i in 0..len {
            assert!(matches!(&main.body[3+i],TStmt::CollectionStore{array,offset,value} if *offset==((i+1)*8) as u32 && matches!(&array.e,TExpr::Local(0)) && matches!(&value.e,TExpr::I64(v) if *v==i as i64*17+3)));
        }
        assert!(matches!(&main.body[3+len],TStmt::Set(1,v) if matches!(&v.e,TExpr::Call(0,args) if args.is_empty())));
        let TStmt::Try{body,catch:Some(caught),finally:Some(cleanup),..}=&main.body[4+len] else {panic!("expected actual try");};
        assert_eq!(body.len(),2);
        assert_eq!(caught.len(),1);
        assert_eq!(cleanup.len(),1);
        if len==0 {
            assert!(matches!(&body[0],TStmt::Panic(10)));
        } else {
            let TStmt::If(arms,Some(fallback))=&body[0] else{panic!("expected dispatch");};
            assert_eq!(arms.len(),len);
            assert!(matches!(fallback.as_slice(),[TStmt::Panic(10)]));
            for (i,(cond,actions)) in arms.iter().enumerate() {
                assert_eq!(cond.ty,Type::Bool);
                assert!(matches!(&cond.e,TExpr::Bin(BinOp::Eq,left,right) if left.ty==Type::Int && right.ty==Type::Int && matches!(&left.e,TExpr::Local(1)) && matches!(&right.e,TExpr::I64(v) if *v==i as i64)));
                assert!(matches!(actions.as_slice(),[TStmt::CollectionStore{array,offset,value}] if *offset==((i+1)*8) as u32 && matches!(&array.e,TExpr::Local(0)) && matches!(&value.e,TExpr::I64(42))));
                branches+=1;
            }
        }
        assert!(matches!(main.body.last(),Some(TStmt::Return(None))));
        assert!(compile(&src).unwrap().starts_with(b"\0asm"));
    }
    assert_eq!(branches,528);
}
