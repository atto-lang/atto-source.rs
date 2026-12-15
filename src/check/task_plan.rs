//! Task state-machine planning for `susp` callables (atto.task.v1).
//!
//! The checker types a suspending body with the ordinary statement checker;
//! `await` appears as `TStmt::Suspend`. This planner flattens only the
//! statements that *must* be resumable — those containing a suspension, a
//! `return`, or a `break`/`continue` that leaves them — into a PC-addressed
//! step list. Every other statement stays an opaque `Run` segment emitted by
//! the ordinary emitter, so suspending callables keep the full admitted
//! language between suspension points.
//!
//! Every local (parameters included) lives in a fixed-size frame slot and is
//! reloaded on resume, so no value depends on a Wasm stack that a suspension
//! discarded. Constructs whose unwinding semantics need continuation-aware
//! cleanup (try/defer/recover, iterator loops, critical state scopes) are
//! rejected when a suspension or return crosses them.
use super::*;

/// Frame slots per task (parameters + locals); fixed so frames recycle.
pub const MAX_TASK_SLOTS: usize = 64;
pub(super) const MAX_TASK_STEPS: usize = 2048;

pub(crate) const TASK_FRAME_HEADER_BYTES: u32 = 40;
pub(crate) const TASK_SLOT_BYTES: u32 = 8;
pub(crate) const TASK_FRAME_BYTES: u32 =
    TASK_FRAME_HEADER_BYTES + TASK_SLOT_BYTES * MAX_TASK_SLOTS as u32;

pub(crate) const fn task_slot_offset(index: usize) -> Option<u32> {
    if index < MAX_TASK_SLOTS {
        Some(TASK_FRAME_HEADER_BYTES + TASK_SLOT_BYTES * index as u32)
    } else { None }
}

mod cleanup_slots;

struct LoopCx {
    breaks: Vec<usize>,
    continues: Vec<usize>,
}

struct Planner<'a> {
    f: &'a TFunc,
    steps: Vec<TTaskStep>,
    open_run: bool,
    loops: Vec<LoopCx>,
    pos: Pos,
}

pub(super) fn plan(f: &TFunc, function: u32, pos: Pos) -> R<TTask> {
    if f.params.len() + f.locals.len() > MAX_TASK_SLOTS {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", format!(
            "susp callable '{}' needs more than {MAX_TASK_SLOTS} frame slots", f.name)));
    }
    if requires_continuation_unwind(&f.body) && !scalar_cleanup_profile(f) {
        // Layout is a diagnostic preflight only; never admit suspended cleanup.
        let detail = match cleanup_slots::layout(f) {
            Ok(layout) => layout.summary(),
            Err(reason) => format!("candidate layout unavailable: {reason}"),
        };
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED", format!(
            "try/defer/recover in a susp callable needs continuation-aware unwind lowering; {detail}")));
    }
    let mut p = Planner { f, steps: Vec::new(), open_run: false, loops: Vec::new(), pos };
    p.block(&f.body)?;
    p.push(if f.ret == Type::Void { TTaskStep::Return(None) } else { TTaskStep::Unreachable });
    if p.steps.len() > MAX_TASK_STEPS {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", format!(
            "susp callable '{}' exceeds {MAX_TASK_STEPS} resumable steps", f.name)));
    }
    audit_steps(&p.steps).map_err(|why| Diagnostic::new(pos, "E_TASK_PLAN", why))?;
    Ok(TTask { function, steps: p.steps })
}

