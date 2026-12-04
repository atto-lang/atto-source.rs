//! Narrow diagnostic bridge: checker-issued binding provenance matched against
//! actual typed assignments and local occurrences in straight-line main.
//! A scalar snapshot is not a runtime reference. This is not a reclamation,
//! general NLL, exceptional-path, or independent source-to-native proof.
use crate::{ast::Type,check::{TExpr,TStmt,TProgram,TE},Diagnostic,Pos};
use std::{cell::RefCell,collections::BTreeSet};
type R<T>=Result<T,Diagnostic>;
fn deny(s:&str)->Diagnostic{Diagnostic::new(Pos::default(),"E_LOAN_CENSUS",s)}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind{SharedClass,MutableClass,FieldSnapshot,ScalarSnapshot}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Binding{
 pub alias:u32,pub owner:u32,pub field:Option<u32>,pub kind:Kind,
 pub issue:usize,pub end:Option<usize>,pub reads:Vec<usize>,
}
#[derive(Debug,Default)]
pub(crate) struct Record{pub function:u32,pub bindings:Vec<Binding>,pub source_issues:Vec<usize>,pub valid:bool}
impl Record{
 pub(crate) fn issue(&mut self,alias:u32,owner:u32,field:Option<u32>,kind:Kind){
  self.bindings.push(Binding{alias,owner,field,kind,issue:usize::MAX,end:None,reads:vec![]});
 }
 pub(crate) fn after(&mut self,stmt:usize,ended:&[u32]){
  for b in &mut self.bindings{
   if b.issue==usize::MAX{b.issue=stmt;}
   if ended.contains(&b.alias) && b.end.replace(stmt).is_some(){self.valid=false;}
  }
 }
}
thread_local!{static CAPTURE:RefCell<Option<Option<Record>>>=const{RefCell::new(None)};}
#[inline]
pub(crate) fn enabled()->bool {
 #[cfg(all(target_arch="wasm32",feature="browser-no-host-census"))]
 { false }
 #[cfg(not(all(target_arch="wasm32",feature="browser-no-host-census")))]
 { CAPTURE.with(|c|c.borrow().is_some()) }
}
pub(crate) fn record(mut r:Record){CAPTURE.with(|c|{if let Some(slot)=c.borrow_mut().as_mut(){if slot.is_some(){r.valid=false;}*slot=Some(r);}})}
pub(crate) struct Guard;
impl Guard{
 #[cfg(all(target_arch="wasm32",feature="browser-no-host-census"))]
 pub(crate) fn begin()->R<Self>{Err(deny("host loan census unavailable in browser size probe"))}
 #[cfg(not(all(target_arch="wasm32",feature="browser-no-host-census")))]
 pub(crate) fn begin()->R<Self>{
  if enabled(){return Err(deny("nested loan census"))}
  CAPTURE.with(|c|*c.borrow_mut()=Some(None));Ok(Self)
 }
 pub(crate) fn finish(&self)->R<Record>{CAPTURE.with(|c|c.borrow_mut().take().flatten()).ok_or_else(||deny("no main provenance"))}
}
impl Drop for Guard{fn drop(&mut self){CAPTURE.with(|c|*c.borrow_mut()=None);}}
fn expr(e:&TE,reads:&mut Vec<u32>,calls:&mut Vec<u32>,depth:usize,fuel:&mut usize)->R<()>{
 *fuel=fuel.checked_sub(1).ok_or_else(||deny("expression budget"))?;
 if depth>=128{return Err(deny("expression depth"))}
 match &e.e{
  TExpr::I64(_)|TExpr::Bool(_)=>{},
  TExpr::Local(s)=>reads.push(*s),
  TExpr::Neg(v)|TExpr::Not(v)=>expr(v,reads,calls,depth+1,fuel)?,
  TExpr::Bin(_,l,r)|TExpr::Builtin(_,l,r)=>{expr(l,reads,calls,depth+1,fuel)?;expr(r,reads,calls,depth+1,fuel)?;}
  TExpr::FieldGet{obj,..}=>expr(obj,reads,calls,depth+1,fuel)?,
  TExpr::Call(_,args)=>{for a in args{let start=reads.len();expr(a,reads,calls,depth+1,fuel)?;calls.extend_from_slice(&reads[start..]);}}
  _=>return Err(deny("unmodelled typed expression"))
 }
 Ok(())
}
pub(crate) fn reconcile(p:&TProgram,mut r:Record)->R<Vec<Binding>>{
 if !r.valid||r.function!=p.main||p.strings||!p.data.is_empty()||!p.imports.is_empty()||!p.actors.is_empty()||!p.globals.is_empty()||!p.generators.is_empty()||!p.tasks.is_empty()||p.task_main||p.guest_eh||p.raise_tag||p.catch_depth{return Err(deny("outside loan census profile"))}
 if r.source_issues!=r.bindings.iter().map(|b|b.issue).collect::<Vec<_>>(){return Err(deny("source binding census mismatch"))}
 let f=p.funcs.get(p.main as usize).ok_or_else(||deny("main index"))?;
 if f.name!="main"||!f.params.is_empty()||f.ret!=Type::Int||f.body.len()>4096||r.bindings.len()>1024{return Err(deny("main profile"))}
 let ty=|s:u32|f.locals.get(s as usize).copied().ok_or_else(||deny("unknown slot"));
 let mut aliases=BTreeSet::new();
 for b in &r.bindings{
  if b.owner==b.alias||!aliases.insert(b.alias)||b.issue>=f.body.len()||b.owner>=b.alias{return Err(deny("binding identity"))}
  let TStmt::Set(s,v)=&f.body[b.issue] else{return Err(deny("missing typed binding"))};
  if *s!=b.alias||ty(*s)?!=v.ty{return Err(deny("binding slot mismatch"))}
  match (b.kind,&v.e){
   (Kind::SharedClass|Kind::MutableClass,TExpr::Local(s)) if *s==b.owner&&matches!(ty(*s)?,Type::Class(_))&&ty(*s)?==v.ty&&b.field.is_none()=>{},
   (Kind::ScalarSnapshot,TExpr::Local(s)) if *s==b.owner&&matches!(ty(*s)?,Type::Int|Type::Bool)&&ty(*s)?==v.ty&&b.field.is_none()=>{},
   (Kind::FieldSnapshot,TExpr::FieldGet{obj,offset}) if matches!(&obj.e,TExpr::Local(s) if *s==b.owner)&&b.field==Some(*offset)&&matches!(ty(b.owner)?,Type::Class(_))&&matches!(v.ty,Type::Int|Type::Bool)=>{},
   _=>return Err(deny("typed binding provenance mismatch"))
  }
  if b.kind==Kind::ScalarSnapshot{if b.end.is_some(){return Err(deny("snapshot marked as loan"))}}
  else if !b.end.is_some_and(|e|e>=b.issue&&e<f.body.len()){return Err(deny("missing lifetime end"))}
 }
 let mut fuel=100_000;
 for (i,s) in f.body.iter().enumerate(){
  let mut reads=vec![];let mut calls=vec![];
  let (assignment,write)=match s{
   TStmt::Set(slot,v)=>{expr(v,&mut reads,&mut calls,0,&mut fuel)?;(Some(*slot),None)}
   TStmt::Expr(v)=>{expr(v,&mut reads,&mut calls,0,&mut fuel)?;(None,None)}
   TStmt::Return(Some(v)) if i+1==f.body.len()=>{expr(v,&mut reads,&mut calls,0,&mut fuel)?;(None,None)}
   TStmt::FieldSet{obj,offset,value,..}=>{
    let TExpr::Local(slot)=&obj.e else{return Err(deny("nonlocal field write"))};
    expr(obj,&mut reads,&mut calls,0,&mut fuel)?;expr(value,&mut reads,&mut calls,0,&mut fuel)?;(None,Some((*slot,*offset)))
   },
   _=>return Err(deny("unmodelled typed statement"))
  };
  for b in &mut r.bindings{
   if assignment==Some(b.alias)&&i!=b.issue{return Err(deny("alias overwritten"))}
   if calls.contains(&b.alias){return Err(deny("loan or snapshot passed to call"))}
   if b.kind!=Kind::ScalarSnapshot&&i>b.issue&&i<=b.end.unwrap(){
    if b.kind==Kind::MutableClass&&reads.contains(&b.owner){return Err(deny("owner read during exclusive loan"))}
    if assignment==Some(b.owner){return Err(deny("owner redefined during loan"))}
    if let Some((slot,offset))=write{
     if (slot==b.alias&&b.kind!=Kind::MutableClass)||(slot==b.owner&&(b.field.is_none()||b.field==Some(offset))){return Err(deny("write conflicts with loan"))}
    }
   }
   for &slot in &reads{if slot==b.alias{
    if i<=b.issue||b.end.is_some_and(|e|i>e){return Err(deny("alias read outside recorded lifetime"))}
    b.reads.push(i);
   }}
  }
 }
 Ok(r.bindings)
}

