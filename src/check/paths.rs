//! Who owns and who borrows, on every path that reaches a statement.
//!
//! Where paths join, only what is legal on all of them is allowed. A local that
//! borrows on one path and owns on another can be read, but not written or moved,
//! and every possible lender stays protected. A local whose lender is gone on one
//! path cannot be read until it is set again.
use super::*;

/// Argument loans have no local of their own. Their keys count down from here.
const NO_LOCAL: u32 = u32::MAX / 2;

/// Loans by borrower. After a join a borrower can have several lenders.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Loans {
    held: BTreeMap<u32, ScopedLoan>,
    /// More whole objects that the borrower may refer to, read-only.
    also: BTreeMap<u32, BTreeSet<u32>>,
}

impl Loans {
    pub(super) fn get(&self, borrower: &u32) -> Option<&ScopedLoan> { self.held.get(borrower) }
    pub(super) fn contains_key(&self, borrower: &u32) -> bool { self.held.contains_key(borrower) }
    pub(super) fn is_empty(&self) -> bool { self.held.is_empty() }

    /// The borrower now has this lender only.
    pub(super) fn insert(&mut self, borrower: u32, loan: ScopedLoan) {
        self.also.remove(&borrower);
        self.held.insert(borrower, loan);
    }

    pub(super) fn remove(&mut self, borrower: &u32) {
        self.also.remove(borrower);
        self.held.remove(borrower);
    }

    pub(super) fn values(&self) -> impl Iterator<Item = ScopedLoan> + '_ {
        self.held.values().copied().chain(self.also.values().flatten()
            .map(|&owner| ScopedLoan { owner, field: None, mutable: false }))
    }

    /// The borrower may also refer to what `loan` lends. False if one borrower
    /// cannot have both loans.
    fn add(&mut self, borrower: u32, loan: ScopedLoan) -> bool {
        match self.held.get(&borrower) {
            None => { self.held.insert(borrower, loan); }
            Some(have) if *have == loan => {}
            Some(have) if have.mutable || loan.mutable || have.field.is_some() || loan.field.is_some() => return false,
            Some(_) => { self.also.entry(borrower).or_default().insert(loan.owner); }
        }
        true
    }

    fn of(&self, borrower: u32) -> impl Iterator<Item = ScopedLoan> + '_ {
        self.held.get(&borrower).copied().into_iter().chain(self.also.get(&borrower).into_iter().flatten()
            .map(|&owner| ScopedLoan { owner, field: None, mutable: false }))
    }

    /// End every loan whose lender is gone. Its borrowers cannot be read again
    /// before they are set.
    pub(super) fn end_lenders(&mut self, gone: impl Fn(u32) -> bool) {
        if self.held.is_empty() { return; }
        let ended: Vec<u32> = self.held.keys().copied()
            .filter(|&borrower| self.of(borrower).any(|loan| gone(loan.owner))).collect();
        for borrower in &ended { self.remove(borrower); }
    }
}

/// Ownership state at one point of a body.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Ownership {
    moved: BTreeMap<u32, Option<Pos>>,
    loans: Loans,
    borrowed: BTreeSet<u32>,
    roots: BTreeSet<u32>,
}

impl Ownership {
    fn expired(&self, slot: u32) -> bool { self.borrowed.contains(&slot) && !self.loans.contains_key(&slot) }

    /// Forget the locals from `floor` on, which end on this path.
    fn leave(mut self, floor: u32) -> Self {
        let ended = |slot: u32| (floor..NO_LOCAL).contains(&slot);
        self.moved.retain(|&slot, _| !ended(slot));
        self.borrowed.retain(|&slot| !ended(slot));
        self.roots.retain(|&slot| !ended(slot));
        self.loans.held.retain(|&slot, _| !ended(slot));
        self.loans.also.retain(|&slot, _| !ended(slot));
        self.loans.end_lenders(ended);
        self
    }

    fn join(&mut self, other: &Ownership) {
        let mut ended: BTreeSet<u32> = self.borrowed.union(&other.borrowed).copied()
            .filter(|&slot| self.expired(slot) || other.expired(slot)).collect();
        for &borrower in other.loans.held.keys() {
            for loan in other.loans.of(borrower) {
                if !self.loans.add(borrower, loan) { ended.insert(borrower); }
            }
        }
        for borrower in &ended { self.loans.remove(borrower); }
        self.borrowed.extend(ended);
        self.borrowed.extend(&other.borrowed);
        self.roots.retain(|slot| other.roots.contains(slot));
        let mut moved = Some(std::mem::take(&mut self.moved));
        join_moved_predecessor(&mut moved, &other.moved);
        self.moved = moved.expect("the joined moves");
    }

