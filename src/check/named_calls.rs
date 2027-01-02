//! Resolve labels only after forward declarations are known. Private argument
//! markers cannot be spelled by source and never reach executable IR.
use super::task_desugar::{map_child_exprs, map_stmt_exprs, nested_bodies_mut};
use super::R;
use crate::ast::*;
use crate::diag::Diagnostic;
use std::collections::BTreeMap;

pub(crate) const LABEL: &str = "\0named:";
type Signatures = BTreeMap<String, Vec<Vec<Param>>>;
type Keys = BTreeMap<String, String>;

pub(crate) fn lower(p: &mut Program) -> R<()> {
    let mut signatures = Signatures::new();
    for f in &p.funcs {
        signatures.entry(f.name.clone()).or_default().push(f.params.clone());
    }
    for f in &mut p.funcs {
        block(&mut f.body, &signatures, Keys::new())?;
    }
    for class in &mut p.classes {
        if let Some(c) = &mut class.ctor {
            block(&mut c.body, &signatures, Keys::new())?;
        }
        for m in &mut class.methods {
            block(&mut m.body, &signatures, Keys::new())?;
        }
    }
    Ok(())
}

fn block(body: &mut [Stmt], sigs: &Signatures, mut keys: Keys) -> R<()> {
    for stmt in body {
        let mut status = Ok(());
        map_stmt_exprs(stmt, &mut |e| {
            if status.is_ok() {
                status = resolve(e, sigs, &keys)
            }
        });
        status?;
        for child in nested_bodies_mut(stmt) {
            block(child, sigs, keys.clone())?;
        }
        if let Stmt::Bind { kind, name, init, .. } = stmt {
            keys.remove(name);
            if let (BindKind::Val | BindKind::Const, ExprKind::New(class, args)) = (*kind, &init.kind) {
                if class == crate::pair_value::ANY {
                    if let Some(Expr {
                        kind: ExprKind::Str(key), ..
                    }) = args.first()
                    {
                        keys.insert(name.clone(), key.clone());
                    }
                }
            }
        }
    }
    Ok(())
}

fn marker(e: &Expr) -> Option<&str> {
    if let ExprKind::Call(name, _) = &e.kind {
        name.strip_prefix(LABEL)
    } else {
        None
    }
}

fn resolve(e: &mut Expr, sigs: &Signatures, keys: &Keys) -> R<()> {
    let mut status = Ok(());
    map_child_exprs(e, &mut |child| {
        if status.is_ok() {
            status = resolve(child, sigs, keys)
        }
    });
    status?;
    let ExprKind::Call(name, args) = &mut e.kind else { return Ok(()) };
    if !args.iter().any(|arg| marker(arg).is_some()) {
        return Ok(());
    }
    let pos = e.pos;
    let candidates = sigs
        .get(name)
        .ok_or_else(|| Diagnostic::new(pos, "E_NAME", format!("unknown named call target '{name}'")))?;
    let params = candidates
        .iter()
        .find(|p| p.len() == args.len())
        .or_else(|| (candidates.len() == 1).then(|| &candidates[0]))
        .ok_or_else(|| Diagnostic::new(pos, "E_ARITY", "no matching named call arity"))?;
    let mut supplied = vec![false; params.len()];
    let mut bindings = Vec::new();
    let mut named = false;
    for (index, arg) in std::mem::take(args).into_iter().enumerate() {
        let (slot, value) = if let Some(label) = marker(&arg) {
            named = true;
            let pair = label.strip_prefix(':').and_then(|n| keys.get(n));
            let key = pair.map(String::as_str).unwrap_or_else(|| label.trim_start_matches(':'));
            let slot = params
                .iter()
                .position(|p| p.name == key)
                .ok_or_else(|| Diagnostic::new(arg.pos, "E_NAME", format!("unknown argument '{key}'")))?;
            let ExprKind::Call(_, mut values) = arg.kind else { unreachable!() };
            let value = values.remove(0);
            (
                slot,
                if pair.is_some() {
                    Expr {
                        pos: arg.pos,
                        kind: ExprKind::Member(Box::new(value), "value".into()),
                    }
                } else {
                    value
                },
            )
        } else {
            if named || index >= params.len() {
                return Err(Diagnostic::new(arg.pos, "E_ARITY", "unexpected positional argument"));
            }
            (index, arg)
        };
        if supplied[slot] {
            return Err(Diagnostic::new(
                value.pos,
                "E_DUPLICATE",
                format!("duplicate argument '{}'", params[slot].name),
            ));
        }
        supplied[slot] = true;
        bindings.push((slot, value));
    }
    let reordered = bindings.windows(2).any(|w| w[0].0 > w[1].0);
    let mut steps = Vec::new();
    if reordered {
        for (slot, value) in &mut bindings {
            let name = format!("$named_{}_{}_{}", pos.line, pos.col, slot);
            let pos = value.pos;
            let init = std::mem::replace(
                value,
                Expr {
                    pos,
                    kind: ExprKind::Var(name.clone()),
                },
            );
            steps.push(Stmt::Bind {
                kind: BindKind::Val,
                name,
                ty: None,
                init,
                pos,
            });
        }
    }
    for (i, p) in params.iter().enumerate() {
        if !supplied[i] {
            if !p.omittable {
                return Err(Diagnostic::new(pos, "E_ARITY", format!("missing argument '{}'", p.name)));
            }
            bindings.push((
                i,
                Expr {
                    pos,
                    kind: ExprKind::Var("omit".into()),
                },
            ));
        }
    }
    bindings.sort_by_key(|b| b.0);
    args.extend(bindings.into_iter().map(|(_, value)| value));
    if reordered {
        let tail = Expr {
            pos,
            kind: ExprKind::Call(name.clone(), std::mem::take(args)),
        };
        e.kind = ExprKind::Sequence(steps, Box::new(tail));
    }
    Ok(())
}
