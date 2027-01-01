//! Erase one immutable callback parameter only when every call site supplies
//! a statically known scalar function. No callable crosses the guest ABI.
//! Unknown forms fall back to ordinary checking (unsupported callable type).
use super::callable_ir::CallableSignature;
use crate::ast::*;
use std::collections::{BTreeMap, BTreeSet};

// Bound code growth independently of the source declaration limit.
const MAX_TARGETS: usize = 8;

fn plain(name: &str) -> bool {
    name != "_" && !super::reserved_top_level_function_name(name) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn specialize(p: &Program) -> Option<Program> {
    let (index, consumer) = p
        .funcs
        .iter()
        .enumerate()
        .find(|(_, f)| f.params.iter().any(|a| matches!(a.ty, Type::Callable(_))))?;
    if !p.classes.is_empty()
        || !p.actors.is_empty()
        || !p.enums.is_empty()
        || !p.contracts.is_empty()
        || p.actor_interface.is_some()
        || !p.newtypes.is_empty()
        || consumer.name == "main"
    {
        return None;
    }
    let slot = consumer.params.iter().position(|a| matches!(a.ty, Type::Callable(_)))?;
    let cb = &consumer.params[slot];
    let signature = CallableSignature::from_source_type(cb.ty, &p.type_names, cb.pos).ok()?;
    let mut names = BTreeSet::new();
    for f in &p.funcs {
        if !plain(&f.name)
            || !names.insert(f.name.as_str())
            || f.is_generator
            || f.is_suspending
            || f.declared_effects.is_some()
            || f.ret != Type::Int
        {
            return None;
        }
    }
    let mut targets = BTreeSet::new();
    let mut invoked = false;
    for (i, f) in p.funcs.iter().enumerate() {
        let mut params = BTreeSet::new();
        for (j, a) in f.params.iter().enumerate() {
            if a.mutable
                || a.omittable
                || a.none_default.is_some()
                || a.omission_default.is_some()
                || !plain(&a.name)
                || names.contains(a.name.as_str())
                || !params.insert(&a.name)
                || ((i, j) != (index, slot) && a.ty != Type::Int)
            {
                return None;
            }
        }
        let [Stmt::Return(Some(expr), _)] = f.body.as_slice() else {
            return None;
        };
        inspect(expr, 0, &mut |name, args| {
            if name == consumer.name {
                if i == index || args.len() != consumer.params.len() {
                    return None;
                }
                let ExprKind::Var(n) = &args[slot].kind else { return None };
                targets.insert(n.as_str());
                if targets.len() > MAX_TARGETS {
                    return None;
                }
            } else if i == index && name == cb.name {
                invoked = true;
            } else if !names.contains(name) {
                return None;
            }
            Some(())
        })?;
    }
    if !invoked || targets.is_empty() || p.funcs.len() + targets.len() - 1 > crate::parser::MAX_FUNCS {
        return None;
    }
    let mut bindings = BTreeMap::new();
    for (ordinal, name) in targets.into_iter().enumerate() {
        let callee = p.funcs.iter().find(|f| f.name == name)?;
        if name == "main"
            || name == consumer.name
            || callee.ret != signature.result
            || !callee.params.iter().map(|a| a.ty).eq(signature.params.iter().copied())
        {
            return None;
        }
        // Source identifiers cannot contain '$'. Keep the original name for
        // the first binding and generate private names only for extra targets.
        let label = if ordinal == 0 {
            consumer.name.clone()
        } else {
            format!("$atto_callback_{ordinal}")
        };
        bindings.insert(name, label);
    }

    let mut result = p.clone();
    for (i, f) in result.funcs.iter_mut().enumerate() {
        if i == index {
            continue;
        }
        let [Stmt::Return(Some(expr), _)] = f.body.as_mut_slice() else {
            return None;
        };
        visit_calls(expr, &mut |name, args| {
            if name == &consumer.name {
                let ExprKind::Var(target) = &args.get(slot)?.kind else {
                    return None;
                };
                *name = bindings.get(target.as_str())?.clone();
                args.remove(slot);
            }
            Some(())
        })?;
    }
    for (ordinal, (target, label)) in bindings.into_iter().enumerate() {
        let mut specialized = consumer.clone();
        specialized.name = label;
        specialized.params.remove(slot);
        let [Stmt::Return(Some(expr), _)] = specialized.body.as_mut_slice() else {
            return None;
        };
        visit_calls(expr, &mut |name, _| {
            if name == &cb.name {
                *name = target.to_owned();
            }
            Some(())
        })?;
        if ordinal == 0 {
            result.funcs[index] = specialized;
        } else {
            result.funcs.push(specialized);
        }
    }
    Some(result)
}

// No bindings, effects, captured environments or escaping function references.
// Validate depth before cloning. Ordinary checking validates remaining operands.
fn inspect<'a>(e: &'a Expr, depth: usize, visit: &mut impl FnMut(&'a str, &'a [Expr]) -> Option<()>) -> Option<()> {
    if depth >= 64 {
        return None;
    }
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Var(_) => (),
        ExprKind::Unary(_, x) => inspect(x, depth + 1, visit)?,
        ExprKind::Binary(_, x, y) => {
            inspect(x, depth + 1, visit)?;
            inspect(y, depth + 1, visit)?;
        }
        ExprKind::Call(n, args) => {
            visit(n, args)?;
            for arg in args {
                inspect(arg, depth + 1, visit)?;
            }
        }
        _ => return None,
    }
    Some(())
}

// Only walk expressions already admitted by inspect.
fn visit_calls(e: &mut Expr, visit: &mut impl FnMut(&mut String, &mut Vec<Expr>) -> Option<()>) -> Option<()> {
    match &mut e.kind {
        ExprKind::Unary(_, x) => visit_calls(x, visit)?,
        ExprKind::Binary(_, x, y) => {
            visit_calls(x, visit)?;
            visit_calls(y, visit)?;
        }
        ExprKind::Call(n, args) => {
            visit(n, args)?;
            for arg in args {
                visit_calls(arg, visit)?;
            }
        }
        ExprKind::Int(_) | ExprKind::Var(_) => (),
        _ => return None,
    }
    Some(())
}
