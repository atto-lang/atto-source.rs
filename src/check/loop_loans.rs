//! What one pass through a loop body can leave borrowed for the next pass.
//!
//! The body is checked once, so the loans of an earlier pass have to be known
//! before. This follows `set` through the syntax: a later `set` ends a loan, and
//! a path that leaves the loop does not count. Names are not resolved, so a
//! result can name a loan too many. The checker compares the end of the body with
//! it, and refuses the loop if one is missing.
use super::*;

/// A lender that may be borrowed from. `None` is one that the loop body declares,
/// so it is gone when the next pass starts.
type Lender<'a> = Option<&'a str>;

/// What the statements so far do to the loans of each name.
#[derive(Clone, Default)]
struct Effect<'a>(BTreeMap<&'a str, Loaned<'a>>);

#[derive(Clone)]
struct Loaned<'a> {
    /// A loan from before these statements can still be there.
    keeps: bool,
    from: BTreeSet<Lender<'a>>,
}

impl Loaned<'_> {
    fn unchanged() -> Self { Loaned { keeps: true, from: BTreeSet::new() } }
}

impl<'a> Effect<'a> {
    /// The effect when either of two paths was taken.
    fn or(mut self, other: Effect<'a>) -> Self {
        for (name, mine) in &mut self.0 { mine.keeps |= other.0.get(name).is_none_or(|loaned| loaned.keeps); }
        for (name, theirs) in other.0 {
            let mine = self.0.entry(name).or_insert_with(Loaned::unchanged);
            mine.from.extend(theirs.from);
        }
        self
    }

    /// This effect, and then `next`.
    fn then(mut self, next: &Effect<'a>) -> Self {
        for (name, last) in &next.0 {
            let mine = self.0.entry(name).or_insert_with(Loaned::unchanged);
            if !last.keeps { *mine = last.clone(); } else { mine.from.extend(&last.from); }
        }
        self
    }
}

/// Add a path. `None` means that no path gets there.
fn add<'a>(at: &mut Option<Effect<'a>>, path: Option<Effect<'a>>) {
    *at = match (at.take(), path) {
        (Some(a), Some(b)) => Some(a.or(b)),
        (a, b) => a.or(b),
    };
}

/// Paths that jump out of the innermost loop body.
#[derive(Default)]
struct Jumps<'a> {
    breaks: Option<Effect<'a>>,
    continues: Option<Effect<'a>>,
}

struct Scan<'a> { declared: BTreeSet<&'a str> }

/// The names that one pass can leave borrowing, each with its lenders.
pub(super) fn left_by(body: &[Stmt]) -> Vec<(&str, BTreeSet<Lender<'_>>)> {
    let mut scan = Scan { declared: BTreeSet::new() };
    let mut lends = false;
    each_stmt(body, &mut |stmt| match stmt {
        Stmt::Bind { name, .. } | Stmt::ForIn { name, .. } => { scan.declared.insert(name); }
        Stmt::Match { arms, .. } => scan.declared.extend(arms.iter().filter_map(|arm| match &arm.pattern {
            Pattern::Bind(name) => Some(name.as_str()),
            Pattern::Adt(_, name) => name.as_deref(),
            _ => None,
        })),
        Stmt::Assign { value, .. } => lends |= lender(value).is_some(),
        _ => {}
    });
    if !lends { return Vec::new(); }
    let (end, _) = scan.pass(body);
    end.into_iter().flat_map(|effect| effect.0).filter(|(_, loaned)| !loaned.from.is_empty())
        .map(|(name, loaned)| (name, loaned.from)).collect()
}

impl<'a> Scan<'a> {
    /// The effect of one pass through a loop body on the next pass, and on the
    /// code after a `break`.
    fn pass(&self, body: &'a [Stmt]) -> (Option<Effect<'a>>, Option<Effect<'a>>) {
        let mut jumps = Jumps::default();
        let mut next = self.body(body, Effect::default(), &mut jumps);
        add(&mut next, jumps.continues);
        (next, jumps.breaks)
    }

