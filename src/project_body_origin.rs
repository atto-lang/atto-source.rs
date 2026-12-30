//! Verify a bounded direct scalar AST before attributing a body-check error.
//! This is an explicit structural comparison, not a line-number heuristic.
//! All unsupported or rewritten constructs return false.
use crate::ast::{Expr, ExprKind, Func, Stmt, Type};
use crate::diag::{Diagnostic, Pos};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

#[derive(Default)]
pub(crate) struct CallBindings {
    pub direct: BTreeMap<String, String>,
    pub qualified: BTreeMap<(String, String), String>,
}
pub(crate) type Bodies = BTreeMap<String, (PathBuf, Func, Arc<CallBindings>)>;

fn scalar(t: Type) -> bool {
    matches!(t, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Void)
}

const MAX_DEPTH: usize = 64;

fn expr(a: &Expr, b: &Expr, sites: &mut Vec<Pos>, fuel: &mut usize, depth: usize, calls: &CallBindings) -> bool {
    if depth >= MAX_DEPTH || *fuel == 0 { return false; }
    *fuel -= 1;
    // The original parser places a qualified call at the dot; module lowering
    // places its canonical direct call at the receiver. Verify that precise
    // conversion against the linker's authoritative namespace binding.
    if let (ExprKind::MethodCall(receiver, member, args), ExprKind::Call(target, actual)) = (&a.kind, &b.kind) {
        if let ExprKind::Var(alias) = &receiver.kind {
            if receiver.pos == b.pos && calls.qualified.get(&(alias.clone(),member.clone())) == Some(target)
                && args.len() == actual.len() {
                sites.push(receiver.pos);
                sites.push(a.pos);
                return args.iter().zip(actual).all(|(a,b)| expr(a,b,sites,fuel,depth+1,calls));
            }
        }
        return false;
    }
    if a.pos != b.pos { return false; }
    sites.push(a.pos);
    match (&a.kind, &b.kind) {
        (ExprKind::Int(a), ExprKind::Int(b)) => a == b,
        (ExprKind::Bool(a), ExprKind::Bool(b)) => a == b,
        (ExprKind::Float(a), ExprKind::Float(b)) => a == b,
        (ExprKind::Str(a), ExprKind::Str(b)) => a == b,
        (ExprKind::Var(a), ExprKind::Var(b)) => a == b,
        (ExprKind::Call(name,args), ExprKind::Call(target,actual)) =>
            calls.direct.get(name) == Some(target) && args.len() == actual.len()
                && args.iter().zip(actual).all(|(a,b)| expr(a,b,sites,fuel,depth+1,calls)),
        (ExprKind::Unary(op, a), ExprKind::Unary(oq, b)) =>
            op == oq && expr(a, b, sites, fuel,depth+1,calls),
        (ExprKind::Binary(op, a, b), ExprKind::Binary(oq, c, d)) =>
            op == oq && expr(a, c, sites, fuel,depth+1,calls) && expr(b, d, sites, fuel,depth+1,calls),
        (ExprKind::LogicalJoin(a,b,c), ExprKind::LogicalJoin(d,e,f)) |
        (ExprKind::Ternary(a,b,c), ExprKind::Ternary(d,e,f)) =>
            expr(a,d,sites,fuel,depth+1,calls) && expr(b,e,sites,fuel,depth+1,calls) && expr(c,f,sites,fuel,depth+1,calls),
        (ExprKind::Ascribe(a,t,k), ExprKind::Ascribe(b,u,l)) =>
            t == u && scalar(*t) && k == l && expr(a,b,sites,fuel,depth+1,calls),
        _ => false,
    }
}

fn block(a: &[Stmt], b: &[Stmt], sites: &mut Vec<Pos>, fuel: &mut usize, depth: usize, calls: &CallBindings) -> bool {
    depth < MAX_DEPTH && a.len() == b.len()
        && a.iter().zip(b).all(|(a,b)| stmt(a,b,sites,fuel,depth+1,calls))
}

