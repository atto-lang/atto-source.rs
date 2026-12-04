//! Narrow opt-in mobile step pilot. Default WASM bytes remain unchanged.
use crate::{ast::{BinOp,Type},check::{TProgram,TStmt,TExpr,TE},diag::{Diagnostic,Pos},lexer::{Tok,Token}};
fn denied() -> Diagnostic {
    Diagnostic::new(Pos::default(),"E_MOBILE_STEP_PROFILE",
        "expected closed public counter_step(int,int):int and zero-argument main")
}
fn word(tokens:&[Token],i:usize,s:&str)->bool {
    matches!(tokens.get(i).map(|t|&t.tok),Some(Tok::Ident(v)) if v==s)
}
// Two explicit public top-level fncs only. No import, foreign, export
// directives, package visibility, or other top-level declaration syntax.
fn source_shape(tokens:&[Token])->bool {
    let mut i=0;
    for name in ["counter_step","main"] {
        if !word(tokens,i,"pub")||!word(tokens,i+1,"fnc")||!word(tokens,i+2,name){return false;}
        while let Some(t)=tokens.get(i) {
            if t.tok==Tok::LBrace {break;}
            if t.tok==Tok::Eof||t.tok==Tok::Semi{return false;}
            i+=1;
        }
        let mut depth=0usize;
        loop {
            match tokens.get(i).map(|t|&t.tok) {
                Some(Tok::LBrace)=>{depth+=1;if depth>32{return false;}},
                Some(Tok::RBrace)=>{if depth==0{return false;}depth-=1;},
                Some(Tok::Eof)|None=>return false,
                _=>{}
            }
            i+=1;if depth==0{break;}
        }
    }
    matches!(tokens.get(i).map(|t|&t.tok),Some(Tok::Eof))
}
fn expr(e:&TE,params:usize,depth:usize)->bool {
    if depth>32||!matches!(e.ty,Type::Int|Type::Bool){return false;}
    match &e.e {
        TExpr::I64(_)|TExpr::Bool(_)=>true,
        TExpr::Local(n)=>(*n as usize)<params,
        TExpr::Neg(a)|TExpr::Not(a)=>expr(a,params,depth+1),
        TExpr::Bin(op,a,b)=>matches!(op,BinOp::Add|BinOp::Sub|BinOp::Mul|BinOp::Eq|BinOp::Ne|BinOp::Lt|BinOp::Le|BinOp::Gt|BinOp::Ge|BinOp::And|BinOp::Or)
            &&expr(a,params,depth+1)&&expr(b,params,depth+1),
        _=>false
    }
}
fn body(stmts:&[TStmt],params:usize,depth:usize)->bool {
    depth<=32&&stmts.iter().all(|s|match s {
        TStmt::Return(Some(e))=>expr(e,params,0),
        TStmt::If(arms,other)=>arms.iter().all(|(c,b)|expr(c,params,0)&&body(b,params,depth+1))
            &&other.as_ref().is_none_or(|b|body(b,params,depth+1)),
        TStmt::Block(b)=>body(b,params,depth+1),
        _=>false
    })
}
fn admit(p:&TProgram)->Option<u32> {
    if p.funcs.len()!=2||p.heap||p.strings||!p.data.is_empty()||!p.globals.is_empty()||
       !p.actors.is_empty()||!p.generators.is_empty()||!p.tasks.is_empty()||
       p.task_main||p.guest_eh||p.raise_tag||p.catch_depth||!p.imports.is_empty(){return None;}
    let main=p.funcs.get(p.main as usize)?;
    if main.name!="main"||!main.params.is_empty()||main.ret!=Type::Int||!main.locals.is_empty()||!body(&main.body,0,0){return None;}
    let (idx,f)=p.funcs.iter().enumerate().find(|(_,f)|f.name=="counter_step")?;
    if f.params!=[Type::Int,Type::Int]||f.ret!=Type::Int||!f.locals.is_empty()||!body(&f.body,2,0){return None;}
    Some(idx as u32)
}
pub fn compile(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len()>crate::SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){return Err(denied());}
    let tokens=crate::lexer::lex(source)?;
    if !source_shape(&tokens)||crate::library::expand(source)?!=source{return Err(denied());}
    let mut typed=None;
    crate::compile_inner_mode(source,None,false,false,Some(&mut typed))?;
    let program=typed.ok_or_else(denied)?;
    let index=admit(&program).ok_or_else(denied)?;
    let bytes=crate::wasm::emit_mobile_step(&program,index);
    if bytes.len()>crate::wasm::MAX_OUTPUT{return Err(denied());}
    Ok(bytes)
}
