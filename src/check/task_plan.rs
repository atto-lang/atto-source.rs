//! Task state-machine planning for `susp` callables (atto.task.v1).
//!
//! The checker types a suspending body with the ordinary statement checker;
//! `await` appears as `TStmt::Suspend`. This planner flattens only the
//! statements that *must* be resumable — those containing a suspension, a
//! `return`, a `break`/`continue` that leaves them, or ordinary loops in
//! scalar frames requiring scheduler back-edge fuel — into a PC-addressed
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
    // Fail closed on the operations themselves, not just on the frontend's
    // unwind-frame marker. A transformed typed body must not reach resume
    // emission with a registration whose retirement the task ABI cannot run.
    if stmt_exists(&f.body, &|s| matches!(s,
        TStmt::UnwindFrame { .. } | TStmt::Defer { .. } |
        TStmt::Recover { .. } | TStmt::RecoverNext | TStmt::Try { .. })) {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
            "try/defer/recover in a susp callable needs continuation-aware unwind lowering"));
    }
    let mut p = Planner { f, steps: Vec::new(), open_run: false, loops: Vec::new(), pos };
    p.block(&f.body)?;
    p.push(if f.ret == Type::Void { TTaskStep::Return(None) } else { TTaskStep::Unreachable });
    if p.steps.len() > MAX_TASK_STEPS {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", format!(
            "susp callable '{}' exceeds {MAX_TASK_STEPS} resumable steps", f.name)));
    }
    Ok(TTask { function, steps: p.steps })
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
        // A plain scalar task loop must consume dispatcher back-edge fuel
        // even when its body contains no explicit await. Keep opaque scopes
        // (critical state, iterators, cleanup) and non-scalar frames on the
        // existing path; the work-bound verifier still rejects opaque work.
        let scalar_frame = self.f.params.iter().chain(&self.f.locals)
            .all(|t| matches!(t, Type::Int | Type::Bool | Type::Float | Type::Void));
        if !must_flatten(s) && !(scalar_frame && contains_plain_loop(s)) {
            self.run(s);
            return Ok(());
        }
        match s {
            TStmt::Suspend { op: TSuspend::ReadyInt(value), dest } => {
                // A ready value is not a host result or a Future handle.
                // No Receive step: the already-computed value survives in its slot.
                self.push(TTaskStep::ReadyInt { value: value.clone(), dest: *dest });
            }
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
        || escapes(s, 0)
}

// Descend only through ordinary structural statements. In particular, do
// not split a critical-state or iterator scope just because it has a loop.
fn contains_plain_loop(s: &TStmt) -> bool {
    match s {
        TStmt::Loop { .. } => true,
        TStmt::Block(body) => body.iter().any(contains_plain_loop),
        TStmt::If(arms, otherwise) => arms.iter().any(|(_, b)| b.iter().any(contains_plain_loop))
            || otherwise.as_ref().is_some_and(|b| b.iter().any(contains_plain_loop)),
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

#[cfg(test)]
mod cleanup_admission_tests {
    use super::*;

    #[test]
    fn typed_task_rejects_cleanup_even_without_unwind_marker() {
        let pos = Pos { line: 1, col: 1 };
        for statement in [
            TStmt::Defer { flag: 0, args: vec![], body: vec![], pos },
            TStmt::Recover { flag: 0, args: vec![], body: vec![], pos },
            TStmt::RecoverNext,
            TStmt::Try { saved: 0, body: vec![], catch: None, finally: Some(vec![]), pos },
        ] {
            for body in [vec![statement.clone()], vec![TStmt::Block(vec![statement])]] {
                let f = TFunc { name: "cleanup".into(), params: vec![],
                    locals: vec![Type::Bool], ret: Type::Void, body };
                assert_eq!(plan(&f, 0, pos).unwrap_err().code, "E_UNSUPPORTED");
            }
        }
        let f = TFunc { name: "plain".into(), params: vec![],
            locals: vec![], ret: Type::Void, body: vec![TStmt::Return(None)] };
        assert!(plan(&f, 0, pos).is_ok());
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

#[cfg(test)]
mod ready_fuel_recovery_tests {
    use super::*;
    #[test]
    fn ready_integer_has_no_host_receive_step() {
        let f = TFunc { name: "ready".into(), params: vec![],
            locals: vec![Type::Int], ret: Type::Int, body: vec![
                TStmt::Suspend { op: TSuspend::ReadyInt(TE { e: TExpr::I64(42), ty: Type::Int }), dest: Some(0) },
                TStmt::Return(Some(TE { e: TExpr::Local(0), ty: Type::Int })),
            ] };
        let task = plan(&f, 0, Pos::default()).unwrap();
        assert!(matches!(&task.steps[0], TTaskStep::ReadyInt { dest: Some(0), .. }));
        assert!(!task.steps.iter().any(|s| matches!(s, TTaskStep::Receive { .. })));
        assert!(matches!(&task.steps[1], TTaskStep::Return(Some(_))));
    }
    #[test]
    fn ordinary_scalar_loop_has_cooperative_back_edge() {
        let f = TFunc { name: "loop_fuel".into(), params: vec![],
            locals: vec![Type::Int], ret: Type::Void, body: vec![
                TStmt::Loop { cond: Some(TE { e: TExpr::Bool(true), ty: Type::Bool }),
                    body: vec![TStmt::Set(0, TE { e: TExpr::I64(1), ty: Type::Int })], update: vec![] },
                TStmt::Return(None),
            ] };
        let task = plan(&f, 0, Pos::default()).unwrap();
        assert!(task.steps.iter().any(|s| matches!(s, TTaskStep::Jump { back: true, .. })));
    }
}
