//! Closed straight-line typed allocation census, diagnostic only.
//! Counts reachable allocation occurrences for a normal completed main call.
//! No ownership, reclamation, memory safety, or exceptional execution proof.
use crate::{ast::Type,check::{TExpr,TStmt,TProgram,TE},Diagnostic,Pos};
fn denied(msg:&str)->Diagnostic{Diagnostic::new(Pos::default(),"E_ALLOC_CENSUS",msg)}
type R<T>=Result<T,Diagnostic>;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Allocation {pub function:u32,pub site:u32,pub bytes:u32}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Census{pub allocations:Vec<Allocation>,pub bytes:u64,pub heap_enabled:bool}
fn scalar(t:Type)->bool{matches!(t,Type::Int|Type::Bool|Type::Class(_)|Type::Void)}
struct Walker<'a>{p:&'a TProgram, active:Vec<u32>,out:Census,fuel:usize}
impl Walker<'_>{
 fn tick(&mut self)->R<()>{self.fuel=self.fuel.checked_sub(1).ok_or_else(||denied("work limit"))?;Ok(())}
 fn expr(&mut self, f:u32, e:&TE, site:&mut u32, depth:usize)->R<()>{
  self.tick()?;if depth>=128||!scalar(e.ty){return Err(denied("expression profile"))}
  let ordinal=*site;*site=site.checked_add(1).ok_or_else(||denied("site overflow"))?;
  match &e.e{
   TExpr::I64(_)|TExpr::Bool(_)|TExpr::Local(_)=>{},
   TExpr::Neg(v)|TExpr::Not(v)=>self.expr(f,v,site,depth+1)?,
   TExpr::Bin(_,l,r)|TExpr::Builtin(_,l,r)=>{self.expr(f,l,site,depth+1)?;self.expr(f,r,site,depth+1)?;}
   TExpr::Call(target,args)=>{for arg in args{self.expr(f,arg,site,depth+1)?;}self.call(*target)?;}
   TExpr::FieldGet{obj,..}=>self.expr(f,obj,site,depth+1)?,
   TExpr::Alloc(n)=>{
    if !matches!(e.ty,Type::Class(_))||!self.p.heap||*n==0||n%8!=0||self.out.allocations.len()>=4096{return Err(denied("allocation profile or budget"))}
    self.out.bytes=self.out.bytes.checked_add(u64::from(*n)).ok_or_else(||denied("allocation byte overflow"))?;
    self.out.allocations.push(Allocation{function:f,site:ordinal,bytes:*n});
   }
   _=>return Err(denied("unmodelled expression or allocation effect"))
  }
  Ok(())
 }
 fn body(&mut self,f:u32,body:&[TStmt],site:&mut u32,depth:usize)->R<bool>{
  if depth>=128{return Err(denied("body depth"))}
  for (i,s) in body.iter().enumerate(){
   self.tick()?;
   let returned=match s{
    TStmt::Set(_,e)|TStmt::Expr(e)=>{self.expr(f,e,site,0)?;false}
    TStmt::FieldSet{obj,value,ty,..}=>{if !scalar(*ty){return Err(denied("field type"))}self.expr(f,obj,site,0)?;self.expr(f,value,site,0)?;false}
    TStmt::Return(e)=>{if let Some(v)=e{self.expr(f,v,site,0)?;}true}
    TStmt::Block(inner)=>self.body(f,inner,site,depth+1)?,
    _=>return Err(denied("unmodelled branch, loop, cleanup or state effect"))
   };
   if returned{if i+1!=body.len(){return Err(denied("statement after return"))}return Ok(true)}
  }
  Ok(false)
 }
 fn call(&mut self,id:u32)->R<()>{
  self.tick()?;
  if self.active.len()>=64||self.active.contains(&id){return Err(denied("recursive or deep call graph"))}
  let p=self.p;let f=p.funcs.get(id as usize).ok_or_else(||denied("call index"))?;
  if !scalar(f.ret)||f.params.iter().chain(&f.locals).any(|t|!scalar(*t)){return Err(denied("function type"))}
  self.active.push(id);let mut site=0;let returned=self.body(id,&f.body,&mut site,0)?;
  self.active.pop();if !returned&&f.ret!=Type::Void{return Err(denied("missing return"))}
  Ok(())
 }
}
pub(crate) fn from_checked(p:&TProgram)->R<Census>{
 if p.funcs.len()>256||p.strings||!p.data.is_empty()||!p.imports.is_empty()||!p.globals.is_empty()||!p.actors.is_empty()||!p.generators.is_empty()||!p.tasks.is_empty()||p.task_main||p.guest_eh||p.raise_tag||p.catch_depth{return Err(denied("outside closed allocation profile"))}
 let main=p.funcs.get(p.main as usize).ok_or_else(||denied("entry index"))?;
 if main.ret!=Type::Int||!main.params.is_empty(){return Err(denied("entry signature"))}
 let mut walker=Walker{p,active:vec![],out:Census{allocations:vec![],bytes:0,heap_enabled:p.heap},fuel:100000};
 walker.call(p.main)?;Ok(walker.out)
}