/// Validate the actual emitted step graph. Unbudgeted edges inside a turn
/// must advance strictly in PC order. Suspension and budgeted jumps are
/// allowed to terminate a turn; this does not bound opaque Run statements
/// or synchronous callees. A receive is legal only on a suspension's own
/// fallthrough, never as a direct branch target.
fn audit_steps(steps: &[TTaskStep]) -> Result<(), &'static str> {
    if steps.is_empty() || steps.len() > MAX_TASK_STEPS {
        return Err("invalid resumable step count");
    }
    for (pc, step) in steps.iter().enumerate() {
        let branch = |to: u32, budgeted: bool| -> Result<(), &'static str> {
            let target = to as usize;
            if target >= steps.len() { return Err("task branch outside step inventory"); }
            if !budgeted && target <= pc { return Err("unbudgeted non-forward task edge"); }
            if matches!(steps[target], TTaskStep::Receive { .. }) {
                return Err("task branch bypasses suspension receipt");
            }
            Ok(())
        };
        match step {
            TTaskStep::Run(body) => {
                if body.iter().any(needs_cooperative_loop) {
                    return Err("ordinary loop hidden in opaque task segment");
                }
            }
            TTaskStep::Guard { on_false, .. } => branch(*on_false, false)?,
            TTaskStep::Jump { to, back } => {
                branch(*to, *back)?;
                continue;
            }
            TTaskStep::Return(_) | TTaskStep::Unreachable => continue,
            TTaskStep::Receive { .. } => {
                if pc == 0 || !matches!(steps[pc-1], TTaskStep::Suspend(_)) {
                    return Err("task receive without preceding suspension");
                }
            }
            TTaskStep::Suspend(_) => {}
        }
        if pc + 1 >= steps.len() { return Err("task fallthrough outside step inventory"); }
    }
    Ok(())
}

#[cfg(test)]
mod step_graph_audit_tests {
    use super::*;
    fn scalar() -> TE { TE { e:TExpr::I64(1), ty:Type::Int } }
    #[test]
    fn actual_step_graph_rejects_bad_edges_and_unowned_receive() {
        let stop = TTaskStep::Return(None);
        let recv = TTaskStep::Receive { dest:0, ty:Type::Int };
        let suspend = TTaskStep::Suspend(TSuspend::Sleep(scalar()));
        assert!(audit_steps(&[suspend.clone(),recv.clone(),stop.clone()]).is_ok());
        assert!(audit_steps(&[TTaskStep::Jump{to:0,back:true},stop.clone()]).is_ok());
        for steps in [
            vec![],
            vec![TTaskStep::Jump{to:0,back:false},stop.clone()],
            vec![TTaskStep::Jump{to:2,back:true},stop.clone()],
            vec![TTaskStep::Guard{condition:scalar(),on_false:0},stop.clone()],
            vec![recv.clone(),stop.clone()],
            vec![TTaskStep::Jump{to:2,back:false},suspend.clone(),recv.clone(),stop.clone()],
            vec![TTaskStep::Run(vec![TStmt::Loop{cond:None,body:vec![],update:vec![]}]),stop.clone()],
            vec![suspend.clone()],
            vec![TTaskStep::Run(vec![])],
        ] { assert!(audit_steps(&steps).is_err()); }
    }
    #[test]
    fn exhaustively_check_small_jump_graphs() {
        let mut cases=0;
        for n in 1usize..=5 {
            for pc in 0..n {
                for target in 0..=n {
                    for back in [false,true] {
                        let mut steps=vec![TTaskStep::Return(None);n];
                        steps[pc]=TTaskStep::Jump{to:target as u32,back};
                        assert_eq!(audit_steps(&steps).is_ok(),target<n&&(back||target>pc));
                        cases+=1;
                    }
                }
            }
        }
        assert_eq!(cases,140);
        println!("TASK_STEP_GRAPH_AUDIT_PASS cases={cases}");
    }
}

