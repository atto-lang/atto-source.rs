//! Typed static metadata reference; no parser, manifest, or runtime authority.
use std::collections::{HashMap, HashSet};
#[derive(Clone,Copy,Debug,PartialEq,Eq)] enum Scalar { Int, Bool }
#[derive(Clone,Copy,Debug,PartialEq,Eq)] enum Binding { Let, Val }
#[derive(Clone,Copy,Debug,PartialEq,Eq)] struct Identity<'a> { package: &'a str, ns: &'a str, actor: &'a str }
#[derive(Clone,Copy,Debug)] struct Req<'a> { name: &'a str, ty: Scalar, binding: Binding, borrowed: bool, generic: bool, mut_ref: bool }
#[derive(Clone,Copy,Debug)] struct Field<'a> { name: &'a str, ty: Scalar, binding: Binding, init: bool }
fn blank(s: &str) -> bool {
    s.chars().all(|c| matches!(c, '\u{0009}'..='\u{000d}' | '\u{001c}'..='\u{0020}' |
        '\u{1680}' | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200a}' |
        '\u{2028}' | '\u{2029}' | '\u{205f}' | '\u{3000}'))
}
fn verify(a: Identity<'_>, b: Identity<'_>, actor: bool, sealed: bool, rs: &[Req<'_>], ss: &[Field<'_>], ms: &[&str]) -> Option<Vec<String>> {
    if a != b || blank(a.package) || blank(a.ns) || blank(a.actor) || !actor || !sealed || rs.is_empty() { return None; }
    let mut methods = HashSet::new();
    for &m in ms { if blank(m) { return None; } methods.insert(m); }
    let mut storage = HashMap::new();
    for s in ss { if blank(s.name) || storage.insert(s.name,s).is_some() { return None; } }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for r in rs {
        if blank(r.name) || r.borrowed || r.generic || (r.binding == Binding::Let && r.mut_ref) ||
            !seen.insert(r.name) || methods.contains(r.name) { return None; }
        let s = storage.get(r.name)?;
        if !s.init || s.ty != r.ty || s.binding != r.binding { return None; }
        result.push(r.name.to_owned());
    }
    Some(result)
}
const OWNER: Identity<'static> = Identity { package: "pkg", ns: "billing", actor: "Worker" };
fn oracle(b: Identity<'_>, actor: bool, sealed: bool, rs: &[Req<'_>], ss: &[Field<'_>], ms: &[&str]) -> Option<Vec<String>> {
    if b != OWNER || !actor || !sealed || rs.is_empty() { return None; }
    if ss.iter().any(|s| ss.iter().filter(|t| t.name == s.name).count() != 1) { return None; }
    if rs.iter().any(|r| r.borrowed || r.generic || (r.binding == Binding::Let && r.mut_ref)
        || rs.iter().filter(|t| t.name == r.name).count() != 1 || ms.contains(&r.name)
        || ss.iter().filter(|s| s.name == r.name && s.ty == r.ty && s.binding == r.binding && s.init).count() != 1) { return None; }
    Some(rs.iter().map(|r| r.name.to_owned()).collect())
}
fn sequences<T: Copy>(alphabet: &[T], depth: usize) -> Vec<Vec<T>> {
    let mut all = vec![vec![]];
    if depth > 0 { for &x in alphabet { for mut tail in sequences(alphabet,depth-1) { tail.insert(0,x); all.push(tail); } } }
    all
}
fn main() {
    let mut reqs = Vec::new();
    let mut fields = Vec::new();
    for name in ["x","y"] { for ty in [Scalar::Int,Scalar::Bool] { for binding in [Binding::Let,Binding::Val] {
        reqs.push(Req{name,ty,binding,borrowed:false,generic:false,mut_ref:false});
        for init in [false,true] { fields.push(Field{name,ty,binding,init}); }
    } } }
    let mut cases = 0u64;
    let mut accepted = 0u64;
    let mut check = |a,actor,sealed,rs: &[Req<'_>],ss: &[Field<'_>],ms: &[&str]| {
        let actual = verify(OWNER,a,actor,sealed,rs,ss,ms);
        assert_eq!(actual,oracle(a,actor,sealed,rs,ss,ms));
        cases += 1; if actual.is_some() { accepted += 1; }
    };
    let schemas = sequences(&fields,2);
    for rs in sequences(&reqs,3) { for ss in &schemas { check(OWNER,true,true,&rs,ss,&[]); } }
    let x = Req{name:"x",ty:Scalar::Int,binding:Binding::Let,borrowed:false,generic:false,mut_ref:false};
    let y = Req{name:"y",ty:Scalar::Bool,binding:Binding::Val,..x};
    let good = [Field{name:"x",ty:x.ty,binding:x.binding,init:true},Field{name:"y",ty:y.ty,binding:y.binding,init:true}];
    for rs in [[x,y],[y,x],[x,x],[x,Req{borrowed:true,..y}],[x,Req{generic:true,..y}],[Req{mut_ref:true,..x},y]] {
        for ms in [&[][..],&["x"][..],&["y"][..]] { for actor in [true,false] { for sealed in [true,false] {
            for a in [OWNER,Identity{package:"foreign",..OWNER},Identity{ns:"foreign",..OWNER},Identity{actor:"Other",..OWNER}] {
                check(a,actor,sealed,&rs,&good,ms);
            }
        } } }
    }
    assert_eq!((cases,accepted),(159993,202));
    assert_eq!(verify(OWNER,OWNER,true,true,&[x,y],&good,&[]),Some(vec!["x".to_owned(),"y".to_owned()]));
    assert!(verify(OWNER,OWNER,true,true,&[x,y],&good[..1],&[]).is_none());
    assert!(verify(OWNER,OWNER,true,true,&[x],&good,&[" "]).is_none());
    let owned = { let name="q".repeat(100); verify(OWNER,OWNER,true,true,&[Req{name:&name,..x}],&[Field{name:&name,..good[0]}],&[]) };
    assert_eq!(owned,Some(vec!["q".repeat(100)]));
    for bad in [""," ","\t\r\n","\u{001c}","\u{1680}","\u{2028}","\u{3000}"] {
        let a=Identity{package:bad,..OWNER};
        assert!(verify(a,a,true,true,&[x],&good,&[]).is_none());
        assert!(verify(OWNER,OWNER,true,true,&[x],&[good[0],Field{name:bad,..good[1]}],&[]).is_none());
    }
    println!("SEALED_FIELD_RUST_BATCH cases={} accepted={} rejected={}",cases,accepted,cases-accepted);
}
