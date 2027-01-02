//! Functions and methods whose result has no other owner.
//!
//! A new object has one owner, and so does an object that the caller gave up with
//! `take!`. A variable that gets such a result may write to it.
//!
//! Calling a method on a loan may not hand out the lender's object. A result
//! of type `T` is owned (a borrowed one is written `Borrow<T>`), so the call is
//! sound when every `return` of the body gives an object made in that body.
//! Anything this file cannot prove stays refused at the call.
use super::*;

pub(super) fn returns_new(method: &Method) -> bool {
    every_return(&method.body, |name| names_new_object(&method.body, &method.params, name))
}

/// Every `return` gives a new object, or a parameter that receives ownership.
/// Returning that parameter makes every caller give its value up.
pub(super) fn gives_owner(body: &[Stmt], params: &[Param], markers: &[Option<Receives>]) -> bool {
    every_return(body, |name| {
        let received = params.iter().zip(markers).any(|(param, marker)| param.name == name && marker.is_some());
        if received { !rebound(body, name, &mut false) } else { names_new_object(body, params, name) }
    })
}

fn every_return(body: &[Stmt], gives: impl Fn(&str) -> bool) -> bool {
    let mut returns = 0;
    let mut proven = true;
    visit(body, &mut |stmt| {
        if let Stmt::Return(value, _) = stmt {
            returns += 1;
            proven &= value.as_ref().is_some_and(|value| {
                let value = match &value.kind {
                    ExprKind::Ownership(OwnershipOp::Take, _, inner) => &**inner,
                    _ => value,
                };
                match &value.kind {
                    ExprKind::Var(name) => gives(name),
                    _ => makes_object(value),
                }
            });
        }
    });
    proven && returns > 0
}

fn makes_object(value: &Expr) -> bool {
    matches!(value.kind, ExprKind::New(..) | ExprKind::Ownership(OwnershipOp::DeepCopy, ..))
}

/// Every binding called `name` in this body holds a new object, so no scope has
/// to be resolved.
fn names_new_object(body: &[Stmt], params: &[Param], name: &str) -> bool {
    let mut made = false;
    !params.iter().any(|param| param.name == name) && !rebound(body, name, &mut made) && made
}

/// Whether the body can give `name` anything but a new object. `made` reports a
/// binding that holds one.
fn rebound(body: &[Stmt], name: &str, made: &mut bool) -> bool {
    let mut other = false;
    visit(body, &mut |stmt| match stmt {
        Stmt::Bind { name: n, init, .. } if n == name => {
            *made = true;
            other |= !makes_object(init);
        }
        Stmt::Assign { name: n, .. } | Stmt::ForIn { name: n, .. } => other |= n == name,
        Stmt::UsingTelemetry { alias, .. } => other |= alias == name,
        Stmt::Try { catch: Some((n, _)), .. } => other |= n == name,
        Stmt::Defer { params, .. } => other |= params.iter().any(|(n, ..)| n == name),
        Stmt::Recover { params, err, cursor, .. } =>
            other |= err == name || cursor == name || params.iter().any(|(n, ..)| n == name),
        Stmt::Match { arms, .. } => other |= arms.iter().any(|arm| match &arm.pattern {
            Pattern::Bind(n) | Pattern::Adt(_, Some(n)) | Pattern::Approval { binding: n, .. } => n == name,
            _ => false,
        }),
        _ => {}
    });
    other
}

fn visit(body: &[Stmt], f: &mut dyn FnMut(&Stmt)) {
    task_desugar::visit_stmts(body, f);
}