impl Planner<'_> {
    fn push(&mut self, step: TTaskStep) -> usize {
        self.open_run = false;
        self.steps.push(step);
        self.steps.len() - 1
    }

    /// Current PC as a jump target: later code must not merge into a
    /// segment that started before the label.
    fn label(&mut self) -> u32 {
        self.open_run = false;
        self.steps.len() as u32
    }

    fn run(&mut self, s: &TStmt) {
        if self.open_run {
            if let Some(TTaskStep::Run(body)) = self.steps.last_mut() {
                body.push(s.clone());
                return;
            }
        }
        self.steps.push(TTaskStep::Run(vec![s.clone()]));
        self.open_run = true;
    }

    fn patch(&mut self, at: usize, target: u32) {
        match &mut self.steps[at] {
            TTaskStep::Guard { on_false, .. } => *on_false = target,
            TTaskStep::Jump { to, .. } => *to = target,
            _ => unreachable!("only guards and jumps are patched"),
        }
    }

    fn slot_type(&self, slot: u32) -> Type {
        let n = self.f.params.len() as u32;
        if slot < n { self.f.params[slot as usize] } else { self.f.locals[(slot - n) as usize] }
    }

    fn block(&mut self, body: &[TStmt]) -> R<()> {
        for s in body {
            self.stmt(s)?;
        }
        Ok(())
    }

    fn stmt(&mut self, s: &TStmt) -> R<()> {
        // Empty lexical blocks have no typed statements or cleanup obligations.
        // Do not allocate a dispatcher PC for an already complete void select.
        if matches!(s, TStmt::Block(body) if body.is_empty()) {
            return Ok(());
        }
        if !must_flatten(s) {
            self.run(s);
            return Ok(());
        }
        match s {
            TStmt::Suspend { op, dest } => {
                self.push(TTaskStep::Suspend(op.clone()));
                if let Some(dest) = *dest {
                    let ty = self.slot_type(dest);
                    self.push(TTaskStep::Receive { dest, ty });
                }
            }
            TStmt::Return(v) => { self.push(TTaskStep::Return(v.clone())); }
            TStmt::Block(b) => self.block(b)?,
            TStmt::If(arms, otherwise) => {
                let mut ends = Vec::new();
                for (condition, body) in arms {
                    let guard = self.push(TTaskStep::Guard { condition: condition.clone(), on_false: 0 });
                    self.block(body)?;
                    ends.push(self.push(TTaskStep::Jump { to: 0, back: false }));
                    let next = self.label();
                    self.patch(guard, next);
                }
                if let Some(body) = otherwise {
                    self.block(body)?;
                }
                let end = self.label();
                for j in ends { self.patch(j, end); }
            }
            TStmt::Loop { cond, body, update } => {
                let top = self.label();
                let guard = cond.as_ref().map(|c|
                    self.push(TTaskStep::Guard { condition: c.clone(), on_false: 0 }));
                self.loops.push(LoopCx { breaks: Vec::new(), continues: Vec::new() });
                self.block(body)?;
                let cont = self.label();
                self.block(update)?;
                self.push(TTaskStep::Jump { to: top, back: true });
                let end = self.label();
                let cx = self.loops.pop().expect("loop context");
                if let Some(g) = guard { self.patch(g, end); }
                for b in cx.breaks { self.patch(b, end); }
                for c in cx.continues { self.patch(c, cont); }
            }
            TStmt::Break | TStmt::Continue => {
                let at = self.push(TTaskStep::Jump { to: 0, back: matches!(s, TStmt::Continue) });
                let cx = self.loops.last_mut().ok_or_else(|| Diagnostic::new(self.pos, "E_UNSUPPORTED",
                    "break/continue crosses a construct that cannot be resumed"))?;
                if matches!(s, TStmt::Break) { cx.breaks.push(at) } else { cx.continues.push(at) }
            }
            TStmt::ForIn { .. } => return Err(Diagnostic::new(self.pos, "E_UNSUPPORTED",
                "await/return inside a generator for-in loop of a susp callable needs owned-iterator suspension")),
            TStmt::StateCriticalWrite(_) => return Err(Diagnostic::new(self.pos, "E_BORROW",
                "a critical state loan cannot cross await")),
            _ => return Err(Diagnostic::new(self.pos, "E_UNSUPPORTED",
                "await/return inside try/defer/recover of a susp callable is not lowered yet")),
        }
        Ok(())
    }
}

/// A statement must be split into resumable steps when it suspends, returns,
/// or branches out of itself.
fn must_flatten(s: &TStmt) -> bool {
    stmt_exists(std::slice::from_ref(s), &|t| matches!(t, TStmt::Suspend { .. } | TStmt::Return(_)))
        || escapes(s, 0) || needs_cooperative_loop(s)
}

// Ordinary loops inside a task must spend the same fuel as loops with
// explicit awaits. Do not split iterator or critical-state scopes: their
// owned iterator/lease lifetime still needs a separate suspension protocol.
fn needs_cooperative_loop(s: &TStmt) -> bool {
    match s {
        TStmt::Loop { .. } => true,
        TStmt::Block(b) => b.iter().any(needs_cooperative_loop),
        TStmt::If(arms, otherwise) =>
            arms.iter().any(|(_, b)| b.iter().any(needs_cooperative_loop))
            || otherwise.as_ref().is_some_and(|b| b.iter().any(needs_cooperative_loop)),
        _ => false,
    }
}

