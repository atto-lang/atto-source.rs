use atto_compiler::{compile,lexer,collection_layout_guest};
use atto_compiler::check::{TStmt,TExpr};
use atto_compiler::ast::Type;
const BASE:&str=include_str!("shared-sequence-write-recovery-v1/negative.atto");
#[test]
fn unchanged_corpus_uses_real_try_and_store_ir(){
    let ir=collection_layout_guest::try_lower(&lexer::lex(BASE).unwrap()).unwrap().unwrap();
    let main=&ir.funcs[1];
    assert_eq!(main.ret,Type::Void);
    assert!(ir.guest_eh);
    assert!(matches!(main.body.first(),Some(TStmt::UnwindFrame{ret:None,..})));
    let t=main.body.iter().find(|s|matches!(s,TStmt::Try{..})).unwrap();
    let TStmt::Try{body,catch:Some(_),finally:Some(_),..}=t else{panic!("missing real catch/finally")};
    let TStmt::If(arms,Some(fallback))=&body[0] else{panic!("missing dispatch")};
    assert!(matches!(fallback.as_slice(),[TStmt::Throw(_)]));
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
        BASE.replace("stdio.println(\"finally\");","slots[index] = 9;"),
        BASE.replace("stdio.println(\"caught\");","stdio.println(err);"),
        BASE.replace("stdio.println(\"finally\");","return;"),
    ]{
        assert_ne!(source,BASE);
        assert!(compile(&source).is_err(),"{source}");
    }
}