    /// The effect of `so_far` and then `body`, or `None` if nothing follows it.
    fn body(&self, body: &'a [Stmt], so_far: Effect<'a>, jumps: &mut Jumps<'a>) -> Option<Effect<'a>> {
        body.iter().try_fold(so_far, |so_far, stmt| self.stmt(stmt, so_far, jumps))
    }

    fn stmt(&self, stmt: &'a Stmt, so_far: Effect<'a>, jumps: &mut Jumps<'a>) -> Option<Effect<'a>> {
        match stmt {
            Stmt::Assign { name, value, .. } => {
                let mut set = Effect::default();
                // With a second local of this name, either of them may be set here.
                set.0.insert(name, Loaned { keeps: self.declared.contains(name.as_str()), from: self.lent(value).collect() });
                Some(so_far.then(&set))
            }
            Stmt::Return(..) | Stmt::Throw(..) | Stmt::Raise(..) => None,
            Stmt::Break(_) => { add(&mut jumps.breaks, Some(so_far)); None }
            Stmt::Continue(_) => { add(&mut jumps.continues, Some(so_far)); None }
            Stmt::Block(body) | Stmt::StateWrite { body, .. } | Stmt::UsingTelemetry { body, .. } =>
                self.body(body, so_far, jumps),
            Stmt::If { arms, otherwise, .. } => {
                let mut after = match otherwise {
                    Some(body) => self.body(body, so_far.clone(), jumps),
                    None => Some(so_far.clone()),
                };
                for (_, body) in arms { add(&mut after, self.body(body, so_far.clone(), jumps)); }
                after
            }
            Stmt::Match { arms, .. } => {
                let mut after = None;
                for arm in arms { add(&mut after, self.body(&arm.body, so_far.clone(), jumps)); }
                after
            }
            Stmt::While { body, .. } | Stmt::ForIn { body, .. } => self.repeated(body, true, so_far),
            Stmt::Loop { body, .. } => self.repeated(body, false, so_far),
            // A `for` header can set only numbers.
            Stmt::For { body, cond, .. } => self.repeated(body, cond.is_some(), so_far),
            Stmt::Try { body, catch, finally, .. } => {
                // An error can leave after any statement.
                let thrown = so_far.clone().then(&self.any_of(body));
                let mut after = self.body(body, so_far, jumps);
                let Some((_, handler)) = catch else { return self.cleanup(finally, after, thrown, jumps) };
                add(&mut after, self.body(handler, thrown.clone(), jumps));
                let thrown = thrown.then(&self.any_of(handler));
                self.cleanup(finally, after, thrown, jumps)
            }
            _ => Some(so_far),
        }
    }

    /// The effect after an inner loop.
    fn repeated(&self, body: &'a [Stmt], may_skip: bool, so_far: Effect<'a>) -> Option<Effect<'a>> {
        let (next, breaks) = self.pass(body);
        // A pass starts after any number of others.
        let start = so_far.then(&next.map_or_else(Effect::default, |next| next.or(Effect::default())));
        let mut after = breaks.map(|effect| start.clone().then(&effect));
        if may_skip { add(&mut after, Some(start)); }
        after
    }

    /// Like the checker: a cleanup that sets something runs after any outcome.
    fn cleanup(&self, finally: &'a Option<Vec<Stmt>>, after: Option<Effect<'a>>, thrown: Effect<'a>,
               jumps: &mut Jumps<'a>) -> Option<Effect<'a>> {
        match finally {
            Some(body) if !self.any_of(body).0.is_empty() => self.body(body, thrown, jumps),
            _ => after,
        }
    }

    /// Any of the sets in `body` may have run, or none.
    fn any_of(&self, body: &'a [Stmt]) -> Effect<'a> {
        let mut any = Effect::default();
        each_stmt(body, &mut |stmt| if let Stmt::Assign { name, value, .. } = stmt {
            any.0.entry(name).or_insert_with(Loaned::unchanged).from.extend(self.lent(value));
        });
        any
    }

    fn lent(&self, value: &'a Expr) -> impl Iterator<Item = Lender<'a>> {
        lender(value).map(|name| (!self.declared.contains(name)).then_some(name)).into_iter()
    }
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

/// Every statement in `body`, also nested ones.
fn each_stmt<'a>(body: &'a [Stmt], f: &mut dyn FnMut(&'a Stmt)) {
    for stmt in body {
        f(stmt);
        match stmt {
            Stmt::StateWrite { body, .. } | Stmt::While { body, .. } | Stmt::Loop { body, .. }
            | Stmt::ForIn { body, .. } | Stmt::Block(body) | Stmt::Defer { body, .. }
            | Stmt::Recover { body, .. } | Stmt::UsingTelemetry { body, .. } => each_stmt(body, f),
            Stmt::For { init, update, body, .. } => {
                for stmt in [init, update].into_iter().flatten() { each_stmt(std::slice::from_ref(&**stmt), f); }
                each_stmt(body, f);
            }
            Stmt::Try { body, catch, finally, .. } => {
                each_stmt(body, f);
                if let Some((_, handler)) = catch { each_stmt(handler, f); }
                if let Some(cleanup) = finally { each_stmt(cleanup, f); }
            }
            Stmt::If { arms, otherwise, .. } => {
                for (_, body) in arms { each_stmt(body, f); }
                if let Some(body) = otherwise { each_stmt(body, f); }
            }
            Stmt::Match { arms, .. } => for arm in arms { each_stmt(&arm.body, f); },
            _ => {}
        }
    }
}