fn escapes(s: &TStmt, depth: u32) -> bool {
    match s {
        TStmt::Break | TStmt::Continue => depth == 0,
        TStmt::Loop { body, update, .. } =>
            body.iter().chain(update).any(|t| escapes(t, depth + 1)),
        TStmt::ForIn { body, .. } => body.iter().any(|t| escapes(t, depth + 1)),
        TStmt::If(arms, otherwise) =>
            arms.iter().any(|(_, b)| b.iter().any(|t| escapes(t, depth)))
                || otherwise.as_ref().is_some_and(|b| b.iter().any(|t| escapes(t, depth))),
        TStmt::Block(b) | TStmt::StateCriticalWrite(b) => b.iter().any(|t| escapes(t, depth)),
        TStmt::Try { body, catch, finally, .. } =>
            body.iter().chain(catch.iter().flatten()).chain(finally.iter().flatten())
                .any(|t| escapes(t, depth)),
        _ => false,
    }
}

// First persistent cleanup slice: no guest failure edges or dynamically
// repeated sites. Only explicitly captured identity-free scalars, literal
// timer requests and static print observations. General failure/recovery,
// actor receivers, owned values, child waits and arbitrary calls remain denied.
pub(super) fn scalar_cleanup_profile(f: &TFunc) -> bool {
    let Some(TStmt::UnwindFrame { msg, .. }) = f.body.first() else { return false; };
    if !matches!(f.body.last(), Some(TStmt::Return(_))) ||
        cleanup_slots::layout(f).is_err() ||
        !f.params.iter().chain(&f.locals).enumerate().all(|(index, t)|
            matches!(t, Type::Int | Type::Bool | Type::Float) ||
            (index == *msg as usize && *t == Type::Error))
    { return false; }
    // Only the reserved, unused pending-failure local is allowed to have
    // Error type. The scalar profile below admits no failure expressions,
    // recovery, Error captures or ordinary uses of an Error value.
    fn scalar(e: &TE) -> bool {
        matches!(e.ty, Type::Int | Type::Bool | Type::Float) &&
            matches!(&e.e, TExpr::I64(_) | TExpr::Bool(_) | TExpr::F64(_) | TExpr::Local(_))
    }
    let mut sites = 0;
    let mut sleeps = 0;
    for (i, stmt) in f.body[1..].iter().enumerate() {
        match stmt {
            TStmt::Set(_, value) if scalar(value) => {},
            TStmt::Defer { args, body, .. } if !args.is_empty() && !body.is_empty()
                && args.iter().all(|(_, value)| scalar(value)) &&
                body.iter().all(|s| matches!(s, TStmt::Expr(TE {
                    e:TExpr::Print { value, .. }, ..
                }) if scalar(value))) => { sites += 1; },
            TStmt::Suspend { op:TSuspend::Sleep(TE { e:TExpr::I64(ms), ty:Type::Int }), dest:None }
                if (0..=60_000).contains(ms) => { sleeps += 1; },
            TStmt::Return(value) if i + 2 == f.body.len() &&
                value.as_ref().is_none_or(scalar) => {},
            _ => return false,
        }
    }
    sites > 0 && sleeps > 0
}

// Keep the admission gate independent of the synthetic UnwindFrame marker.
// Until the continuation ABI implements cancellation and failure unwinding,
// no transformation may admit cleanup statements into an opaque Run segment.
fn requires_continuation_unwind(body: &[TStmt]) -> bool {
    stmt_exists(body, &|s| matches!(s,
        TStmt::UnwindFrame { .. } | TStmt::Try { .. } |
        TStmt::Defer { .. } | TStmt::Recover { .. } | TStmt::RecoverNext))
}

#[cfg(test)]
mod cleanup_admission_tests {
    use super::*;