#[cfg(test)]
mod mutation_tests{
 use super::*;
 fn fixture()->(TProgram,Record){
  let _guard=Guard::begin().unwrap();
  let source="define class C as pub let int x = 21; end pub fnc main(): int { val c = new C(); val v = borrow! c; return v.x + v.x; }";
  let ast=crate::parser::Parser::new(crate::lexer::lex(source).unwrap()).parse_program().unwrap();
  let program=crate::check::check(&ast).unwrap();
  (program,_guard.finish().unwrap())
 }
 #[test]
 fn independently_detect_malformed_checked_binding_provenance(){
  for mode in 0..7{
   let (mut p,mut r)=fixture();
   match mode{
    0=>r.bindings.clear(),
    1=>r.bindings[0].owner=r.bindings[0].alias,
    2=>r.bindings[0].issue=0,
    3=>r.bindings[0].end=Some(1),
    4=>r.bindings[0].kind=Kind::ScalarSnapshot,
    5=>{let b=r.bindings[0].clone();r.bindings.push(b);},
    6=>{let f=&mut p.funcs[p.main as usize];if let TStmt::Set(_,v)=&mut f.body[1]{v.e=TExpr::Local(99);}else{panic!("fixture");}},
    _=>unreachable!()
   }
   assert_eq!(reconcile(&p,r).unwrap_err().code,"E_LOAN_CENSUS","mutant {mode}");
  }
 }
}