    /// A borrower that may refer to something here that `start` does not allow for.
    fn new_loan_since(&self, start: &Ownership) -> Option<u32> {
        self.borrowed.iter().copied().find(|&slot| !start.expired(slot) && (self.expired(slot)
            || self.loans.of(slot).any(|loan| !start.loans.of(slot).any(|had| had == loan))))
    }
}

/// Add a path to the state after a join. `None` means that no path got there yet.
pub(super) fn arrive(at: &mut Option<Ownership>, path: Ownership) {
    match at {
        Some(at) => at.join(&path),
        None => *at = Some(path),
    }
}

/// Paths that jump out of the body of an open loop.
#[derive(Default)]
pub(super) struct LoopEdges {
    /// `break`
    pub(super) after: Option<Ownership>,
    /// `continue`
    pub(super) next: Option<Ownership>,
}

/// The checked block of a `try`, its handler, and the state after the two.
pub(super) type Protected = (Vec<TStmt>, Option<Vec<TStmt>>, Option<Ownership>);

/// Where an error can leave the innermost `try`.
pub(super) struct Throwing {
    floor: u32,
    at: Option<Ownership>,
}

impl FnCx<'_> {
    pub(super) fn ownership(&self) -> Ownership {
        Ownership {
            moved: self.moved.clone(),
            loans: self.loans.clone(),
            borrowed: self.borrowed_slots.clone(),
            roots: self.fresh_class_roots.clone(),
        }
    }

    pub(super) fn set_ownership(&mut self, state: Ownership) {
        self.moved = state.moved;
        self.loans = state.loans;
        self.borrowed_slots = state.borrowed;
        self.fresh_class_roots = state.roots;
    }

    /// Continue after a join. When no path gets there, nothing counts as moved.
    pub(super) fn continue_from(&mut self, joined: Option<Ownership>) {
        match joined {
            Some(state) => self.set_ownership(state),
            None => self.moved.clear(),
        }
    }

    pub(super) fn next_slot(&self) -> u32 { self.nparams + self.locals.len() as u32 }

    /// The state here, as seen from outside the locals from `floor` on.
    pub(super) fn ownership_outside(&self, floor: u32) -> Ownership { self.ownership().leave(floor) }

    /// Start of a loop. Returns the state before it, and assumes here what an
    /// earlier pass through `body` may have lent.
    pub(super) fn enter_loop(&mut self, body: &[Stmt]) -> Ownership {
        let before = self.ownership();
        if self.suspending { return before; }
        let mut lent = Vec::new();
        for (target, lenders) in lent_by(body) {
            let Some(local) = self.lookup(target) else { continue };
            let (slot, ty) = (local.slot, local.ty);
            if slot < self.nparams || !matches!(ty, Type::Class(_))
                || self.loans.get(&slot).is_some_and(|loan| loan.mutable) { continue; }
            // A lender that the body declares is gone when the next pass starts.
            let owners: Option<Vec<u32>> = lenders.into_iter()
                .map(|lender| lender.and_then(|name| self.lookup(name)).map(|local| local.slot)).collect();
            lent.push((slot, owners));
        }
        for (slot, owners) in lent {
            let ended = self.borrowed_slots.contains(&slot) && !self.loans.contains_key(&slot);
            self.borrowed_slots.insert(slot);
            self.fresh_class_roots.remove(&slot);
            let allowed = !ended && owners.is_some_and(|owners| owners.into_iter()
                .all(|owner| self.loans.add(slot, ScopedLoan { owner, field: None, mutable: false })));
            if !allowed { self.loans.remove(&slot); }
        }
        before
    }

    /// Checks a loop body and then `update`, and leaves the state after the loop.
    /// `may_skip`: the loop can end at its condition, so also before the first
    /// pass. Otherwise it only ends at a `break`.
    pub(super) fn looped<T>(&mut self, body: &[Stmt], may_skip: bool, before: Ownership, pos: Pos,
                            update: impl FnOnce(&mut Self) -> R<T>) -> R<(Vec<TStmt>, T)> {
        let start = self.ownership();
        self.loops += 1;
        self.loop_floors.push(self.next_slot());
        self.loop_edges.push(LoopEdges::default());
        let checked = self.arm(body, &[]);
        let LoopEdges { mut after, mut next } = self.loop_edges.pop().expect("the edges of this loop");
        self.loop_floors.pop();
        self.loops -= 1;
        let checked = checked?;
        if !leaves(&checked) { arrive(&mut next, self.ownership()); }
        let repeats = next.is_some();
        self.set_ownership(next.unwrap_or(start.clone()));
        let update = update(self)?;
        if repeats {
            let end = self.ownership();
            if let Some(slot) = end.new_loan_since(&start) {
                let name = self.scopes.iter().flatten().find(|local| local.slot == slot).map_or("a local", |l| &l.name);
                return Err(Diagnostic::new(pos, "E_BORROW", format!(
                    "'{name}' can still borrow here when the loop starts again; set it to a value of its own first")));
            }
            if may_skip { arrive(&mut after, end); }
        }
        if may_skip { arrive(&mut after, before.clone()); }
        self.set_ownership(after.unwrap_or(before));
        Ok((checked, update))
    }

    /// Checks `body` and returns its result with every state in which an error
    /// can leave it.
    pub(super) fn throwing<T>(&mut self, body: impl FnOnce(&mut Self) -> R<T>) -> R<(T, Ownership)> {
        let (floor, at) = (self.next_slot(), Some(self.ownership()));
        self.throwing.push(Throwing { floor, at });
        let checked = body(self);
        let inner = self.throwing.pop().expect("the states of this try").at.expect("the state at its start");
        if let Some(outer) = self.throwing.last_mut() { arrive(&mut outer.at, inner.clone().leave(outer.floor)); }
        Ok((checked?, inner))
    }

    /// An error can leave the innermost `try` from here.
    pub(super) fn note_throwing(&mut self) {
        let Some(floor) = self.throwing.last().map(|t| t.floor) else { return };
        let state = self.ownership_outside(floor);
        arrive(&mut self.throwing.last_mut().expect("the innermost try").at, state);
    }
}

