//! Opt-in, trusted closed counter ABI. No arbitrary export selection.
use crate::{ast::{BinOp,Type},check::{TE,TExpr,TStmt},Diagnostic,Pos};
fn denied()->Diagnostic { Diagnostic::new(Pos::default(),"E_MOBILE_COUNTER_ABI","expected closed public counter_step(int,int): int and zero-argument main") }
fn expr(e:&TE, allow_call:bool, target:u32)->bool {
    if !matches!(e.ty,Type::Int|Type::Bool) {return false;}
    match &e.e {
        TExpr::I64(_)|TExpr::Bool(_)|TExpr::Local(_)=>true,
        TExpr::Neg(a)|TExpr::Not(a)=>expr(a,allow_call,target),
        TExpr::Bin(op,a,b)=>matches!(op,BinOp::Add|BinOp::Sub|BinOp::Eq|BinOp::Ne|BinOp::Lt|BinOp::Le|BinOp::Gt|BinOp::Ge|BinOp::And|BinOp::Or)&&expr(a,allow_call,target)&&expr(b,allow_call,target),
        TExpr::Call(i,args)=>allow_call&&*i==target&&args.len()==2&&args.iter().all(|a|expr(a,false,target)),
        _=>false,
    }
}
fn body(stmts:&[TStmt], allow_call:bool,target:u32)->bool {
    stmts.iter().all(|s|match s {
        TStmt::Return(Some(e))=>expr(e,allow_call,target),
        TStmt::If(arms,alt)=>arms.iter().all(|(e,b)|expr(e,allow_call,target)&&body(b,allow_call,target))&&alt.as_ref().is_some_and(|b|body(b,allow_call,target)),
        _=>false,
    })
}
pub fn compile(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len()>crate::SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){return Err(denied());}
    let tokens=crate::lexer::lex(source)?;
    let word=|i:usize,w:&str|matches!(tokens.get(i).map(|t|&t.tok),Some(crate::lexer::Tok::Ident(s)) if s==w);
    // Public declaration is explicit at the first top-level header; never
    // infer authority from a string, comment, nested declaration or call.
    if !word(0,"pub")||!word(1,"fnc")||!word(2,"counter_step"){return Err(denied());}
    let parsed=crate::parser::Parser::new(tokens).parse_program()?;
    if parsed.funcs.len()!=2||!parsed.classes.is_empty()||!parsed.enums.is_empty()||!parsed.actors.is_empty()||parsed.actor_interface.is_some()||!parsed.array_types.is_empty(){return Err(denied());}
    if parsed.funcs.iter().any(|f|f.is_generator||f.is_suspending||f.declared_effects.is_some()||f.params.iter().any(|p|p.mutable||p.omittable||p.none_default.is_some()||p.omission_default.is_some())){return Err(denied());}
    if crate::library::expand(source)?!=source{return Err(denied());}
    let mut typed=None;
    let normal=crate::compile_inner_mode(source,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(denied)?;
    if p.funcs.len()!=2||p.main as usize>=2||p.heap||p.strings||!p.data.is_empty()||!p.globals.is_empty()||!p.actors.is_empty()||!p.generators.is_empty()||!p.tasks.is_empty()||p.task_main||p.guest_eh||p.raise_tag||p.catch_depth||!p.imports.is_empty(){return Err(denied());}
    let index=1-p.main;
    let step=&p.funcs[index as usize];let main=&p.funcs[p.main as usize];
    if step.name!="counter_step"||step.params!=[Type::Int,Type::Int]||step.ret!=Type::Int||!step.locals.is_empty()||main.name!="main"||!main.params.is_empty()||main.ret!=Type::Int||!main.locals.is_empty()||!body(&step.body,false,index)||!body(&main.body,true,index)||normal!=crate::wasm::emit(&p){return Err(denied());}
    let bytes=crate::wasm::emit_mobile_counter(&p,index);
    if bytes.len()>crate::wasm::MAX_OUTPUT{return Err(denied());}
    Ok(bytes)
}
