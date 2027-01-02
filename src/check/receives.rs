//! Class parameters, after atto-spec
//! decisions/2026-12-31-ownership-operators-call-site-only.md.
//!
//! A plain `T x` is a read-only loan, and a caller cannot give it a value.
//! `mut` and `rebind` parameters may receive ownership:
//!
//! The marker lets a caller write `take!`. It never turns a loan into
//! ownership: a parameter that is lent a value holds a loan, and a call that
//! only lends is rejected when the body keeps the value.
use super::*;

/// Owner of a loan that lives in the caller. No local has this slot.
const CALLER_OWNER: u32 = u32::MAX;

/// How a call passes a class parameter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Passing {
    /// Marked `mut`: a loan is exclusive, and the body may write.
    pub writes: bool,
    /// Without a marker: always a loan, and `take!` is rejected.
    pub plain: bool,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// The body needs the value only during the call.
    Loan,
    /// The body keeps the value, so the caller has to write `take!`.
    Owner,
    /// The callee can outlive the caller's expression, so it owns the value.
    SuspendingOwner,
    /// The body is wrong with a loan and with an owner. Checking it for real
    /// reports that error, so calls do not add a second one.
    Broken,
    /// The body has an error that no mode of any parameter avoids. Its real
    /// check binds the parameter as `Free`, so that it reports that error and
    /// not one about the parameter.
    Failing,
    /// Only while another parameter is probed: any use is allowed here, so
    /// that this parameter cannot decide the other one.
    Free,
}

/// Passing of the declared parameters, by function index.
pub(super) type PassingTable = BTreeMap<u32, Vec<Option<Passing>>>;

/// A body with at least one marked class parameter.
pub(super) struct MarkedBody<'a> {
    pub owner: Owner,
    pub index: u32,
    /// The generated `new` function of a constructor.
    pub alias: Option<u32>,
    pub named: Vec<(&'a str, Type, bool)>,
    pub markers: Vec<Option<Receives>>,
    /// By parameter: a class without a marker.
    pub plain: Vec<bool>,
    pub suspends: bool,
    pub ret: Type,
    pub body: &'a [Stmt],
    pub label: String,
    pub pos: Pos,
}

/// The marker of a parameter whose type can be lent.
pub(super) fn marker(param: &Param, ty: Type) -> Option<Receives> {
    param.receives.filter(|_| matches!(ty, Type::Class(_)))
}

/// A class parameter without a marker. Tuples are values with a private class
/// behind them, and a body that can suspend still takes its arguments over.
pub(super) fn plain(g: &Globals, param: &Param, ty: Type, suspends: bool) -> bool {
    let Type::Class(class) = ty else { return false };
    param.receives.is_none() && !suspends
        && !g.classes[class as usize].name.starts_with("__atto_tuple_private_")
}

/// Whether `set` may give the name a new value. Reassigning an owned object
/// would need the old value released first, which this backend cannot do.
pub(super) fn rebinds(param: &Param, ty: Type) -> bool {
    param.mutable && marker(param, ty).is_none()
}

