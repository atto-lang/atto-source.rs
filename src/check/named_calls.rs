//! Resolve labels only after forward declarations are known. Private argument
//! markers cannot be spelled by source and never reach executable IR.
use super::task_desugar::{map_child_exprs, map_stmt_exprs, nested_bodies_mut};
use super::R;
use crate::ast::*;
use crate::diag::Diagnostic;
use crate::parser::STRUCT_LABEL;
use std::collections::BTreeMap;

pub(crate) const LABEL: &str = "\0named:";
pub(super) const OMIT: &str = "\0named-omission";
type Signatures = BTreeMap<String, Vec<Vec<Param>>>;
#[derive(Default, Clone)]
struct Scope {
    pair_keys: BTreeMap<String, String>,
    owners: BTreeMap<String, String>,
}

impl Scope {
    fn new(params: &[Param], owner: Option<&str>, types: &[(String, crate::diag::Pos)]) -> Self {
        let mut scope = Self::default();
        if let Some(owner) = owner {
            scope.owners.insert("self".into(), owner.into());
        }
        for p in params {
            if let Type::Named(i) = p.ty {
                if let Some((name, _)) = types.get(i as usize) {
                    scope.owners.insert(p.name.clone(), name.clone());
                }
            }
        }
        scope
    }

    fn owner(&self, recv: &Expr) -> Option<&String> {
        match &recv.kind {
            ExprKind::Var(name) => self.owners.get(name),
            ExprKind::SelfRef => self.owners.get("self"),
            _ => None,
        }
    }
}

pub(crate) fn lower(p: &mut Program) -> R<()> {
    let mut signatures = Signatures::new();
    for f in &p.funcs {
        signatures.entry(f.name.clone()).or_default().push(f.params.clone());
    }
    for class in &p.classes {
        if let Some(c) = &class.ctor {
            signatures.insert(format!("{}::new", class.name), vec![c.params.clone()]);
        }
        for m in &class.methods {
            signatures.entry(format!("{}.{}", class.name, m.name)).or_default().push(m.params.clone());
        }
    }
    for actor in &p.actors {
        for m in &actor.methods {
            signatures.entry(format!("{}.{}", actor.name, m.name)).or_default().push(m.params.clone());
        }
    }
    let types = &p.type_names;
    for f in &mut p.funcs {
        block(&mut f.body, &signatures, Scope::new(&f.params, None, types))?;
    }
    for class in &mut p.classes {
        if let Some(c) = &mut class.ctor {
            block(&mut c.body, &signatures, Scope::new(&c.params, Some(&class.name), types))?;
        }
        for m in &mut class.methods {
            block(&mut m.body, &signatures, Scope::new(&m.params, Some(&class.name), types))?;
        }
    }
    for actor in &mut p.actors {
        for m in &mut actor.methods {
            block(&mut m.body, &signatures, Scope::new(&m.params, Some(&actor.name), types))?;
        }
    }
    Ok(())
}

fn block(body: &mut [Stmt], sigs: &Signatures, mut scope: Scope) -> R<()> {
    for stmt in body {
        let mut status = Ok(());
        map_stmt_exprs(stmt, &mut |e| {
            if status.is_ok() {
                status = resolve(e, sigs, &scope)
            }
        });
        status?;
        for child in nested_bodies_mut(stmt) {
            block(child, sigs, scope.clone())?;
        }
        if let Stmt::Bind { kind, name, init, .. } = stmt {
            scope.pair_keys.remove(name);
            let owner = match &init.kind {
                ExprKind::New(owner, _) => Some(owner.clone()),
                ExprKind::Sequence(_, tail) => match &tail.kind {
                    ExprKind::New(owner, _) => Some(owner.clone()),
                    _ => None,
                },
                _ => scope.owner(init).cloned(),
            };
            scope.owners.remove(name);
            if let Some(owner) = owner { scope.owners.insert(name.clone(), owner); }
            if let (BindKind::Val | BindKind::Const, ExprKind::New(class, args)) = (*kind, &init.kind) {
                if class == crate::pair_value::ANY {
                    if let Some(Expr {
                        kind: ExprKind::Str(key), ..
                    }) = args.first()
                    {
                        scope.pair_keys.insert(name.clone(), key.clone());
                    }
                }
            }
        }
    }
    Ok(())
}

