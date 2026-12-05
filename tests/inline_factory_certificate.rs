use atto_compiler::{ast::Type, check::{self, inline_factory_certificate as cert, Import, TExpr, TStmt, TE}, lexer, parser::Parser};

fn checked(source: &str) -> check::TProgram {
    let p=Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    check::check(&p).unwrap()
}
const SOURCE:&str="fnc make_adder(int offset):fnc(int)->int{return |n|:int -> n+offset;} pub fnc main():int{val f=make_adder(1);val g=make_adder(10);return f(g(20))+f(10);}";
#[test]
fn production_checked_ir_has_recomputed_scalar_capture_facts() {
    let p=checked(SOURCE);
    let c=cert::derive(&p).expect("production typed certificate");
    assert_eq!(c.captures.len(),2);
    assert_eq!(c.captures.iter().map(|s|s.defined_at).collect::<Vec<_>>(),vec![0,1]);
    assert_eq!(c.captures.iter().map(|s|s.may_reads).collect::<Vec<_>>(),vec![2,1]);
    assert!(c.captures.iter().all(|s|s.live_through_statement==2));
    assert_eq!(c.may_call_sites,3);
    assert!(cert::verify(&p,&c));
    assert!(!p.heap && p.imports.is_empty());
    let mut forged=c.clone();forged.captures[0].may_reads=0;
    assert!(!cert::verify(&p,&forged));
    assert!(atto_compiler::compile(SOURCE).unwrap().starts_with(b"\0asm"));
}
#[test]
fn unused_capture_preserves_initializer_and_has_zero_reads() {
    let p=checked("fnc make_adder(int offset):fnc(int)->int{return |n|:int -> n+offset;} pub fnc main():int{val f=make_adder(9223372036854775807+1);return 42;}");
    let c=cert::derive(&p).unwrap();
    assert_eq!(c.captures.len(),1);assert_eq!(c.captures[0].may_reads,0);
    assert_eq!(c.may_call_sites,0);
    assert_eq!(c.captures[0].live_through_statement,1);
    assert!(matches!(p.funcs[p.main as usize].body[0],TStmt::Set(_, _)));
}
#[test]
fn mutated_checked_ir_fails_closed() {
    let p=checked(SOURCE);
    let c=cert::derive(&p).unwrap();
    let int=|e|TE{e,ty:Type::Int};
    let mut variants=Vec::new();
    let mut q=p.clone();q.heap=true;variants.push(q);
    let mut q=p.clone();q.imports.push(Import::PrintI64);variants.push(q);
    let mut q=p.clone();q.funcs[c.main as usize].body[0]=TStmt::Set(999,int(TExpr::I64(1)));variants.push(q);
    let mut q=p.clone();q.funcs[c.main as usize].body[0]=TStmt::Set(0,int(TExpr::Local(1)));variants.push(q);
    let mut q=p.clone();q.funcs[c.main as usize].body[1]=TStmt::Set(0,int(TExpr::I64(2)));variants.push(q);
    let mut q=p.clone();q.funcs[c.main as usize].body.pop();variants.push(q);
    let mut q=p.clone();q.funcs[c.helper as usize].body[0]=TStmt::Return(Some(int(TExpr::Local(99))));variants.push(q);
    let mut q=p.clone();q.funcs[c.helper as usize].body[0]=TStmt::Return(Some(int(TExpr::Call(c.helper,vec![int(TExpr::I64(0)),int(TExpr::I64(1))]))));variants.push(q);
    let mut q=p.clone();let f=&mut q.funcs[c.main as usize];*f.body.last_mut().unwrap()=TStmt::Return(Some(int(TExpr::Call(c.helper,vec![int(TExpr::Local(99)),int(TExpr::I64(1))]))));variants.push(q);
    let mut q=p.clone();let f=&mut q.funcs[c.main as usize];*f.body.last_mut().unwrap()=TStmt::Return(Some(int(TExpr::Call(c.main,vec![]))));variants.push(q);
    let mut q=p.clone();q.funcs[c.main as usize].locals[0]=Type::Bool;variants.push(q);
    assert_eq!(variants.len(),11);
    for (i,q) in variants.iter().enumerate(){assert!(cert::derive(q).is_none(),"mutant {i}");assert!(!cert::verify(q,&c),"mutant {i}");}
}