/// Names that `set` may leave borrowing after one pass through a loop, each with
/// its lenders. `None` is a lender that the loop body declares.
fn lent_by(body: &[Stmt]) -> Vec<(&str, Vec<Option<&str>>)> {
    let mut declared = BTreeSet::new();
    let mut jumps = false;
    let mut targets = BTreeSet::new();
    for stmt in body {
        each_stmt(stmt, &mut |stmt| match stmt {
            Stmt::Bind { name, .. } | Stmt::ForIn { name, .. } => { declared.insert(name.as_str()); }
            Stmt::Match { arms, .. } => declared.extend(arms.iter().filter_map(|arm| match &arm.pattern {
                Pattern::Bind(name) => Some(name.as_str()),
                Pattern::Adt(_, name) => name.as_deref(),
                _ => None,
            })),
            Stmt::Continue(_) => jumps = true,
            Stmt::Assign { name, .. } => { targets.insert(name.as_str()); }
            _ => {}
        });
    }
    targets.into_iter().filter_map(|target| {
        let mut lenders = Vec::new();
        for stmt in body.iter().rev() {
            each_stmt(stmt, &mut |stmt| if let Stmt::Assign { name, value, .. } = stmt {
                if name == target {
                    lenders.extend(lender(value).map(|name| (!declared.contains(name)).then_some(name)));
                }
            });
            // Every pass ends with what this statement sets.
            if !jumps && matches!(stmt, Stmt::Assign { name, .. } if name == target) { break; }
        }
        (!lenders.is_empty()).then_some((target, lenders))
    }).collect()
}

/// The name that `set a <- ..` may borrow from.
fn lender(value: &Expr) -> Option<&str> {
    let ExprKind::Ownership(OwnershipOp::BindingTransfer, _, rhs) = &value.kind else { return None };
    let place = match &rhs.kind {
        ExprKind::Ownership(OwnershipOp::Borrow, _, inner) => inner,
        _ => rhs,
    };
    match &place.kind { ExprKind::Var(name) => Some(name), _ => None }
}

/// `stmt` and every statement inside it.
fn each_stmt<'a>(stmt: &'a Stmt, f: &mut dyn FnMut(&'a Stmt)) {
    f(stmt);
    let mut all = |body: &'a [Stmt]| for stmt in body { each_stmt(stmt, f) };
    match stmt {
        Stmt::StateWrite { body, .. } | Stmt::While { body, .. } | Stmt::Loop { body, .. }
        | Stmt::ForIn { body, .. } | Stmt::Block(body) | Stmt::Defer { body, .. }
        | Stmt::Recover { body, .. } | Stmt::UsingTelemetry { body, .. } => all(body),
        Stmt::For { init, update, body, .. } => {
            for stmt in [init, update].into_iter().flatten() { all(std::slice::from_ref(&**stmt)); }
            all(body);
        }
        Stmt::Try { body, catch, finally, .. } => {
            all(body);
            if let Some((_, handler)) = catch { all(handler); }
            if let Some(cleanup) = finally { all(cleanup); }
        }
        Stmt::If { arms, otherwise, .. } => {
            for (_, body) in arms { all(body); }
            if let Some(body) = otherwise { all(body); }
        }
        Stmt::Match { arms, .. } => for arm in arms { all(&arm.body); },
        _ => {}
    }
}