fn marker(e: &Expr) -> Option<&str> {
    if let ExprKind::Call(name, _) = &e.kind {
        name.strip_prefix(LABEL).or_else(|| name.strip_prefix(STRUCT_LABEL))
    } else {
        None
    }
}

fn resolve(e: &mut Expr, sigs: &Signatures, scope: &Scope) -> R<()> {
    let mut status = Ok(());
    map_child_exprs(e, &mut |child| {
        if status.is_ok() {
            status = resolve(child, sigs, scope)
        }
    });
    status?;
    let pos = e.pos;
    let direct = matches!(e.kind, ExprKind::Call(..));
    let (name, args) = match &mut e.kind {
        ExprKind::Call(name, args) if args.iter().any(|arg| marker(arg).is_some()) => (name.clone(), args),
        ExprKind::New(name, args) if args.iter().any(|arg| marker(arg).is_some()) => (format!("{name}::new"), args),
        ExprKind::MethodCall(recv, name, args) if args.iter().any(|arg| marker(arg).is_some()) => {
            let owner = scope.owner(recv).ok_or_else(|| Diagnostic::new(pos, "E_INFER",
                "named method arguments require a known receiver type"))?;
            (format!("{owner}.{name}"), args)
        }
        _ => return Ok(()),
    };
    // Leave ordinary calls with explicit argument labels to the existing
    // checker, including its ownership, overload and diagnostic rules.
    let uses_defaults = sigs.get(&name).is_some_and(|family|
        family.iter().flatten().any(|p| p.omittable || p.none_default.is_some()));
    if direct && !uses_defaults && !args.iter().any(|a| matches!(&a.kind,
        ExprKind::Call(marker, _) if marker.starts_with(LABEL))) {
        return Ok(());
    }
    let candidates = sigs
        .get(&name)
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
        let label_pos = arg.pos;
        let (slot, value) = if let Some(label) = marker(&arg) {
            named = true;
            let pair = label.strip_prefix(':').and_then(|n| scope.pair_keys.get(n));
            let key = pair.map(String::as_str).unwrap_or_else(|| label.trim_start_matches(':'));
            let slot = params
                .iter()
                .position(|p| p.name == key)
                .ok_or_else(|| Diagnostic::new(arg.pos, "E_NAMED_UNKNOWN", format!("unknown argument '{key}'")))?;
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
                return Err(Diagnostic::new(arg.pos, "E_NAMED_ORDER", "unexpected positional argument"));
            }
            (index, arg)
        };
        if supplied[slot] {
            return Err(Diagnostic::new(
                label_pos,
                "E_NAMED_DUPLICATE",
                format!("duplicate argument '{}'", params[slot].name),
            ));
        }
        supplied[slot] = true;
        bindings.push((slot, value));
    }
    if direct && !uses_defaults {
        // The direct checker borrows and moves in source order, then emits
        // the permutation. Never turn a borrowed argument into a local copy.
        if let Some(i) = supplied.iter().position(|present| !present) {
            return Err(Diagnostic::new(pos, "E_NAMED_MISSING", format!("missing argument '{}'", params[i].name)));
        }
        for (slot, value) in bindings {
            args.push(Expr {
                pos: value.pos,
                kind: ExprKind::Call(format!("{STRUCT_LABEL}{}", params[slot].name), vec![value]),
            });
        }
        return Ok(());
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
                return Err(Diagnostic::new(pos, "E_NAMED_MISSING", format!("missing argument '{}'", p.name)));
            }
            bindings.push((
                i,
                Expr {
                    pos,
                    kind: ExprKind::Var(OMIT.into()),
                },
            ));
        }
    }
    bindings.sort_by_key(|b| b.0);
    args.extend(bindings.into_iter().map(|(_, value)| value));
    if reordered {
        let tail = Expr {
            pos,
            kind: std::mem::replace(&mut e.kind, ExprKind::Var(String::new())),
        };
        e.kind = ExprKind::Sequence(steps, Box::new(tail));
    }
    Ok(())
}