/// Decide for every marked parameter whether its body works with a loan.
///
/// All parameters start as loans. One that fails its check becomes an owner
/// and never changes back, and that can only make other bodies stricter, so
/// the loop ends after at most one round per parameter.
pub(super) fn settle(g: &mut Globals, bodies: &[MarkedBody]) {
    for body in bodies {
        let passing: Vec<_> = body.markers.iter().zip(&body.plain)
            .zip(&body.named[body.named.len() - body.markers.len()..]).map(|((marker, &plain), param)| match marker {
            Some(m) => Some(Passing {
                writes: m.writes,
                // An extension's receiver is always a loan.
                plain: param.0 == crate::extension_methods::RECEIVER,
                mode: if body.suspends { Mode::SuspendingOwner } else { Mode::Loan },
            }),
            None => plain.then_some(Passing { writes: false, plain, mode: Mode::Loan }),
        }).collect();
        if let Some(alias) = body.alias { g.receives.insert(alias, passing.clone()); }
        g.receives.insert(body.index, passing);
    }
    g.probing = true;
    let mut changed = true;
    while changed {
        changed = false;
        for body in bodies {
            let current = g.receives[&body.index].clone();
            let mut next = current.clone();
            for (i, passing) in current.iter().enumerate() {
                let Some(lent @ Passing { mode: Mode::Loan, plain: false, .. }) = *passing else { continue };
                // One loan at a time: another parameter must not decide this one.
                let free: Vec<_> = current.iter().map(|p| p.map(|p| Passing { mode: Mode::Free, ..p })).collect();
                let mut trial = free.clone();
                trial[i] = Some(lent);
                if !passes(g, body, trial.clone()) {
                    trial[i] = Some(Passing { mode: Mode::Owner, ..lent });
                    let mode = if passes(g, body, trial) { Mode::Owner }
                        else if passes(g, body, free) { Mode::Broken }
                        else { Mode::Failing };
                    next[i] = Some(Passing { mode, ..lent });
                    changed = true;
                }
            }
            if let Some(alias) = body.alias { g.receives.insert(alias, next.clone()); }
            g.receives.insert(body.index, next);
        }
    }
    g.probing = false;
}

fn passes(g: &mut Globals, body: &MarkedBody, trial: Vec<Option<Passing>>) -> bool {
    g.trial = trial;
    let checked = body_check(g, BodyCheckInput {
        owner: body.owner, index: body.index, named: &body.named, mail: None, ret: body.ret,
        body: body.body, label: &body.label, pos: body.pos,
    }, &mut Vec::new(), &mut Vec::new());
    checked.is_ok()
}

/// A body that passes cannot have a parameter that no mode works for. Calls
/// skip their checks for such a parameter, so never let that program through.
pub(super) fn decided(g: &Globals, index: u32, pos: Pos) -> R<()> {
    let broken = |p: &Option<Passing>| p.is_some_and(|p| matches!(p.mode, Mode::Broken | Mode::Failing));
    if !g.probing && g.receives.get(&index).is_some_and(|passing| passing.iter().any(broken)) {
        return Err(Diagnostic::new(pos, "E_OWNERSHIP",
            "cannot decide whether a mut or rebind parameter keeps its value"));
    }
    Ok(())
}

/// Whether parameter `i` of a top-level function holds a loan, and if so
/// whether that loan writes.
pub(super) fn lent(g: &Globals, index: u32, i: usize) -> Option<bool> {
    let passing = (*g.receives.get(&index)?.get(i)?)?;
    (passing.mode == Mode::Loan).then_some(passing.writes)
}

pub(super) fn read_only_param(pos: Pos) -> Diagnostic {
    Diagnostic::new(pos, "E_IMMUTABLE", "writing through a parameter needs the 'mut' modifier")
}

