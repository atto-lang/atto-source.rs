//! Conservative full-domain admission for the validated single-function i32 profile.
//! All intermediate ranges are exact mathematical i64 bounds on i32 operands.
//! No unchecked emission, effect certificate or relational completeness claim.
use crate::{frontend::{Compare, Condition, Expr}, mir::GuardedI32Module};
use std::collections::HashMap;
const MIN: i64 = i32::MIN as i64;
const MAX: i64 = i32::MAX as i64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range { lo: i64, hi: i64 }
type Env = HashMap<String, Range>;
type Path = Option<Env>;
fn denied() -> String { "E_CHECKED_I32_UNPROVEN: arithmetic may overflow in admitted domain".into() }
impl Range {
    fn checked(lo: i64, hi: i64) -> Result<Self, String> {
        if lo < MIN || hi > MAX || lo > hi { Err(denied()) } else { Ok(Self {lo,hi}) }
    }
    fn singleton(self) -> Option<i64> { (self.lo == self.hi).then_some(self.lo) }
    fn hull(self, b: Self) -> Self { Self {lo:self.lo.min(b.lo),hi:self.hi.max(b.hi)} }
}
fn range(e: &Expr, env: &Env) -> Result<Range,String> {
    match e {
        Expr::Integer(x) => Range::checked(*x,*x),
        Expr::Name(n) => env.get(n).copied().ok_or_else(|| "unvalidated i32 name".into()),
        Expr::Call{..} => Err("guarded i32 calls unsupported".into()),
        Expr::Negate(x) => { let a=range(x,env)?; Range::checked(-a.hi,-a.lo) }
        Expr::Add(x,y) => { let a=range(x,env)?; let b=range(y,env)?; Range::checked(a.lo+b.lo,a.hi+b.hi) }
        Expr::Subtract(x,y) => { let a=range(x,env)?; let b=range(y,env)?; Range::checked(a.lo-b.hi,a.hi-b.lo) }
        Expr::Multiply(x,y) => {
            let a=range(x,env)?; let b=range(y,env)?;
            let p=[a.lo*b.lo,a.lo*b.hi,a.hi*b.lo,a.hi*b.hi];
            Range::checked(*p.iter().min().unwrap(),*p.iter().max().unwrap())
        }
    }
}
fn flip(op: Compare) -> Compare {
    match op { Compare::Lt=>Compare::Ge, Compare::Le=>Compare::Gt, Compare::Gt=>Compare::Le,
        Compare::Ge=>Compare::Lt, Compare::Eq=>Compare::Ne, Compare::Ne=>Compare::Eq }
}
fn reverse(op: Compare) -> Compare {
    match op { Compare::Lt=>Compare::Gt, Compare::Le=>Compare::Ge, Compare::Gt=>Compare::Lt,
        Compare::Ge=>Compare::Le, Compare::Eq=>Compare::Eq, Compare::Ne=>Compare::Ne }
}
fn restrict(mut env: Env, name: &str, op: Compare, k: i64) -> Path {
    let r=env.get_mut(name)?;
    match op {
        Compare::Lt=>r.hi=r.hi.min(k-1),
        Compare::Le=>r.hi=r.hi.min(k),
        Compare::Gt=>r.lo=r.lo.max(k+1),
        Compare::Ge=>r.lo=r.lo.max(k),
        Compare::Eq=>{r.lo=r.lo.max(k);r.hi=r.hi.min(k);}
        // A single interval cannot represent an interior hole. Retain it.
        Compare::Ne=>{if r.lo==k {r.lo+=1;} else if r.hi==k {r.hi-=1;}}
    }
    if r.lo>r.hi {None} else {Some(env)}
}
fn possible(a:Range, op:Compare, b:Range) -> bool {
    match op {
        Compare::Lt=>a.lo<b.hi, Compare::Le=>a.lo<=b.hi,
        Compare::Gt=>a.hi>b.lo, Compare::Ge=>a.hi>=b.lo,
        Compare::Eq=>a.lo<=b.hi&&b.lo<=a.hi,
        Compare::Ne=>!(a.singleton().is_some()&&a.singleton()==b.singleton()),
    }
}
fn atomic(env:&Env,a:&Expr,op:Compare,b:&Expr,ar:Range,br:Range) -> Path {
    if !possible(ar,op,br) {return None;}
    if let (Expr::Name(n),Some(k))=(a,br.singleton()) {
        return restrict(env.clone(),n,op,k);
    }
    if let (Some(k),Expr::Name(n))=(ar.singleton(),b) {
        return restrict(env.clone(),n,reverse(op),k);
    }
    Some(env.clone())
}
fn join(a:Path,b:Path) -> Path {
    match (a,b) {
        (None,p)|(p,None)=>p,
        (Some(mut a),Some(b))=>{
            // Both environments originate at the same immutable lexical scope.
            for (n,r) in &mut a { *r=r.hull(b[n]); }
            Some(a)
        }
    }
}
fn condition(c:&Condition,env:Path) -> Result<(Path,Path),String> {
    let Some(env)=env else {return Ok((None,None));};
    match c {
        Condition::Compare(op,a,b)=>{
            let ar=range(a,&env)?;let br=range(b,&env)?;
            Ok((atomic(&env,a,*op,b,ar,br),atomic(&env,a,flip(*op),b,ar,br)))
        }
        Condition::And(a,b)=>{
            let (at,af)=condition(a,Some(env))?;
            let (bt,bf)=condition(b,at)?;
            Ok((bt,join(af,bf)))
        }
        Condition::Or(a,b)=>{
            let (at,af)=condition(a,Some(env))?;
            let (bt,bf)=condition(b,af)?;
            Ok((join(at,bt),bf))
        }
    }
}
pub(crate) fn admit(module:&GuardedI32Module)->Result<(),String> {
    let f=&module.inner().functions[0];
    let mut env=Env::new();
    env.insert(f.params[0].clone(),Range{lo:MIN,hi:MAX});
    // Strict eager locals are checked even when their values are unused.
    for (name,e) in &f.locals {
        let r=range(e,&env)?;
        env.insert(name.clone(),r);
    }
    if let Some(g)=module.guard() {
        let (yes,no)=condition(&g.condition,Some(env))?;
        if let Some(e)=yes {range(&g.yes,&e)?;}
        if let Some(e)=no {range(&f.return_value,&e)?;}
    } else {range(&f.return_value,&env)?;}
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_width_endpoint_refinement() {
        let env=Env::from([("x".into(),Range{lo:MIN,hi:MAX})]);
        assert!(restrict(env.clone(),"x",Compare::Lt,MIN).is_none());
        assert!(restrict(env.clone(),"x",Compare::Gt,MAX).is_none());
        assert_eq!(restrict(env.clone(),"x",Compare::Ne,MIN).unwrap()["x"].lo,MIN+1);
        assert_eq!(restrict(env.clone(),"x",Compare::Ne,MAX).unwrap()["x"].hi,MAX-1);
        assert_eq!(restrict(env,"x",Compare::Ne,0).unwrap()["x"],Range{lo:MIN,hi:MAX});
    }
    #[test]
    fn finite_atomic_refinement_contains_every_feasible_point() {
        let mut count=0;
        for lo in -4..=4 {for hi in lo..=4 {for k in -5..=5 {
            for op in [Compare::Lt,Compare::Le,Compare::Gt,Compare::Ge,Compare::Eq,Compare::Ne] {
                let env=Env::from([("x".into(),Range{lo,hi})]);
                let result=restrict(env,"x",op,k);
                for x in lo..=hi {
                    let holds=match op {Compare::Lt=>x<k,Compare::Le=>x<=k,Compare::Gt=>x>k,Compare::Ge=>x>=k,Compare::Eq=>x==k,Compare::Ne=>x!=k};
                    if holds {let r=result.as_ref().unwrap()["x"];assert!(r.lo<=x&&x<=r.hi);}
                    count+=1;
                }
            }
        }}}
        assert_eq!(count,10890);
    }
}
