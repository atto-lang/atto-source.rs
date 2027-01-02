//! Give a specific ownership diagnostic if a class-valued field cannot
//! be represented by this backend. This path never admits a field layout.
use super::*;

fn unique_function<'a>(p: &'a Program, name: &str) -> Option<&'a Func> {
    let mut matches = p.funcs.iter().filter(|f| f.name == name);
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

pub(super) fn reject(
    p: &Program,
    parent: &str,
    field: &Field,
    ty: Type,
    resolve: &impl Fn(Type) -> R<Type>,
) -> R<()> {
    let Type::Class(child) = ty else { return Ok(()) };
    let is_parent = |t| matches!(resolve(t), Ok(Type::Class(i)) if p.classes[i as usize].name == parent);
    for f in &p.funcs {
        // Only an unshadowed formal and its actual declared field prove
        // a write through a particular parent. Do not infer from spelling.
        if let Some(Stmt::FieldAssign { target, field: name, pos, .. }) = f.body.first() {
            if let ExprKind::Member(base, projection) = &target.kind {
                if let ExprKind::Var(root) = &base.kind {
                    if projection == &field.name && !field.referent_mutable
                        && f.params.iter().any(|q| q.name == *root && is_parent(q.ty))
                        && p.classes[child as usize].fields.iter().any(|x| x.name == *name)
                    {
                        return Err(Diagnostic::new(*pos, "E_MUTABILITY",
                            "a write through a child requires a mutable referent on the parent field"));
                    }
                }
            }
        }
        // An owned temporary can be passed directly, but its projection
        // is not a live named root that the call can borrow.
        let [Stmt::Return(Some(expr), _)] = f.body.as_slice() else { continue };
        let ExprKind::Call(name, args) = &expr.kind else { continue };
        let Some(callee) = unique_function(p, name) else { continue };
        if args.len() != callee.params.len() { continue; }
        for (arg, param) in args.iter().zip(&callee.params) {
            let ExprKind::Member(base, projection) = &arg.kind else { continue };
            if projection != &field.name || param.receives.is_some() || resolve(param.ty).ok() != Some(ty) {
                continue;
            }
            let temporary = match &base.kind {
                ExprKind::Call(name, args) => unique_function(p, name)
                    .is_some_and(|g| args.len() == g.params.len() && is_parent(g.ret)),
                ExprKind::New(name, _) => name == parent,
                _ => false,
            };
            if temporary {
                return Err(Diagnostic::new(arg.pos, "E_BORROW_AMBIGUOUS",
                    "bind the temporary owner before borrowing its field"));
            }
        }
    }
    Ok(())
}
