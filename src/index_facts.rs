//! Pilot host-side semantic facts from production checked typed IR.
//! No guest imports, runtime metadata or SQLite dependency.
use crate::{ast::{Type,Stmt},check::{self,TE,TExpr,TStmt},diag::{Diagnostic,Pos}};
use std::collections::{BTreeMap,BTreeSet};
use std::fmt::Write as _;
type R<T> = Result<T,Diagnostic>;
fn unsupported(reason:&str)->Diagnostic {Diagnostic::new(Pos{line:1,col:1},"E_INDEX_UNSUPPORTED",reason)}
fn scalar(t:Type)->bool {matches!(t,Type::Int|Type::Bool)}
fn hex(s:&str)->String {let mut out=String::new();for b in s.bytes(){write!(out,"{b:02x}").unwrap();}out}
fn quote(s:&str)->String {
    let mut out=String::from("\"");
    for c in s.chars(){match c {
        '"'=>out.push_str("\\\""),'\\'=>out.push_str("\\\\"),
        c if c<'\u{20}'=>{write!(out,"\\u{:04x}",c as u32).unwrap();},
        c=>out.push(c),
    }}
    out.push('"');out
}
#[derive(Default)]
struct Facts {nodes:Vec<String>,edges:Vec<String>}
impl Facts {
    fn budget(&self)->R<()> {
        if self.nodes.len()+self.edges.len()>30000{Err(unsupported("fact budget"))}else{Ok(())}
    }
    fn node(&mut self,id:&str,kind:&str,name:&str,evidence:&str)->R<()> {
        self.nodes.push(format!("{{\"id\":{},\"kind\":{},\"name\":{},\"evidence\":{}}}",quote(id),quote(kind),quote(name),quote(evidence)));
        self.budget()
    }
    fn edge(&mut self,source:&str,target:&str,kind:&str,certainty:&str,site:&str)->R<()> {
        self.edges.push(format!("{{\"source\":{},\"target\":{},\"kind\":{},\"certainty\":{},\"evidence\":{}}}",quote(source),quote(target),quote(kind),quote(certainty),quote(site)));
        self.budget()
    }
}
fn expr(e:&TE,site:&str,root:&str,env:&BTreeMap<u32,(String,String)>,funcs:&[(String,usize)],facts:&mut Facts,depth:usize)->R<String> {
    if depth>64 || !scalar(e.ty) {return Err(unsupported("expression profile"));}
    match &e.e {
        TExpr::I64(_)|TExpr::Bool(_)=>facts.node(site,"literal","literal",site)?,
        TExpr::Local(slot)=>{
            let (id,name)=env.get(slot).ok_or_else(||unsupported("unknown typed slot"))?;
            facts.node(site,"read",name,site)?;
            facts.edge(site,id,"READS","EXACT",site)?;
            facts.edge(site,id,"DERIVED_FROM","EXACT",site)?;
        }
        TExpr::Bin(_,l,r)=>{
            facts.node(site,"expression","binary",site)?;
            let l=expr(l,&format!("{site}/left"),root,env,funcs,facts,depth+1)?;
            let r=expr(r,&format!("{site}/right"),root,env,funcs,facts,depth+1)?;
            facts.edge(site,&l,"DERIVED_FROM","MAY",site)?;
            facts.edge(site,&r,"DERIVED_FROM","MAY",site)?;
        }
        TExpr::Call(index,args)=>{
            let (target,arity)=funcs.get(*index as usize).ok_or_else(||unsupported("unknown checked callee"))?;
            if args.len()!=*arity{return Err(unsupported("call arity"));}
            facts.node(site,"call","direct",site)?;
            facts.edge(root,target,"CALLS","MAY",site)?;
            facts.edge(site,&format!("{target}/return"),"DERIVED_FROM","MAY",site)?;
            for (i,arg) in args.iter().enumerate(){
                let value=expr(arg,&format!("{site}/arg/{i}"),root,env,funcs,facts,depth+1)?;
                facts.edge(site,&value,"DERIVED_FROM","MAY",site)?;
                facts.edge(&format!("{target}/param/{i}"),&value,"PASSED_AS","MAY",site)?;
            }
        }
        _=>return Err(unsupported("unsupported typed expression")),
    }
    Ok(site.to_owned())
}
/// Returns one JSON Unit, not a complete delta. Workspace/target/compiler
/// identity belongs to the caller's configuration fingerprint.
pub fn emit(source:&str,key:&str)->R<String>{
    if source.len()>crate::SOURCE_CAP || key.trim().is_empty() || key.encode_utf16().count()>512 || key.contains('\0'){
        return Err(unsupported("source or unit key limit"));
    }
    let parsed=crate::parser::Parser::new(crate::lexer::lex(source)?).parse_program()?;
    if !parsed.classes.is_empty()||!parsed.enums.is_empty()||!parsed.actors.is_empty()||
        parsed.actor_interface.is_some()||!parsed.type_names.is_empty()||!parsed.array_types.is_empty(){
        return Err(unsupported("closed scalar root functions required"));
    }
    let mut names=BTreeSet::new();
    for f in &parsed.funcs{
        if !names.insert(f.name.as_str())||f.is_generator||f.is_suspending||f.declared_effects.is_some()||
            !scalar(f.ret)||f.params.iter().any(|p|!scalar(p.ty)||p.mutable||p.omittable||p.none_default.is_some()||p.omission_default.is_some()){
            return Err(unsupported("unsupported declaration profile"));
        }
        if f.body.iter().any(|s|!matches!(s,Stmt::Bind{..}|Stmt::Return(Some(_),_))){
            return Err(unsupported("straight-line bindings and returns only"));
        }
    }
    let typed=check::check(&parsed)?;
    if typed.funcs.len()!=parsed.funcs.len()||typed.heap||typed.strings||typed.guest_eh||
        typed.raise_tag||typed.catch_depth||typed.task_main||!typed.imports.is_empty()||
        !typed.actors.is_empty()||!typed.tasks.is_empty()||!typed.generators.is_empty()||!typed.globals.is_empty(){
        return Err(unsupported("unexpected typed program profile"));
    }
    let unit=format!("unit:{}",hex(key));
    let funcs:Vec<_>=typed.funcs.iter().map(|f|(format!("{unit}/fn/{}",hex(&f.name)),f.params.len())).collect();
    let mut facts=Facts::default();
    for (i,(f,source_fn)) in typed.funcs.iter().zip(&parsed.funcs).enumerate(){
        if f.name!=source_fn.name||f.params.len()!=source_fn.params.len()||
            f.ret!=source_fn.ret||f.body.len()!=source_fn.body.len()||
            f.locals.iter().any(|&t|!scalar(t)){
            return Err(unsupported("typed/source shape mismatch"));
        }
        let root=&funcs[i].0;
        facts.node(root,"function",&f.name,&format!("{root}/checked-declaration"))?;
        facts.node(&format!("{root}/return"),"return",&f.name,&format!("{root}/checked-return"))?;
        let mut env=BTreeMap::new();
        for (j,p) in source_fn.params.iter().enumerate(){
            let id=format!("{root}/param/{j}");
            if f.params[j]!=p.ty{return Err(unsupported("parameter type mismatch"));}
            facts.node(&id,"parameter",&p.name,&id)?;
            env.insert(j as u32,(id,p.name.clone()));
        }
        let mut returned=false;
        for (j,(stmt,source_stmt)) in f.body.iter().zip(&source_fn.body).enumerate(){
            if returned{return Err(unsupported("statement after return"));}
            let site=format!("{root}/stmt/{j}");
            match (stmt,source_stmt){
                (TStmt::Set(slot,v),Stmt::Bind{name,..})=>{
                    if env.contains_key(slot)||(*slot as usize)<f.params.len()||(*slot as usize)>=f.params.len()+f.locals.len(){
                        return Err(unsupported("unexpected typed binding slot"));
                    }
                    let id=expr(v,&format!("{site}/init"),root,&env,&funcs,&mut facts,0)?;
                    facts.node(&site,"binding",name,&site)?;
                    facts.edge(&site,&id,"DERIVED_FROM","EXACT",&site)?;
                    env.insert(*slot,(site,name.clone()));
                }
                (TStmt::Return(Some(v)),Stmt::Return(Some(_),_))=>{
                    let id=expr(v,&format!("{site}/value"),root,&env,&funcs,&mut facts,0)?;
                    facts.edge(&format!("{root}/return"),&id,"DERIVED_FROM","EXACT",&site)?;
                    returned=true;
                }
                _=>return Err(unsupported("lowered statement shape")),
            }
        }
        if !returned{return Err(unsupported("missing return"));}
    }
    let fingerprint=crate::sha256::hex_digest(format!("rust-checked-scalar-v0\0{source}").as_bytes());
    Ok(format!("{{\"id\":{},\"fingerprint\":{},\"dependencies\":[],\"nodes\":[{}],\"edges\":[{}]}}",
        quote(&unit),quote(&fingerprint),facts.nodes.join(","),facts.edges.join(",")))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn checked_direct_calls_and_binding_lineage(){
        let source="fnc identity(int input) -> int { return input; } pub fnc main() -> int { let int raw = 42; let int renamed = identity(raw); return renamed; }";
        let facts=emit(source,"main.atto").unwrap();
        assert_eq!(facts,emit(source,"main.atto").unwrap());
        assert!(facts.contains("\"kind\":\"CALLS\""));
        assert!(facts.contains("\"kind\":\"DERIVED_FROM\""));
        assert!(facts.contains("\"name\":\"renamed\""));
        assert!(facts.contains("unit:6d61696e2e6174746f/fn/6d61696e"));
    }
    #[test] fn invalid_or_unmodeled_programs_are_rejected(){
        assert!(emit("pub fnc main() -> int { return missing; }","main.atto").is_err());
        assert!(emit("pub fnc main() -> int { if true { return 1; } return 2; }","main.atto").is_err());
    }
}
