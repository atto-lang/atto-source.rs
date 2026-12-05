//! Restricted diagnostic extraction, not a production allocator.
//! Only nontrapping scalar operations; refuse calls, branches, mutation,
//! ownership, cleanup and suspension rather than omit their effects.
use super::{TProgram,TStmt,TExpr,TE};
use crate::ast::{Type,BinOp};
use crate::diag::{Diagnostic,Pos};
fn deny() -> Diagnostic { Diagnostic::new(Pos::default(),"E_FRAME_EVENTS","unsupported checked scalar frame graph") }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Op { Begin=0, Use=1, Drop=2, Exit=5 }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Event { pub op:Op, pub cell:u32, pub next:Vec<usize> }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Cell { pub slot:u32, pub size:u64, pub align:u64 }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct FrameGraph { pub cells:Vec<Cell>,pub events:Vec<Event> }
fn size(t:Type)->Option<u64>{match t {Type::Int|Type::Float=>Some(8),Type::Bool=>Some(4),_=>None}}
fn reads(e:&TE, locals:&[Type], out:&mut Vec<usize>, fuel:&mut usize, depth:usize)->Result<(),Diagnostic>{
    if depth>=64 || size(e.ty).is_none(){return Err(deny());}
    *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
    match &e.e {
        TExpr::I64(_) if e.ty==Type::Int=>{},
        TExpr::Bool(_) if e.ty==Type::Bool=>{},
        TExpr::F64(_) if e.ty==Type::Float=>{},
        TExpr::Local(i) if locals.get(*i as usize)==Some(&e.ty)=>out.push(*i as usize),
        TExpr::Not(v) if e.ty==Type::Bool&&v.ty==Type::Bool=>reads(v,locals,out,fuel,depth+1)?,
        TExpr::FNeg(v) if e.ty==Type::Float&&v.ty==Type::Float=>reads(v,locals,out,fuel,depth+1)?,
        TExpr::IntToFloat(v) if e.ty==Type::Float&&v.ty==Type::Int=>reads(v,locals,out,fuel,depth+1)?,
        TExpr::Bin(op,a,b) if e.ty==Type::Bool&&a.ty==b.ty&&
            (matches!(op,BinOp::Eq|BinOp::Ne)||
             (matches!(a.ty,Type::Int|Type::Float)&&matches!(op,BinOp::Lt|BinOp::Le|BinOp::Gt|BinOp::Ge)))=>{
                reads(a,locals,out,fuel,depth+1)?;reads(b,locals,out,fuel,depth+1)?;
            },
        _=>return Err(deny())
    }
    Ok(())
}
struct Step { writes:Option<usize>, reads:Vec<usize>, terminal:bool }
fn flatten(body:&[TStmt],locals:&[Type],ret:Type,out:&mut Vec<Step>,fuel:&mut usize,depth:usize)->Result<(),Diagnostic>{
    if depth>=64{return Err(deny());}
    for s in body{
        *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
        if out.last().is_some_and(|x|x.terminal){return Err(deny());}
        let mut r=Vec::new();
        match s{
            TStmt::Block(inner)=>flatten(inner,locals,ret,out,fuel,depth+1)?,
            TStmt::Set(slot,v) if locals.get(*slot as usize)==Some(&v.ty)=>{
                reads(v,locals,&mut r,fuel,0)?;
                out.push(Step{writes:Some(*slot as usize),reads:r,terminal:false});
            },
            TStmt::Return(Some(v)) if v.ty==ret=>{
                reads(v,locals,&mut r,fuel,0)?;
                out.push(Step{writes:None,reads:r,terminal:true});
            },
            _=>return Err(deny())
        }
    }
    Ok(())
}
pub fn derive(p:&TProgram)->Result<FrameGraph,Diagnostic>{
    if p.funcs.len()!=1||p.main!=0||p.heap||p.strings||p.task_main||p.guest_eh||p.raise_tag||p.catch_depth
        ||!p.generators.is_empty()||!p.tasks.is_empty()||!p.imports.is_empty()||!p.data.is_empty()
        ||!p.globals.is_empty()||!p.actors.is_empty(){return Err(deny());}
    let f=&p.funcs[0];let n=f.locals.len();
    if f.name!="main"||!f.params.is_empty()||n==0||n>32||size(f.ret).is_none(){return Err(deny());}
    let cells=f.locals.iter().enumerate().map(|(i,t)|{
        let s=size(*t).ok_or_else(deny)?;Ok(Cell{slot:i as u32,size:s,align:s})
    }).collect::<Result<Vec<_>,Diagnostic>>()?;
    let mut steps=Vec::new();flatten(&f.body,&f.locals,f.ret,&mut steps,&mut 10000,0)?;
    if !steps.last().is_some_and(|x|x.terminal){return Err(deny());}
    let mut defined=[false;32];let mut last=[0usize;32];
    for (i,s) in steps.iter().enumerate(){
        for &j in &s.reads{if !defined[j]{return Err(deny());}last[j]=i;}
        if let Some(j)=s.writes{if defined[j]{return Err(deny());}defined[j]=true;last[j]=i;}
    }
    if defined[..n].iter().any(|v|!*v){return Err(deny());}
    let mut events=Vec::new();let mut live=[false;32];
    let mut emit=|op,cell:usize|{
        let next=if op==Op::Exit{vec![]}else{vec![events.len()+1]};
        events.push(Event{op,cell:cell as u32,next});
    };
    for (i,s) in steps.iter().enumerate(){
        for &j in &s.reads{emit(Op::Use,j);}
        for j in 0..n{if live[j]&&last[j]==i{emit(Op::Drop,j);live[j]=false;}}
        if let Some(j)=s.writes{
            emit(Op::Begin,j);live[j]=true;
            if last[j]==i{emit(Op::Drop,j);live[j]=false;}
        }
    }
    emit(Op::Exit,0);
    if live.iter().any(|x|*x)||events.len()>128{return Err(deny());}
    Ok(FrameGraph{cells,events})
}
