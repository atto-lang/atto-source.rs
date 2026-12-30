//! Closed scalar leaf methods only. No receiver escape, re-entry, suspension,
//! reference storage or computed arguments during an exclusive call.
use super::*;

fn scalar(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Var(_) => true,
        ExprKind::Member(base, _) => matches!(base.kind, ExprKind::SelfRef),
        ExprKind::Binary(_, a, b) => scalar(a) && scalar(b),
        _ => false,
    }
}

fn leaf(body: &[Stmt]) -> bool {
    body.iter().all(|s| match s {
        Stmt::FieldAssign { target, value, .. } => {
            matches!(target.kind, ExprKind::SelfRef) && scalar(value)
        }
        Stmt::Return(e, _) => e.as_ref().is_none_or(scalar),
        Stmt::If {
            arms, otherwise, ..
        } => {
            arms.iter().all(|(c, b)| scalar(c) && leaf(b))
                && otherwise.as_ref().is_none_or(|b| leaf(b))
        }
        _ => false,
    })
}

pub(super) fn validate(p: &Program) -> R<()> {
    for actor in &p.actors {
        if let Some(m) = actor.methods.iter().find(|m| m.mutable_self) {
            return Err(Diagnostic::new(
                m.pos,
                "E_UNSUPPORTED",
                "actor state needs its own receiver authority",
            ));
        }
    }
    for c in &p.classes {
        for m in c.methods.iter().filter(|m| m.mutable_self) {
            if c.state_container
                || c.ctor.is_some()
                || !c.bases.is_empty()
                || !c.implements.is_empty()
                || p.classes
                    .iter()
                    .any(|other| other.bases.iter().any(|(name, _)| name == &c.name))
                || m.override_member
                || m.is_static
                || !matches!(m.ret, Type::Int | Type::Bool | Type::Void)
                || c.fields.iter().any(|f| {
                    !matches!(f.ty, Type::Int | Type::Bool) || f.mode == FieldMode::ActorState
                })
                || m.params
                    .iter()
                    .any(|q| !matches!(q.ty, Type::Int | Type::Bool))
                || !leaf(&m.body)
            {
                return Err(Diagnostic::new(
                    m.pos,
                    "E_UNSUPPORTED",
                    "mutable receiver requires an isolated scalar leaf method",
                ));
            }
        }
    }
    Ok(())
}

impl FnCx<'_> {
    pub(super) fn check_mut_receiver(&self, recv: &TE, args: &[Expr], pos: Pos) -> R<()> {
        let TExpr::Local(slot) = recv.e else {
            return Err(Diagnostic::new(
                pos,
                "E_OWNERSHIP",
                "mutable method requires a local owner",
            ));
        };
        if self.moved.contains_key(&slot) {
            return Err(Diagnostic::new(
                pos,
                "E_MOVED",
                "mutable receiver has moved",
            ));
        }
        if self.borrowed_slots.contains(&slot) || self.loans.values().any(|loan| loan.owner == slot)
        {
            return Err(Diagnostic::new(
                pos,
                "E_BORROW",
                "mutable method requires an unborrowed owner",
            ));
        }
        if self.shared_handles.contains(&slot)
            || !self.fresh_class_roots.contains(&slot)
            || !self
                .scopes
                .iter()
                .flatten()
                .any(|l| l.slot == slot && l.permissions.can_write_referent())
        {
            return Err(Diagnostic::new(
                pos,
                "E_OWNERSHIP",
                "mutable method requires a writable unique owner",
            ));
        }
        if args
            .iter()
            .any(|a| !matches!(a.kind, ExprKind::Int(_) | ExprKind::Bool(_)))
        {
            return Err(Diagnostic::new(
                pos,
                "E_UNSUPPORTED",
                "mutable method arguments must be scalar literals",
            ));
        }
        Ok(())
    }
}