impl FnCx<'_> {
    /// Bind the marked parameters of the body about to be checked.
    pub(super) fn bind_marked_params(&mut self, index: u32) {
        let g = self.g;
        let Some(passing) = (if g.probing { Some(&g.trial) } else { g.receives.get(&index) }) else { return };
        let receiver = matches!(self.owner, Owner::Class { is_static: false, .. }) as u32;
        for (i, passing) in passing.iter().enumerate() {
            let Some(passing) = passing else { continue };
            let slot = receiver + i as u32;
            if !passing.writes { self.read_only_params.insert(slot); }
            // `consume` lets an array go only when it has a single name.
            let owned_array = matches!(passing.mode, Mode::Owner | Mode::SuspendingOwner)
                && self.scopes[0].iter().any(|l| l.slot == slot && scalar_arrays::is_array(g, l.ty).is_some());
            if owned_array || matches!(passing.mode, Mode::Free | Mode::Failing) {
                self.fresh_class_roots.insert(slot);
                for local in self.scopes[0].iter_mut().filter(|local| local.slot == slot) {
                    // Like a receiver: written through, never given a new value.
                    local.permissions = BindingPermissions::receiver(true);
                }
            }
            if passing.mode == Mode::Loan {
                self.loans.insert(slot, ScopedLoan { owner: CALLER_OWNER, field: None, mutable: passing.writes });
                self.borrowed_slots.insert(slot);
            }
        }
    }

    /// Check arguments of the function `index`. Loans last until the last
    /// argument is evaluated, so `f(a, take! a)` is rejected.
    pub(super) fn args_of(&mut self, index: u32, receiver: Option<u32>, callee: &str,
                          args: &[Expr], params: &[Type]) -> R<Vec<TE>> {
        self.check_call_args(index, receiver, callee, args, params, None)
    }

    /// The direct call has already selected an exact-arity top-level signature.
    /// Labels choose a parameter's permissions, never the evaluation order.
    pub(super) fn named_args_of(&mut self, index: u32, callee: &str, args: &[Expr],
                                params: &[Type], pos: Pos) -> R<Vec<TE>> {
        let formals = &self.g.funcs[index as usize].params;
        let slots = crate::parser::supplied_slots(args, std::iter::once(formals.as_slice()), pos)?;
        let values = self.check_call_args(index, None, callee, args, params, Some(&slots))?;
        if slots.iter().copied().eq(0..args.len()) { return Ok(values); }

        // Evaluate each actual exactly once before loading any formal. Put
        // the stores on the first operand so the outer Call retains its
        // identity for the ownership and return-origin checks.
        let mut steps = Vec::with_capacity(values.len());
        let mut locals = vec![0; params.len()];
        for ((arg, slot), value) in args.iter().zip(slots).zip(values) {
            let local = self.temp(value.ty, arg.pos)?;
            steps.push(TStmt::Set(local, value));
            locals[slot] = local;
        }
        Ok(params.iter().zip(locals).enumerate().map(|(i, (&ty, local))| {
            let read = TE { e: TExpr::Local(local), ty };
            if i == 0 {
                TE { e: TExpr::Sequence(std::mem::take(&mut steps), Box::new(read)), ty }
            } else {
                read
            }
        }).collect())
    }

    fn check_call_args(&mut self, index: u32, receiver: Option<u32>, callee: &str,
                       args: &[Expr], params: &[Type], slots: Option<&[usize]>) -> R<Vec<TE>> {
        let g = self.g;
        let passing = g.receives.get(&index);
        if passing.is_none() && slots.is_none() { return self.args(callee, args, params); }
        let floor = self.call_loans;
        if let Some(slot) = receiver {
            if let Some(tr) = self.trace.as_mut() { tr.unavailable("loan of a method receiver"); }
            self.hold(slot, false);
        }
        let traced = self.trace.as_ref().map_or(0, |tr| tr.argument_loan_count());
        let mut out = Vec::new();
        let mut failed = None;
        // The table of an extension method also covers its receiver.
        let passing = passing.map(|p| &p[p.len().saturating_sub(args.len())..]);
        for (i, raw) in args.iter().enumerate() {
            let (slot, arg) = match slots {
                Some(order) => (order[i], crate::parser::supplied_value(raw)),
                None => (i, raw),
            };
            let want = params[slot];
            let checked = match passing.and_then(|p| p[slot]) {
                Some(mode) => self.marked_arg(callee, slot, arg, want, mode),
                None => self.consume_expected(arg, want).and_then(|v| {
                    if v.ty == want { return Ok(v); }
                    Err(type_err(arg.pos, format!("argument {} of '{callee}' has type {} but expected {}",
                        slot + 1, self.tn(v.ty), self.tn(want))))
                }),
            };
            match checked {
                Ok(value) => out.push(value),
                Err(error) => { failed = Some(error); break; }
            }
        }
        while self.call_loans > floor { self.release(); }
        if let Some(error) = failed { return Err(error); }
        if let (Some(tr), Some(last)) = (self.trace.as_mut(), args.last()) {
            tr.arguments_ended(traced, last.pos);
        }
        Ok(out)
    }

    /// Record the loan of an argument before the checks that may reject it.
    fn trace_loan(&mut self, place: &Expr, want: Type, exclusive: bool, mode: Mode) {
        let local = match &place.kind {
            ExprKind::Var(name) => self.lookup(name).filter(|l| l.ty == want && l.mail.is_none()).map(|l| l.slot),
            _ => None,
        };
        let borrowed = local.is_some_and(|slot| self.borrowed_slots.contains(&slot));
        let Some(tr) = self.trace.as_mut() else { return };
        match local {
            _ if mode != Mode::Loan => tr.unavailable("argument of a parameter that does not hold a loan"),
            None => tr.unavailable("loan of an argument that is not a named local"),
            // Reading through a read-only loan is what lending it on does.
            Some(slot) if borrowed && !exclusive && tr.is_shared_loan(slot) => {}
            Some(_) if borrowed => tr.unavailable("reborrow of a loan binder (no canonical reborrow op)"),
            Some(slot) => tr.lend_argument(slot, exclusive, place.pos),
        }
    }

    pub(super) fn hold(&mut self, owner: u32, mutable: bool) {
        self.loans.insert(CALLER_OWNER - 1 - self.call_loans, ScopedLoan { owner, field: None, mutable });
        self.call_loans += 1;
    }

    /// End the loan that the last `hold` started.
    pub(super) fn release(&mut self) {
        self.call_loans -= 1;
        self.loans.remove(&(CALLER_OWNER - 1 - self.call_loans));
    }

    fn marked_arg(&mut self, callee: &str, i: usize, arg: &Expr, want: Type, passing: Passing) -> R<TE> {
        let (place, lends, explicit_mut) = match &arg.kind {
            ExprKind::Ownership(OwnershipOp::Borrow, mutable, inner) => (&**inner, true, *mutable),
            _ => (arg, false, false),
        };
        let gives_owner = matches!(arg.kind, ExprKind::Ownership(OwnershipOp::Take, ..)
            | ExprKind::Ownership(OwnershipOp::Copy | OwnershipOp::DeepCopy, ..)
            | ExprKind::New(..) | ExprKind::Array(_) | ExprKind::Call(..) | ExprKind::MethodCall(..));
        if passing.plain && matches!(arg.kind, ExprKind::Ownership(OwnershipOp::Take, ..)) {
            return Err(Diagnostic::new(arg.pos, "E_BORROW", format!(
                "parameter {} of '{callee}' only {} its value; {}", i + 1, if passing.writes { "borrows" } else { "reads" },
                if passing.writes { "lend it with borrow!" } else { "declare it rebind or mut to receive ownership" })));
        }
        let exclusive = passing.writes || explicit_mut;
        if !gives_owner { self.trace_loan(place, want, exclusive, passing.mode); }
        let value = if gives_owner { self.consume_expected(arg, want)? } else { self.value(place)? };
        if value.ty != want {
            return Err(type_err(arg.pos, format!("argument {} of '{callee}' has type {} but expected {}",
                i + 1, self.tn(value.ty), self.tn(want))));
        }
        if gives_owner { return Ok(value); }
        self.lend(callee, i + 1, arg.pos, value, want, passing, lends, exclusive)
    }

    /// Method syntax lends the receiver without a marker, as for a method that
    /// the class declares. `value` is the receiver, already evaluated.
    pub(super) fn lend_receiver(&mut self, name: &str, base: &Expr, value: TE, passing: Passing) -> R<TE> {
        if !matches!(value.e, TExpr::Local(_)) && matches!(base.kind, ExprKind::New(..) | ExprKind::Call(..)
            | ExprKind::MethodCall(..) | ExprKind::Ownership(OwnershipOp::Take | OwnershipOp::Copy | OwnershipOp::DeepCopy, ..)) {
            self.owned_array(&value, base.pos)?;
            return Ok(value);
        }
        if let (true, TExpr::Local(slot)) = (passing.writes, &value.e) {
            let lent = self.loans.get(slot).is_some_and(|loan| loan.mutable);
            let writable = self.scopes.iter().flatten().any(|local|
                local.slot == *slot && local.permissions.can_write_referent());
            if !lent && self.read_only_params.contains(slot) { return Err(read_only_param(base.pos)); }
            if !lent && !writable {
                return Err(Diagnostic::new(base.pos, "E_IMMUTABLE", self.read_only_local(*slot,
                    &format!("extension method '{name}' changes its receiver, which needs a writable owner"))));
            }
        }
        if let Some(tr) = self.trace.as_mut() { tr.unavailable("loan of a method receiver"); }
        let want = value.ty;
        self.lend(name, 0, base.pos, value, want, passing, true, passing.writes)
    }

    #[allow(clippy::too_many_arguments)]
    fn lend(&mut self, callee: &str, n: usize, pos: Pos, value: TE, want: Type, passing: Passing,
            lends: bool, exclusive: bool) -> R<TE> {
        match passing.mode {
            Mode::Loan if passing.writes && !lends => return Err(Diagnostic::new(pos, "E_BORROW_MUT_REQUIRED",
                format!("'{callee}' can write through parameter {n}; lend it with borrow!"))),
            Mode::Loan => {}
            Mode::Broken | Mode::Failing | Mode::Free => return Ok(value),
            Mode::Owner => return Err(Diagnostic::new(pos, "E_OWNERSHIP", format!(
                "parameter {n} of '{callee}' keeps its value, so the call must give it up with take!"))),
            Mode::SuspendingOwner => return Err(Diagnostic::new(pos, "E_BORROW_ACROSS_SUSPENSION", format!(
                "'{callee}' can suspend, so parameter {n} must own its value; write take!"))),
        }
        // Anything else could hide a second path to a value given up later in
        // the same call: `f(c ? a : b, take! a)`, `f(a.child, take! a)`.
        let TExpr::Local(slot) = value.e else {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "only a named local or a new value can be lent to a mut or rebind parameter"));
        };
        if self.shared_handles.contains(&slot) {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "a frozen shared handle cannot be lent to a mut or rebind parameter"));
        }
        if self.loans.values().any(|loan| loan.owner == slot && (exclusive || loan.mutable)) {
            return Err(Diagnostic::new(pos, "E_BORROW", "argument conflicts with an active loan"));
        }
        if exclusive {
            if self.loans.get(&slot).is_some_and(|loan| !loan.mutable) {
                return Err(Diagnostic::new(pos, "E_BORROW",
                    "a read-only loan cannot be lent to a parameter that writes"));
            }
            let Type::Class(class) = want else { unreachable!("only class parameters are marked") };
            if self.g.classes[class as usize].name.starts_with("__atto_tuple_private_") {
                return Err(Diagnostic::new(pos, "E_BORROW", "a tuple cannot be lent for writing"));
            }
            if self.read_only_params.contains(&slot) {
                return Err(read_only_param(pos));
            }
            let writable = self.scopes.iter().flatten().any(|local|
                local.slot == slot && local.permissions.can_write_referent());
            let receiver = slot == 0 && matches!(self.owner, Owner::Class { is_static: false, .. });
            if !writable && (receiver || slot >= self.nparams && !self.borrowed_slots.contains(&slot)) {
                return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                    self.read_only_local(slot, "a mutable class loan requires a writable owner")));
            }
        }
        self.hold(slot, exclusive);
        Ok(value)
    }
}
