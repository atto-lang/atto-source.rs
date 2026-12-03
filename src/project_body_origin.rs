//! Verify a bounded direct scalar AST before attributing a body-check error.
//! This is an explicit structural comparison, not a line-number heuristic.
//! All unsupported or rewritten constructs return false.
use crate::ast::{Expr, ExprKind, Func, Stmt, Type};
use crate::diag::{Diagnostic, Pos};
use std::{collections::BTreeMap, path::PathBuf};

pub(crate) type Bodies = BTreeMap<String, (PathBuf, Func)>;

fn scalar(t: Type) -> bool {
    matches!(t, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Void)
}

fn expr(a: &Expr, b: &Expr, sites: &mut Vec<Pos>, fuel: &mut usize) -> bool {
    if *fuel == 0 || a.pos != b.pos { return false; }
    *fuel -= 1;
    sites.push(a.pos);
    match (&a.kind, &b.kind) {
        (ExprKind::Int(a), ExprKind::Int(b)) => a == b,
        (ExprKind::Bool(a), ExprKind::Bool(b)) => a == b,
        (ExprKind::Float(a), ExprKind::Float(b)) => a == b,
        (ExprKind::Str(a), ExprKind::Str(b)) => a == b,
        (ExprKind::Var(a), ExprKind::Var(b)) => a == b,
        (ExprKind::Unary(op, a), ExprKind::Unary(oq, b)) =>
            op == oq && expr(a, b, sites, fuel),
        (ExprKind::Binary(op, a, b), ExprKind::Binary(oq, c, d)) =>
            op == oq && expr(a, c, sites, fuel) && expr(b, d, sites, fuel),
        _ => false,
    }
}

fn stmt(a: &Stmt, b: &Stmt, sites: &mut Vec<Pos>, fuel: &mut usize) -> bool {
    if *fuel == 0 { return false; }
    *fuel -= 1;
    match (a,b) {
        (Stmt::Bind{kind:k,name:n,ty:t,init:x,pos:p},
         Stmt::Bind{kind:l,name:m,ty:u,init:y,pos:q}) => {
            sites.push(*p);
            p == q && k == l && n == m && t == u && t.is_none_or(scalar)
                && expr(x,y,sites,fuel)
        }
        (Stmt::Assign{name:n,value:x,pos:p}, Stmt::Assign{name:m,value:y,pos:q}) => {
            sites.push(*p);
            p == q && n == m && expr(x,y,sites,fuel)
        }
        (Stmt::Return(Some(x),p),Stmt::Return(Some(y),q)) => {
            sites.push(*p);
            p == q && expr(x,y,sites,fuel)
        }
        (Stmt::Return(None,p),Stmt::Return(None,q)) => {
            sites.push(*p);
            p == q
        }
        (Stmt::Expr(x),Stmt::Expr(y)) => expr(x,y,sites,fuel),
        _ => false,
    }
}

/// Only direct scalar functions whose complete body and signature survive
/// lowering unchanged are admitted. The linker owns the symbol-to-file map.
/// Global signature errors, generated expressions, calls, nominal types and
/// control-flow rewrites deliberately remain outside this profile.
pub(crate) fn proves_body_error(original: &Func, checked: &Func, d: &Diagnostic) -> bool {
    if !matches!(d.code, "E_TYPE" | "E_UNBOUND" | "E_IMMUTABLE" | "E_DUPLICATE" | "E_RETURN")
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
    if !original.body.iter().zip(&checked.body).all(|(a,b)| stmt(a,b,&mut sites,&mut fuel)) {
        return false;
    }
    sites.contains(&d.pos)
}