    #[test]
    fn missing_marker_does_not_admit_nested_cleanup() {
        let pos = Pos { line: 1, col: 1 };
        let cases = [
            TStmt::Defer { flag: 0, args: vec![], body: vec![], pos },
            TStmt::Recover { flag: 0, args: vec![], body: vec![], pos },
            TStmt::Try { saved: 0, body: vec![], catch: None, finally: Some(vec![]), pos },
            TStmt::RecoverNext,
            TStmt::UnwindFrame { ret: None, saved: 0, msg: 1, kind: 2, pending: 3 },
        ];
        for s in cases {
            assert!(requires_continuation_unwind(&[s.clone()]));
            assert!(requires_continuation_unwind(&[TStmt::Block(vec![s])]));
        }
        assert!(!requires_continuation_unwind(&[TStmt::Return(None)]));
        assert!(!requires_continuation_unwind(&[TStmt::Block(vec![TStmt::Return(None)])]));
    }
}

#[cfg(test)]
mod persistent_cleanup_gate_tests {
    use super::*;
    #[test]
    fn well_formed_candidate_still_denied() {
        let pos = Pos { line: 1, col: 1 };
        let f = TFunc {
            name: "candidate".into(), params: vec![Type::Int], ret: Type::Int,
            locals: vec![Type::Int,Type::Bool,Type::Error,Type::Bool,Type::Bool,Type::Int,Type::Bool],
            body: vec![
                TStmt::UnwindFrame { ret: Some(1), saved:2, msg:3, kind:4, pending:5 },
                TStmt::Defer { flag:7, args:vec![(6,TE{e:TExpr::I64(42),ty:Type::Int})], body:vec![], pos }
            ]
        };
        assert!(cleanup_slots::layout(&f).is_ok());
        assert!(plan(&f, 0, pos).is_err());
    }
}

#[cfg(test)]
mod cleanup_slot_plan_tests {
    use super::*;

    fn candidate() -> TFunc {
        let pos = Pos { line: 1, col: 1 };
        TFunc {
            name: "candidate".into(), params: vec![Type::Int], ret: Type::Int,
            locals: vec![Type::Int, Type::Bool, Type::Error, Type::Bool, Type::Bool,
                         Type::Int, Type::Bool, Type::Bool],
            body: vec![
                TStmt::UnwindFrame { ret: Some(1), saved: 2, msg: 3, kind: 4, pending: 5 },
                TStmt::Defer { flag: 8, args: vec![
                    (6, TE { e: TExpr::I64(42), ty: Type::Int }),
                    (7, TE { e: TExpr::Bool(true), ty: Type::Bool }),
                ], body: vec![], pos },
            ],
        }
    }
    #[test]
    fn candidate_slots_are_typed_disjoint_and_within_budget() {
        let pos = Pos { line: 1, col: 1 };
        let f = candidate();
        assert!(cleanup_slots::layout(&f).is_ok());
        assert!(plan(&f, 0, pos).is_err(), "layout validity must not enable execution");
        for bad in [0, 1, 2, 7, 64, u32::MAX] {
            let mut f = candidate();
            if let TStmt::Defer { args, .. } = &mut f.body[1] { args[0].0 = bad; }
            assert!(cleanup_slots::layout(&f).is_err(), "bad capture slot {bad}");
        }
        let mut f = candidate();
        if let TStmt::Defer { flag, .. } = &mut f.body[1] { *flag = 7; }
        assert!(cleanup_slots::layout(&f).is_err(), "activation aliases capture");
    }
}

#[cfg(test)]
mod frame_geometry_recovery_tests {
    use super::*;
    #[test]
    fn every_slot_is_aligned_disjoint_and_in_frame() {
        let mut previous_end = TASK_FRAME_HEADER_BYTES;
        for index in 0..MAX_TASK_SLOTS {
            let offset = task_slot_offset(index).unwrap();
            assert_eq!(offset, previous_end);
            assert_eq!(offset % TASK_SLOT_BYTES, 0);
            previous_end = offset + TASK_SLOT_BYTES;
            assert!(previous_end <= TASK_FRAME_BYTES);
        }
        assert_eq!(previous_end, TASK_FRAME_BYTES);
        assert_eq!(task_slot_offset(MAX_TASK_SLOTS), None);
        assert_eq!(task_slot_offset(usize::MAX), None);
    }
}