fn stmt(a: &Stmt, b: &Stmt, sites: &mut Vec<Pos>, fuel: &mut usize, depth: usize, calls: &CallBindings) -> bool {
    if depth >= MAX_DEPTH || *fuel == 0 { return false; }
    *fuel -= 1;
    match (a,b) {
        (Stmt::Bind{kind:k,name:n,ty:t,init:x,pos:p},
         Stmt::Bind{kind:l,name:m,ty:u,init:y,pos:q}) => {
            sites.push(*p);
            p == q && k == l && n == m && t == u && t.is_none_or(scalar)
                && expr(x,y,sites,fuel,depth+1,calls)
        }
        (Stmt::Assign{name:n,value:x,pos:p}, Stmt::Assign{name:m,value:y,pos:q}) => {
            sites.push(*p);
            p == q && n == m && expr(x,y,sites,fuel,depth+1,calls)
        }
        (Stmt::Return(Some(x),p),Stmt::Return(Some(y),q)) => {
            sites.push(*p);
            p == q && expr(x,y,sites,fuel,depth+1,calls)
        }
        (Stmt::Return(None,p),Stmt::Return(None,q)) => {
            sites.push(*p);
            p == q
        }
        (Stmt::Expr(x),Stmt::Expr(y)) => expr(x,y,sites,fuel,depth+1,calls),
        (Stmt::If{arms:a,otherwise:b,pos:p},Stmt::If{arms:c,otherwise:d,pos:q}) => {
            sites.push(*p);
            p == q && a.len() == c.len() && a.iter().zip(c).all(|((x,y),(z,w))|
                expr(x,z,sites,fuel,depth+1,calls) && block(y,w,sites,fuel,depth+1,calls))
                && match (b,d) {
                    (Some(a),Some(b)) => block(a,b,sites,fuel,depth+1,calls),
                    (None,None) => true,
                    _ => false,
                }
        }
        (Stmt::While{cond:a,body:b,pos:p},Stmt::While{cond:c,body:d,pos:q}) => {
            sites.push(*p);
            p == q && expr(a,c,sites,fuel,depth+1,calls) && block(b,d,sites,fuel,depth+1,calls)
        }
        (Stmt::Loop{body:a,pos:p},Stmt::Loop{body:b,pos:q}) => {
            sites.push(*p);
            p == q && block(a,b,sites,fuel,depth+1,calls)
        }
        (Stmt::Block(a),Stmt::Block(b)) => block(a,b,sites,fuel,depth+1,calls),
        (Stmt::Break(p),Stmt::Break(q)) | (Stmt::Continue(p),Stmt::Continue(q)) => {
            sites.push(*p);
            p == q
        }
        _ => false,
    }
}

/// Only direct scalar functions whose complete body and signature survive
/// lowering unchanged are admitted. The linker owns the symbol-to-file map.
/// Global signature errors, generated expressions, unverified calls, nominal types and
/// non-identical control-flow rewrites deliberately remain outside this profile.
pub(crate) fn proves_body_error(original: &Func, checked: &Func, d: &Diagnostic, calls: &CallBindings) -> bool {
    if !matches!(d.code, "E_TYPE" | "E_UNBOUND" | "E_IMMUTABLE" | "E_DUPLICATE" | "E_RETURN" | "E_ARITY")
        || original.pos != checked.pos || original.is_generator || checked.is_generator
        || original.is_suspending || checked.is_suspending
        || original.is_pure != checked.is_pure
        || original.declared_effects != checked.declared_effects
        || original.ret != checked.ret || !scalar(original.ret)
        || original.params.len() != checked.params.len()
        || original.body.len() != checked.body.len() { return false; }
    if !original.params.iter().zip(&checked.params).all(|(a,b)|
        a.name == b.name && a.pos == b.pos && a.ty == b.ty && scalar(a.ty)
        && a.mutable == b.mutable && !a.omittable && !b.omittable
        && a.none_default.is_none() && b.none_default.is_none()
        && a.omission_default.is_none() && b.omission_default.is_none()) { return false; }
    let mut fuel = 32768;
    let mut sites = vec![original.pos];
    if !block(&original.body, &checked.body, &mut sites, &mut fuel, 0, calls) {
        return false;
    }
    sites.contains(&d.pos)
}
