//! Trusted-host receive admission ledger; not guest execution or a carrier scheduler.
//! Caller serializes transitions and independently authenticates physical returns,
//! producer wake authority, and cleanup. Tickets are replay fences, not credentials.
//! Fixed capacity; no memory allocation in admission/transition methods.
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_GATE: AtomicU64 = AtomicU64::new(1);
fn next_gate(counter: &AtomicU64) -> Result<u64, Error> {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1).ok_or(Error::Exhausted)?;
        match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(current),
            Err(actual) => current = actual,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Data,
    Method,
    Task,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Concurrent,
    Serial,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidConfig,
    Fenced,
    Capacity,
    Exhausted,
    Stale,
    WrongPhase,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Invocation {
    gate: u64,
    actor: u64,
    incarnation: u64,
    id: u64,
    slot: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    invocation: Invocation,
    sequence: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wait {
    invocation: Invocation,
    sequence: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Ready,
    Running(Turn),
    Parking(Turn, Wait, bool),
    Parked(Wait),
    CleanupReady,
    Cleaning(Turn),
    Quarantined,
}
#[derive(Clone, Copy, Debug)]
struct Entry {
    ticket: Invocation,
    kind: Kind,
    phase: Phase,
    cancelled: bool,
}

/// Opaque, process-local tokens. Only the trusted owner may confirm returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replacement {
    gate: u64,
    sequence: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin {
    invocation: Invocation,
    sequence: u64,
}

/// A gate belongs to one authenticated local incarnation. The external owner
/// must enforce unique durable incarnation authority across processes/restore.
pub struct Admission<const N: usize> {
    gate: u64,
    actor: u64,
    incarnation: u64,
    mode: Mode,
    data_limit: usize,
    method_limit: usize,
    task_limit: usize,
    carriers: usize,
    next: u64,
    fenced: bool,
    generation: u64,
    replacing: Option<Replacement>,
    pins: [Option<Pin>; N],
    slots: [Option<Entry>; N],
}
impl<const N: usize> Admission<N> {
    pub fn new(
        actor: u64,
        incarnation: u64,
        mode: Mode,
        data_limit: usize,
        method_limit: usize,
    ) -> Result<Self, Error> {
        Self::with_limits(
            actor,
            incarnation,
            mode,
            data_limit,
            method_limit,
            0,
            if mode == Mode::Serial { 1 } else { N },
        )
    }
    /// Tasks use their own logical quota but share execution and cleanup capacity.
    /// The supervisor supplies parent linkage and authenticates task creation.
    pub fn with_limits(
        actor: u64,
        incarnation: u64,
        mode: Mode,
        data_limit: usize,
        method_limit: usize,
        task_limit: usize,
        carriers: usize,
    ) -> Result<Self, Error> {
        if carriers == 0
            || carriers > N
            || (mode == Mode::Serial && carriers != 1)
            || actor == 0
            || incarnation == 0
            || data_limit == 0
            || (mode == Mode::Serial && data_limit != 1)
            || data_limit
                .checked_add(method_limit)
                .and_then(|n| n.checked_add(task_limit))
                .filter(|n| *n <= N)
                .is_none()
        {
            return Err(Error::InvalidConfig);
        }
        let gate = next_gate(&NEXT_GATE)?;
        Ok(Self {
            gate,
            actor,
            incarnation,
            mode,
            data_limit,
            method_limit,
            task_limit,
            carriers,
            next: 0,
            fenced: false,
            generation: 1,
            replacing: None,
            pins: [None; N],
            slots: [None; N],
        })
    }
    fn issue(&mut self) -> Result<u64, Error> {
        self.next = self.next.checked_add(1).ok_or(Error::Exhausted)?;
        Ok(self.next)
    }
    fn entry(&self, t: Invocation) -> Result<Entry, Error> {
        self.slots
            .get(t.slot)
            .copied()
            .flatten()
            .filter(|e| e.ticket == t)
            .ok_or(Error::Stale)
    }
    fn set(&mut self, t: Invocation, e: Entry) {
        self.slots[t.slot] = Some(e);
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn live(&self, kind: Kind) -> usize {
        self.slots
            .iter()
            .flatten()
            .filter(|e| e.kind == kind)
            .count()
    }
    pub fn admit(&mut self, kind: Kind) -> Result<Invocation, Error> {
        if self.fenced || self.replacing.is_some() {
            return Err(Error::Fenced);
        }
        let limit = match kind {
            Kind::Data => self.data_limit,
            Kind::Method => self.method_limit,
            Kind::Task => self.task_limit,
        };
        if self.live(kind) >= limit {
            return Err(Error::Capacity);
        }
        let slot = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let t = Invocation {
            gate: self.gate,
            actor: self.actor,
            incarnation: self.incarnation,
            id: self.issue()?,
            slot,
        };
        self.set(
            t,
            Entry {
                ticket: t,
                kind,
                phase: Phase::Ready,
                cancelled: false,
            },
        );
        Ok(t)
    }
    // D4 counts physical execution across lanes, including the unwind
    // between wait publication and return. Suspended frames retain only quota.
    fn check_carrier(&self) -> Result<(), Error> {
        if self
            .slots
            .iter()
            .flatten()
            .filter(|e| {
                matches!(
                    e.phase,
                    Phase::Running(_) | Phase::Parking(..) | Phase::Cleaning(_)
                )
            })
            .count()
            >= self.carriers
        {
            return Err(Error::Capacity);
        }
        Ok(())
    }
    /// Caller separately acquires a physical worker and any required state loans.
    pub fn begin(&mut self, t: Invocation) -> Result<Turn, Error> {
        let mut e = self.entry(t)?;
        if e.phase != Phase::Ready {
            return Err(Error::WrongPhase);
        }
        self.check_carrier()?;
        let turn = Turn {
            invocation: t,
            sequence: self.issue()?,
        };
        e.phase = Phase::Running(turn);
        self.set(t, e);
        Ok(turn)
    }
    /// Prepare wait before the physical turn returns; a producer may signal early.
    pub fn prepare_wait(&mut self, turn: Turn) -> Result<Wait, Error> {
        let t = turn.invocation;
        let mut e = self.entry(t)?;
        if e.phase != Phase::Running(turn) {
            return Err(Error::WrongPhase);
        }
        let wait = Wait {
            invocation: t,
            sequence: self.issue()?,
        };
        e.phase = Phase::Parking(turn, wait, false);
        self.set(t, e);
        Ok(wait)
    }
    /// Does not execute guest or return physical capacity.
    pub fn wake(&mut self, wait: Wait) -> Result<(), Error> {
        let t = wait.invocation;
        let mut e = self.entry(t)?;
        if e.cancelled {
            return Err(Error::WrongPhase);
        }
        e.phase = match e.phase {
            Phase::Parking(turn, pending, false) if pending == wait => {
                Phase::Parking(turn, wait, true)
            }
            Phase::Parked(pending) if pending == wait => Phase::Ready,
            _ => return Err(Error::WrongPhase),
        };
        self.set(t, e);
        Ok(())
    }
    /// Trusted callback only: exact physical turn has returned.
    pub fn confirm_park_returned(&mut self, turn: Turn) -> Result<(), Error> {
        let t = turn.invocation;
        let mut e = self.entry(t)?;
        let Phase::Parking(active, wait, woken) = e.phase else {
            return Err(Error::WrongPhase);
        };
        if active != turn {
            return Err(Error::WrongPhase);
        }
        e.phase = if e.cancelled {
            Phase::CleanupReady
        } else if woken {
            Phase::Ready
        } else {
            Phase::Parked(wait)
        };
        self.set(t, e);
        Ok(())
    }
    /// Logical request only; running/parking turns still own their physical debt.
    pub fn cancel(&mut self, t: Invocation) -> Result<(), Error> {
        let mut e = self.entry(t)?;
        Self::mark_cancelled(&mut e);
        self.set(t, e);
        Ok(())
    }
    fn mark_cancelled(e: &mut Entry) {
        e.cancelled = true;
        if matches!(e.phase, Phase::Ready | Phase::Parked(_)) {
            e.phase = Phase::CleanupReady;
        }
    }
    /// STOP is idempotent. No slot is released by this transition.
    pub fn stop(&mut self) {
        self.fence();
        for e in self.slots.iter_mut().flatten() {
            Self::mark_cancelled(e);
        }
    }
    /// Trusted terminal physical return, normal or cancelled. Cleanup remains owed.
    pub fn finish_turn(&mut self, turn: Turn) -> Result<(), Error> {
        let t = turn.invocation;
        let mut e = self.entry(t)?;
        if e.phase != Phase::Running(turn) {
            return Err(Error::WrongPhase);
        }
        e.phase = Phase::CleanupReady;
        self.set(t, e);
        Ok(())
    }
    pub fn begin_cleanup(&mut self, t: Invocation) -> Result<Turn, Error> {
        let mut e = self.entry(t)?;
        if self.pins.iter().flatten().any(|p| p.invocation == t) {
            return Err(Error::WrongPhase);
        }
        if e.phase != Phase::CleanupReady {
            return Err(Error::WrongPhase);
        }
        self.check_carrier()?;
        let turn = Turn {
            invocation: t,
            sequence: self.issue()?,
        };
        e.phase = Phase::Cleaning(turn);
        self.set(t, e);
        Ok(turn)
    }
    /// Trusted physical cleanup return. Uncertain/failed destruction quarantines
    /// the slot and retains its debt; never retries an ambiguous destruction.
    pub fn finish_cleanup(&mut self, turn: Turn, proven_retired: bool) -> Result<(), Error> {
        let t = turn.invocation;
        let mut e = self.entry(t)?;
        if e.phase != Phase::Cleaning(turn) {
            return Err(Error::WrongPhase);
        }
        if proven_retired {
            self.slots[t.slot] = None;
        } else {
            e.phase = Phase::Quarantined;
            self.set(t, e);
        }
        Ok(())
    }
    /// Register before publishing a callback, child or foreign job. Existing
    /// turns may acquire pins during drain. Capacity failure forbids dispatch.
    pub fn pin(&mut self, turn: Turn) -> Result<Pin, Error> {
        let invocation = turn.invocation;
        let e = self.entry(invocation)?;
        if self.fenced || e.cancelled || e.phase != Phase::Running(turn) {
            return Err(Error::WrongPhase);
        }
        let slot = self
            .pins
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let pin = Pin {
            invocation,
            sequence: self.issue()?,
        };
        self.pins[slot] = Some(pin);
        Ok(pin)
    }
    /// Confirm physical return, never merely a cancellation or timeout.
    pub fn unpin_returned(&mut self, pin: Pin) -> Result<(), Error> {
        let slot = self
            .pins
            .iter()
            .position(|p| *p == Some(pin))
            .ok_or(Error::Stale)?;
        self.pins[slot] = None;
        Ok(())
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Stage only a validated image. The host serializes publication and
    /// checks external authority, CONTROL and image compatibility separately.
    pub fn begin_replacement(&mut self, expected: u64) -> Result<Replacement, Error> {
        if self.fenced {
            return Err(Error::Fenced);
        }
        if self.generation != expected {
            return Err(Error::Stale);
        }
        if self.replacing.is_some() {
            return Err(Error::WrongPhase);
        }
        self.generation.checked_add(1).ok_or(Error::Exhausted)?;
        let op = Replacement {
            gate: self.gate,
            sequence: self.issue()?,
        };
        self.replacing = Some(op);
        Ok(op)
    }
    fn validate_op(&self, op: Replacement) -> Result<(), Error> {
        if self.fenced {
            return Err(Error::Fenced);
        }
        if self.replacing != Some(op) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    pub fn abort_replacement(&mut self, op: Replacement) -> Result<(), Error> {
        self.validate_op(op)?;
        self.replacing = None;
        Ok(())
    }
    fn drained(&self) -> bool {
        self.slots.iter().all(Option::is_none) && self.pins.iter().all(Option::is_none)
    }
    /// Call under the same owner lock as infallible image publication.
    /// Does not authorize unloading other instances' shared image references.
    pub fn commit_replacement(&mut self, op: Replacement) -> Result<u64, Error> {
        self.validate_op(op)?;
        if !self.drained() {
            return Err(Error::WrongPhase);
        }
        self.generation = self.generation.checked_add(1).ok_or(Error::Exhausted)?;
        self.replacing = None;
        Ok(self.generation)
    }
    /// Fence new work; existing invocations may drain. STOP must separately cancel
    /// live work and revoke external ingress. This is not a durable fence.
    pub fn fence(&mut self) {
        self.fenced = true;
        self.replacing = None;
    }
    /// Necessary, never sufficient, condition for quiescent durable checkpoint.
    pub fn checkpoint_ready(&self) -> bool {
        self.fenced && self.drained()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn drain<const N: usize>(g: &mut Admission<N>, t: Invocation) {
        let c = g.begin_cleanup(t).unwrap();
        g.finish_cleanup(c, true).unwrap();
        assert_eq!(g.finish_cleanup(c, true), Err(Error::Stale));
    }
    #[test]
    fn a_live_task_and_its_pin_hold_back_a_replacement() {
        let mut g = Admission::<2>::with_limits(1, 1, Mode::Serial, 1, 0, 1, 1).unwrap();
        let task = g.admit(Kind::Task).unwrap();
        let turn = g.begin(task).unwrap();
        let pin = g.pin(turn).unwrap();
        let op = g.begin_replacement(1).unwrap();
        for kind in [Kind::Data, Kind::Task] {
            assert_eq!(g.admit(kind), Err(Error::Fenced));
        }
        g.finish_turn(turn).unwrap();
        assert_eq!(g.begin_cleanup(task), Err(Error::WrongPhase));
        g.unpin_returned(pin).unwrap();
        assert_eq!(g.commit_replacement(op), Err(Error::WrongPhase));
        let cleanup = g.begin_cleanup(task).unwrap();
        g.finish_cleanup(cleanup, true).unwrap();
        assert_eq!(g.commit_replacement(op), Ok(2));
        assert!(g.admit(Kind::Data).is_ok());
    }
    #[test]
    fn serial_reserves_data_during_wait_but_not_method_lane() {
        let mut g = Admission::<2>::new(1, 1, Mode::Serial, 1, 1).unwrap();
        let t = g.admit(Kind::Data).unwrap();
        let turn = g.begin(t).unwrap();
        let w = g.prepare_wait(turn).unwrap();
        assert_eq!(g.admit(Kind::Data), Err(Error::Capacity));
        let m = g.admit(Kind::Method).unwrap();
        assert_eq!(g.begin(m), Err(Error::Capacity));
        g.wake(w).unwrap(); // early signal cannot enter before physical return
        assert_eq!(g.wake(w), Err(Error::WrongPhase));
        assert_eq!(g.begin(t), Err(Error::WrongPhase));
        g.confirm_park_returned(turn).unwrap();
        let mt = g.begin(m).unwrap();
        assert_eq!(g.begin(t), Err(Error::Capacity));
        g.finish_turn(mt).unwrap();
        let cleanup = g.begin_cleanup(m).unwrap();
        assert_eq!(g.begin(t), Err(Error::Capacity));
        g.finish_cleanup(cleanup, true).unwrap();
        let turn2 = g.begin(t).unwrap();
        let w2 = g.prepare_wait(turn2).unwrap();
        assert_ne!(w, w2);
        assert_eq!(g.wake(w), Err(Error::WrongPhase));
        assert_eq!(g.confirm_park_returned(turn), Err(Error::WrongPhase));
        g.confirm_park_returned(turn2).unwrap();
        g.wake(w2).unwrap();
        let turn3 = g.begin(t).unwrap();
        assert_eq!(g.finish_turn(turn2), Err(Error::WrongPhase));
        g.finish_turn(turn3).unwrap();
        drain(&mut g, t);
        assert!(g.admit(Kind::Data).is_ok());
    }
    #[test]
    fn concurrent_two_live_and_stale_slot_reuse() {
        let mut g = Admission::<2>::new(1, 1, Mode::Concurrent, 2, 0).unwrap();
        let a = g.admit(Kind::Data).unwrap();
        let b = g.admit(Kind::Data).unwrap();
        let at = g.begin(a).unwrap();
        let bt = g.begin(b).unwrap();
        assert_eq!(g.live(Kind::Data), 2);
        g.finish_turn(at).unwrap();
        drain(&mut g, a);
        let c = g.admit(Kind::Data).unwrap();
        assert_eq!(a.slot, c.slot);
        assert_eq!(g.cancel(a), Err(Error::Stale));
        assert_eq!(g.finish_turn(at), Err(Error::Stale));
        assert_eq!(g.live(Kind::Data), 2);
        g.finish_turn(bt).unwrap();
        drain(&mut g, b);
        g.cancel(c).unwrap();
        drain(&mut g, c);
        g.fence();
        assert!(g.checkpoint_ready());
        let mut restored = Admission::<2>::new(1, 2, Mode::Concurrent, 2, 0).unwrap();
        let d = restored.admit(Kind::Data).unwrap();
        assert_eq!(restored.cancel(a), Err(Error::Stale));
        assert_eq!(restored.cancel(c), Err(Error::Stale));
        assert_eq!(restored.live(Kind::Data), 1);
        assert_ne!(d, c);
    }
    #[test]
    fn cancellation_never_frees_live_or_uncertain_cleanup() {
        let mut g = Admission::<1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let t = g.admit(Kind::Data).unwrap();
        let turn = g.begin(t).unwrap();
        let w = g.prepare_wait(turn).unwrap();
        g.cancel(t).unwrap();
        assert_eq!(g.wake(w), Err(Error::WrongPhase));
        assert_eq!(g.begin_cleanup(t), Err(Error::WrongPhase));
        g.fence();
        assert!(!g.checkpoint_ready());
        g.confirm_park_returned(turn).unwrap();
        let c = g.begin_cleanup(t).unwrap();
        assert_eq!(g.finish_cleanup(turn, true), Err(Error::WrongPhase));
        g.finish_cleanup(c, false).unwrap();
        assert_eq!(g.finish_cleanup(c, true), Err(Error::WrongPhase));
        assert_eq!(g.begin_cleanup(t), Err(Error::WrongPhase));
        assert_eq!(g.live(Kind::Data), 1);
        assert!(!g.checkpoint_ready());
        assert_eq!(g.admit(Kind::Data), Err(Error::Fenced));
    }
    #[test]
    fn cancellation_after_early_wake_and_running_return_drains_once() {
        let mut g = Admission::<1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let t = g.admit(Kind::Data).unwrap();
        let turn = g.begin(t).unwrap();
        let w = g.prepare_wait(turn).unwrap();
        g.wake(w).unwrap();
        g.cancel(t).unwrap();
        g.confirm_park_returned(turn).unwrap();
        assert_eq!(g.begin(t), Err(Error::WrongPhase));
        assert_eq!(g.wake(w), Err(Error::WrongPhase));
        assert_eq!(g.admit(Kind::Data), Err(Error::Capacity));
        drain(&mut g, t);
        let t2 = g.admit(Kind::Data).unwrap();
        let turn2 = g.begin(t2).unwrap();
        g.cancel(t2).unwrap();
        assert_eq!(g.begin_cleanup(t2), Err(Error::WrongPhase));
        g.finish_turn(turn2).unwrap();
        drain(&mut g, t2);
        g.fence();
        assert!(g.checkpoint_ready());
    }
    #[test]
    fn gate_counter_exhaustion_is_nonwrapping() {
        let local = AtomicU64::new(u64::MAX - 1);
        assert_eq!(next_gate(&local), Ok(u64::MAX - 1));
        assert_eq!(next_gate(&local), Err(Error::Exhausted));
        assert_eq!(local.load(Ordering::Relaxed), u64::MAX);
    }
    #[test]
    fn checked_exhaustion_and_foreign_gate() {
        assert!(Admission::<2>::new(1, 1, Mode::Serial, 2, 0).is_err());
        let mut a = Admission::<1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let mut b = Admission::<1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let t = a.admit(Kind::Data).unwrap();
        let _ = b.admit(Kind::Data).unwrap();
        assert_eq!(b.cancel(t), Err(Error::Stale));
        a.next = u64::MAX;
        assert_eq!(a.begin(t), Err(Error::Exhausted));
        assert_eq!(a.live(Kind::Data), 1);
        assert_eq!(a.entry(t).unwrap().phase, Phase::Ready);
    }

    #[test]
    fn replacement_waits_for_both_lanes_and_physical_debt() {
        for mode in [Mode::Serial, Mode::Concurrent] {
            let mut g = Admission::<2>::new(7, 1, mode, 1, 1).unwrap();
            let t = g.admit(Kind::Data).unwrap();
            let m = g.admit(Kind::Method).unwrap();
            let turn = g.begin(t).unwrap();
            let op = g.begin_replacement(1).unwrap();
            assert_eq!(g.admit(Kind::Data), Err(Error::Fenced));
            let a = g.pin(turn).unwrap();
            let b = g.pin(turn).unwrap();
            assert_eq!(g.pin(turn), Err(Error::Capacity));
            let w = g.prepare_wait(turn).unwrap();
            g.cancel(t).unwrap();
            assert!(g.wake(w).is_err());
            g.confirm_park_returned(turn).unwrap();
            g.unpin_returned(a).unwrap();
            assert_eq!(g.unpin_returned(a), Err(Error::Stale));
            assert_eq!(g.begin_cleanup(t), Err(Error::WrongPhase));
            assert_eq!(g.commit_replacement(op), Err(Error::WrongPhase));
            g.unpin_returned(b).unwrap();
            drain(&mut g, t);
            assert_eq!(g.commit_replacement(op), Err(Error::WrongPhase));
            g.cancel(m).unwrap();
            drain(&mut g, m);
            assert_eq!(g.commit_replacement(op), Ok(2));
            assert_eq!(g.commit_replacement(op), Err(Error::Stale));
            assert_eq!(g.begin_replacement(1), Err(Error::Stale));
            assert!(g.admit(Kind::Data).is_ok());
            assert_eq!(g.wake(w), Err(Error::Stale));
        }
    }
    #[test]
    fn stop_dominates_abort_and_replayed_operations() {
        let mut g = Admission::<1>::new(1, 1, Mode::Concurrent, 1, 0).unwrap();
        let mut other = Admission::<1>::new(1, 1, Mode::Concurrent, 1, 0).unwrap();
        let foreign = other.begin_replacement(1).unwrap();
        let old = g.begin_replacement(1).unwrap();
        assert_eq!(g.abort_replacement(foreign), Err(Error::Stale));
        g.abort_replacement(old).unwrap();
        let op = g.begin_replacement(1).unwrap();
        assert_eq!(g.commit_replacement(old), Err(Error::Stale));
        g.fence();
        assert_eq!(g.abort_replacement(op), Err(Error::Fenced));
        assert_eq!(g.commit_replacement(op), Err(Error::Fenced));
        assert_eq!(g.admit(Kind::Data), Err(Error::Fenced));
        assert!(g.checkpoint_ready());
    }
    #[test]
    fn uncertain_cleanup_and_generation_exhaustion_fail_closed() {
        let mut g = Admission::<1>::new(1, 1, Mode::Concurrent, 1, 0).unwrap();
        let t = g.admit(Kind::Data).unwrap();
        g.cancel(t).unwrap();
        let cleanup = g.begin_cleanup(t).unwrap();
        g.finish_cleanup(cleanup, false).unwrap();
        let op = g.begin_replacement(1).unwrap();
        assert_eq!(g.commit_replacement(op), Err(Error::WrongPhase));
        g.abort_replacement(op).unwrap();
        g.generation = u64::MAX;
        assert_eq!(g.begin_replacement(u64::MAX), Err(Error::Exhausted));
        assert_eq!(g.generation(), u64::MAX);
        g.fence();
        assert!(!g.checkpoint_ready());
    }
}

/// Trusted single-owner adapter for one supervisor-actor and its fixed child
/// slots. Slots cannot be reused during this adapter's lifetime. The parent
/// authenticates the stream and assigns contiguous notice IDs starting at 1.
/// This models local decisions only. Dispatch, persistent acknowledgements,
/// schema validation and authority checks belong to the embedding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailurePolicy {
    Escalate,
    RestartWithinBudget,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decision {
    pub notice: u64,
    pub child: usize,
    pub generation: u64,
    pub restart: bool,
}
pub struct SupervisorActor<const N: usize, const C: usize, const Q: usize> {
    gate: Admission<N>,
    remaining: [u32; C],
    pending: std::collections::VecDeque<(u64, usize)>,
    last: u64,
    policy: FailurePolicy,
    staged: Option<(Replacement, FailurePolicy)>,
}
impl<const N: usize, const C: usize, const Q: usize> SupervisorActor<N, C, Q> {
    pub fn new(
        actor: u64,
        incarnation: u64,
        mode: Mode,
        budgets: [u32; C],
        policy: FailurePolicy,
    ) -> Result<Self, Error> {
        if C == 0 || Q == 0 {
            return Err(Error::InvalidConfig);
        }
        let limit = if mode == Mode::Serial { 1 } else { N };
        Ok(Self {
            gate: Admission::new(actor, incarnation, mode, limit, 0)?,
            remaining: budgets,
            pending: std::collections::VecDeque::new(),
            last: 0,
            policy,
            staged: None,
        })
    }
    /// The caller retains an unaccepted notice and must retry on capacity.
    pub fn record_failure(&mut self, notice: u64, child: usize) -> Result<(), Error> {
        if self.gate.fenced {
            return Err(Error::Fenced);
        }
        if child >= C || self.last.checked_add(1) != Some(notice) {
            return Err(Error::Stale);
        }
        if self.pending.len() >= Q {
            return Err(Error::Capacity);
        }
        self.pending.try_reserve(1).map_err(|_| Error::Capacity)?;
        self.pending.push_back((notice, child));
        self.last = notice;
        Ok(())
    }
    pub fn decide(&mut self) -> Result<Option<Decision>, Error> {
        if self.gate.fenced || self.staged.is_some() {
            return Err(Error::Fenced);
        }
        let Some((notice, child)) = self.pending.pop_front() else {
            return Ok(None);
        };
        let restart =
            self.policy == FailurePolicy::RestartWithinBudget && self.remaining[child] > 0;
        if restart {
            self.remaining[child] -= 1;
        }
        Ok(Some(Decision {
            notice,
            child,
            restart,
            generation: self.gate.generation(),
        }))
    }
    pub fn stage(&mut self, expected: u64, policy: FailurePolicy) -> Result<Replacement, Error> {
        let op = self.gate.begin_replacement(expected)?;
        self.staged = Some((op, policy));
        Ok(op)
    }
    pub fn publish(&mut self, op: Replacement) -> Result<u64, Error> {
        let (active, policy) = self.staged.ok_or(Error::Stale)?;
        if active != op {
            return Err(Error::Stale);
        }
        let generation = self.gate.commit_replacement(op)?;
        self.policy = policy;
        self.staged = None;
        Ok(generation)
    }
    pub fn abort(&mut self, op: Replacement) -> Result<(), Error> {
        self.gate.abort_replacement(op)?;
        self.staged = None;
        Ok(())
    }
    pub fn stop(&mut self) {
        self.gate.fence();
        self.staged = None;
    }
    pub fn begin_data(&mut self) -> Result<Invocation, Error> {
        self.gate.admit(Kind::Data)
    }
    pub fn cancel_data(&mut self, t: Invocation) -> Result<(), Error> {
        self.gate.cancel(t)
    }
    pub fn dispatch(&mut self, t: Invocation) -> Result<Turn, Error> {
        self.gate.begin(t)
    }
    pub fn returned(&mut self, turn: Turn) -> Result<(), Error> {
        self.gate.finish_turn(turn)
    }
    pub fn cleanup(&mut self, t: Invocation) -> Result<Turn, Error> {
        self.gate.begin_cleanup(t)
    }
    pub fn retired(&mut self, turn: Turn, proven: bool) -> Result<(), Error> {
        self.gate.finish_cleanup(turn, proven)
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    use FailurePolicy::*;
    #[test]
    fn child_runs_across_policy_cutover_and_notices_survive() {
        let mut s = SupervisorActor::<2, 1, 1>::new(1, 1, Mode::Concurrent, [1], Escalate).unwrap();
        let t = s.begin_data().unwrap();
        let turn = s.dispatch(t).unwrap();
        let op = s.stage(1, RestartWithinBudget).unwrap();
        let (send, recv) = std::sync::mpsc::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let child = std::thread::spawn(move || {
            send.send((1, std::thread::current().id())).unwrap();
            wait.recv().unwrap();
            send.send((2, std::thread::current().id())).unwrap();
        });
        let (id, thread) = recv.recv().unwrap();
        s.record_failure(id, 0).unwrap();
        assert_eq!(s.decide(), Err(Error::Fenced));
        assert_eq!(s.record_failure(2, 0), Err(Error::Capacity));
        assert_eq!(s.publish(op), Err(Error::WrongPhase));
        s.returned(turn).unwrap();
        let cleanup = s.cleanup(t).unwrap();
        assert_eq!(s.publish(op), Err(Error::WrongPhase));
        s.retired(cleanup, true).unwrap();
        assert_eq!(s.publish(op), Ok(2));
        assert_eq!(s.publish(op), Err(Error::Stale));
        assert_eq!(s.record_failure(1, 0), Err(Error::Stale));
        assert_eq!(
            s.decide().unwrap(),
            Some(Decision {
                notice: 1,
                child: 0,
                restart: true,
                generation: 2
            })
        );
        resume.send(()).unwrap();
        assert_eq!(recv.recv().unwrap(), (2, thread));
        child.join().unwrap();
        let op = s.stage(2, RestartWithinBudget).unwrap();
        s.record_failure(2, 0).unwrap();
        s.publish(op).unwrap();
        assert!(!s.decide().unwrap().unwrap().restart);
        assert_eq!(s.decide(), Ok(None));
    }
    #[test]
    fn abort_keeps_old_policy_and_stop_wins() {
        let mut s = SupervisorActor::<1, 1, 2>::new(1, 1, Mode::Serial, [1], Escalate).unwrap();
        let op = s.stage(1, RestartWithinBudget).unwrap();
        assert_eq!(s.record_failure(2, 0), Err(Error::Stale));
        s.record_failure(1, 0).unwrap();
        s.abort(op).unwrap();
        assert_eq!(
            s.decide().unwrap(),
            Some(Decision {
                notice: 1,
                child: 0,
                restart: false,
                generation: 1
            })
        );
        let next = s.stage(1, RestartWithinBudget).unwrap();
        assert_eq!(s.abort(op), Err(Error::Stale));
        s.stop();
        assert!(s.publish(next).is_err());
        assert!(s.abort(next).is_err());
        assert_eq!(s.begin_data(), Err(Error::Fenced));
    }
}

/// Upper bound on actor-state access across *all* turns and destruction.
/// Each bit denotes a trusted alias group, including nested referents and
/// shared invariants. Use Unknown for indirect or unrepresentable effects.
/// This is scheduling metadata, never a capability to borrow actor memory.
/// Actual references and guards must end before the callback returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateAccess {
    Unknown,
    Groups { reads: u64, writes: u64 },
}
impl StateAccess {
    fn conflicts(self, other: Self) -> bool {
        match (self, other) {
            (
                Self::Groups {
                    reads: r,
                    writes: w,
                },
                Self::Groups {
                    reads: s,
                    writes: v,
                },
            ) => w & (s | v) != 0 || v & r != 0,
            _ => true,
        }
    }
}

/// Host adapter for an externally scheduled, bounded set of owned frames.
/// The caller supplies workers, ingress authentication and state-loan arbitration.
/// A callback executes outside the ledger lock. A panic retains the outstanding
/// turn and prevents reuse or checkpoint, requiring supervisor intervention.
pub struct FrameDispatcher<F, const N: usize> {
    state: std::sync::Mutex<FrameState<F, N>>,
}
struct FrameState<F, const N: usize> {
    gate: Admission<N>,
    drain: Option<Drain>,
    frames: [Option<F>; N],
    access: [StateAccess; N],
    stateless_waits: [u8; N],
}
impl<F, const N: usize> FrameState<F, N> {
    // Cleanup always uses the full summary, even for cancellation in the prefix.
    fn effective_access(&self, slot: usize, phase: Phase) -> StateAccess {
        if self.stateless_waits[slot] > 0
            && matches!(phase, Phase::Ready | Phase::Running(_) | Phase::Parking(..))
        {
            StateAccess::Groups {
                reads: 0,
                writes: 0,
            }
        } else {
            self.access[slot]
        }
    }
    // Called under the same mutex as begin/begin_cleanup. A cancellation
    // request alone never changes ownership of a running turn.
    fn check_access(&self, t: Invocation, phase: Phase) -> Result<(), Error> {
        if self.drain.as_ref().is_some_and(|d| d.captured) {
            return Err(Error::Capacity);
        }
        if self.gate.entry(t)?.phase != phase {
            return Err(Error::WrongPhase);
        }
        for e in self.gate.slots.iter().flatten() {
            if matches!(
                e.phase,
                Phase::Running(_) | Phase::Parking(..) | Phase::Cleaning(_) | Phase::Quarantined
            ) && self
                .effective_access(t.slot, phase)
                .conflicts(self.effective_access(e.ticket.slot, e.phase))
            {
                return Err(Error::Capacity);
            }
        }
        Ok(())
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Suspended(Wait),
    CleanupReady,
}
impl<F, const N: usize> FrameDispatcher<F, N> {
    pub fn new(
        actor: u64,
        incarnation: u64,
        mode: Mode,
        data: usize,
        methods: usize,
    ) -> Result<Self, Error> {
        Self::with_limits(
            actor,
            incarnation,
            mode,
            data,
            methods,
            0,
            if mode == Mode::Serial { 1 } else { N },
        )
    }
    pub fn with_limits(
        actor: u64,
        incarnation: u64,
        mode: Mode,
        data: usize,
        methods: usize,
        tasks: usize,
        carriers: usize,
    ) -> Result<Self, Error> {
        Ok(Self {
            state: std::sync::Mutex::new(FrameState {
                drain: None,
                gate: Admission::with_limits(
                    actor,
                    incarnation,
                    mode,
                    data,
                    methods,
                    tasks,
                    carriers,
                )?,
                frames: std::array::from_fn(|_| None),
                access: [StateAccess::Unknown; N],
                stateless_waits: [0; N],
            }),
        })
    }
    /// On backpressure the caller retains ownership of the original frame.
    pub fn submit(&self, kind: Kind, frame: F) -> Result<Invocation, (Error, F)> {
        self.submit_with_access(kind, frame, StateAccess::Unknown)
    }
    /// Trusted runtime only. Never accept access summaries from a guest.
    /// Conflicts return Capacity on dispatch/retirement without consuming
    /// the invocation. Retry after the competing carrier returns.
    pub fn submit_with_access(
        &self,
        kind: Kind,
        frame: F,
        access: StateAccess,
    ) -> Result<Invocation, (Error, F)> {
        self.submit_after_stateless_waits(kind, frame, access, 0)
    }
    /// Trusted straight-line code only. The first count turns must touch no
    /// actor state and each must park once. The full summary covers every
    /// later turn and destruction. Never derive count from guest input.
    pub fn submit_after_stateless_waits(
        &self,
        kind: Kind,
        frame: F,
        access: StateAccess,
        count: u8,
    ) -> Result<Invocation, (Error, F)> {
        if count > 32 || (count != 0 && access == StateAccess::Unknown) {
            return Err((Error::InvalidConfig, frame));
        }
        let mut s = self.state.lock().expect("frame ledger poisoned");
        if s.gate.fenced {
            return Err((Error::Fenced, frame));
        }
        if s.drain.is_some() {
            return Err((Error::Capacity, frame));
        }
        match s.gate.admit(kind) {
            Err(e) => Err((e, frame)),
            Ok(t) => {
                s.access[t.slot] = access;
                s.stateless_waits[t.slot] = count;
                s.frames[t.slot] = Some(frame);
                Ok(t)
            }
        }
    }
    /// Return true to park. Publish the returned wait to a producer only
    /// after this function returns. Producer registration must observe readiness
    /// that predates registration (e.g. a settled future).
    pub fn dispatch(
        &self,
        t: Invocation,
        run: impl FnOnce(&mut F) -> bool,
    ) -> Result<Outcome, Error> {
        let (turn, mut frame) = {
            let mut s = self.state.lock().expect("frame ledger poisoned");
            s.check_access(t, Phase::Ready)?;
            let turn = s.gate.begin(t)?;
            (turn, s.frames[t.slot].take().expect("admitted frame"))
        };
        let park = run(&mut frame);
        let mut s = self.state.lock().expect("frame ledger poisoned");
        s.frames[t.slot] = Some(frame);
        if park && !s.gate.entry(t)?.cancelled {
            let wait = match s.gate.prepare_wait(turn) {
                Ok(wait) => wait,
                Err(error) => {
                    s.gate.finish_turn(turn)?;
                    return Err(error);
                }
            };
            s.gate.confirm_park_returned(turn)?;
            // Consume only a successful park, never a wake, retry or cancellation.
            s.stateless_waits[t.slot] = s.stateless_waits[t.slot].saturating_sub(1);
            Ok(Outcome::Suspended(wait))
        } else {
            s.gate.finish_turn(turn)?;
            Ok(Outcome::CleanupReady)
        }
    }
    pub fn wake(&self, wait: Wait) -> Result<(), Error> {
        // Record a racing wake. A pending self request becomes stale, while
        // a captured window keeps the ready frame from dispatching.
        self.transition(|gate| gate.wake(wait))
    }
    pub fn cancel(&self, t: Invocation) -> Result<(), Error> {
        self.transition(|gate| gate.cancel(t))
    }
    /// Retire only after the owned frame's synchronous destructor returns.
    /// External resources require separate authenticated retirement barriers.
    pub fn retire(&self, t: Invocation) -> Result<(), Error> {
        let (cleanup, frame) = {
            let mut s = self.state.lock().expect("frame ledger poisoned");
            s.check_access(t, Phase::CleanupReady)?;
            let cleanup = s.gate.begin_cleanup(t)?;
            (cleanup, s.frames[t.slot].take().expect("cleanup frame"))
        };
        drop(frame);
        self.transition(|gate| gate.finish_cleanup(cleanup, true))
    }
    /// Cancel all lanes atomically with respect to dispatch. The owner must
    /// still revoke external producers and retire every submitted frame.
    pub fn stop(&self) {
        self.transition(|gate| gate.stop());
    }
    pub fn fence(&self) {
        self.transition(|gate| gate.fence());
    }
    pub fn checkpoint_ready(&self) -> bool {
        let s = self.state.lock().expect("frame ledger poisoned");
        s.drain.is_none() && s.gate.checkpoint_ready()
    }
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    #[test]
    fn real_workers_overlap_with_distinct_frames() {
        let d = FrameDispatcher::<u32, 2>::new(1, 1, Mode::Concurrent, 2, 0).unwrap();
        let a = d
            .submit_with_access(
                Kind::Data,
                11,
                StateAccess::Groups {
                    reads: 0,
                    writes: 1,
                },
            )
            .unwrap();
        let b = d
            .submit_with_access(
                Kind::Data,
                22,
                StateAccess::Groups {
                    reads: 0,
                    writes: 2,
                },
            )
            .unwrap();
        let (tx1, rx1) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        std::thread::scope(|scope| {
            let d = &d;
            for (ticket, expected, tx, rx) in [(a, 11, tx1, rx2), (b, 22, tx2, rx1)] {
                scope.spawn(move || {
                    let result = d.dispatch(ticket, |frame| {
                        assert_eq!(*frame, expected);
                        tx.send(()).unwrap();
                        rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        false
                    });
                    assert_eq!(result, Ok(Outcome::CleanupReady));
                    d.retire(ticket).unwrap();
                });
            }
        });
        d.fence();
        assert!(d.checkpoint_ready());
    }
    #[test]
    fn parked_serial_frame_survives_method_and_stale_wake() {
        let d = FrameDispatcher::<u32, 2>::new(1, 1, Mode::Serial, 1, 1).unwrap();
        let a = d.submit(Kind::Data, 40).unwrap();
        let Outcome::Suspended(first) = d
            .dispatch(a, |f| {
                *f += 1;
                true
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(d.submit(Kind::Data, 99), Err((Error::Capacity, 99)));
        let m = d.submit(Kind::Method, 10).unwrap();
        d.dispatch(m, |f| {
            assert_eq!(*f, 10);
            false
        })
        .unwrap();
        d.retire(m).unwrap();
        d.wake(first).unwrap();
        let Outcome::Suspended(second) = d
            .dispatch(a, |f| {
                *f += 1;
                true
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(d.wake(first), Err(Error::WrongPhase));
        d.wake(second).unwrap();
        d.dispatch(a, |f| {
            assert_eq!(*f, 42);
            false
        })
        .unwrap();
        d.retire(a).unwrap();
        assert_eq!(d.retire(a), Err(Error::Stale));
    }
    #[test]
    fn cancellation_racing_worker_and_destructor_holds_capacity() {
        #[derive(Debug)]
        struct Frame(mpsc::Sender<()>, mpsc::Receiver<()>);
        impl Frame {
            fn rendezvous(&self) {
                self.0.send(()).unwrap();
                self.1.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        }
        impl Drop for Frame {
            fn drop(&mut self) {
                if !std::thread::panicking() {
                    self.rendezvous();
                }
            }
        }
        let (entered, observe) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let d = FrameDispatcher::<Frame, 1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let a = d.submit(Kind::Data, Frame(entered, resume)).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                assert_eq!(
                    d.dispatch(a, |frame| {
                        frame.rendezvous();
                        true
                    }),
                    Ok(Outcome::CleanupReady)
                );
                d.retire(a).unwrap();
            });
            for _ in 0..2 {
                observe.recv_timeout(Duration::from_secs(5)).unwrap();
                d.stop();
                assert_eq!(d.retire(a), Err(Error::WrongPhase));
                assert!(!d.checkpoint_ready());
                release.send(()).unwrap();
            }
        });
        assert!(d.checkpoint_ready());
    }
    #[test]
    fn one_carrier_supports_multiple_live_receives_and_shared_task_cleanup() {
        let d = FrameDispatcher::<u8, 4>::with_limits(1, 1, Mode::Concurrent, 2, 1, 1, 1).unwrap();
        let a = d.submit(Kind::Data, 1).unwrap();
        let b = d.submit(Kind::Data, 2).unwrap();
        let task = d.submit(Kind::Task, 3).unwrap();
        let method = d.submit(Kind::Method, 4).unwrap();
        let Outcome::Suspended(wait) = d
            .dispatch(a, |_| {
                assert_eq!(d.dispatch(b, |_| panic!()), Err(Error::Capacity));
                true
            })
            .unwrap()
        else {
            panic!()
        };
        d.dispatch(b, |_| false).unwrap();
        d.dispatch(task, |_| {
            assert_eq!(d.retire(b), Err(Error::Capacity));
            d.stop();
            assert_eq!(d.wake(wait), Err(Error::WrongPhase));
            assert_eq!(d.dispatch(method, |_| panic!()), Err(Error::WrongPhase));
            true
        })
        .unwrap();
        for t in [task, method, a, b] {
            assert!(!d.checkpoint_ready());
            d.retire(t).unwrap();
        }
        assert!(d.checkpoint_ready());
        assert_eq!(d.submit(Kind::Task, 5), Err((Error::Fenced, 5)));
    }
    #[test]
    fn serial_tasks_share_carrier_even_during_early_wake() {
        for (tasks, carriers) in [(1, 0), (1, 2), (usize::MAX, 1), (2, 1)] {
            assert!(
                Admission::<2>::with_limits(1, 1, Mode::Serial, 1, 0, tasks, carriers).is_err()
            );
        }
        let mut g = Admission::<2>::with_limits(1, 1, Mode::Serial, 1, 0, 1, 1).unwrap();
        let a = g.admit(Kind::Data).unwrap();
        let b = g.admit(Kind::Task).unwrap();
        let turn = g.begin(a).unwrap();
        let wait = g.prepare_wait(turn).unwrap();
        g.wake(wait).unwrap();
        assert_eq!(g.begin(b), Err(Error::Capacity));
        g.confirm_park_returned(turn).unwrap();
        let task = g.begin(b).unwrap();
        assert_eq!(g.begin(a), Err(Error::Capacity));
        g.stop();
        g.finish_turn(task).unwrap();
        for t in [a, b] {
            let c = g.begin_cleanup(t).unwrap();
            g.finish_cleanup(c, true).unwrap();
        }
        assert!(g.checkpoint_ready());
    }

    #[test]
    fn alias_conflicts_cover_data_methods_tasks_and_cleanup() {
        use StateAccess::Groups;
        let d = FrameDispatcher::<u8, 4>::with_limits(1, 1, Mode::Concurrent, 2, 1, 1, 4).unwrap();
        let reader = Groups {
            reads: 1,
            writes: 0,
        };
        let a = d.submit_with_access(Kind::Data, 1, reader).unwrap();
        let b = d.submit_with_access(Kind::Method, 2, reader).unwrap();
        let c = d
            .submit_with_access(
                Kind::Task,
                3,
                Groups {
                    reads: 0,
                    writes: 1,
                },
            )
            .unwrap();
        let unknown = d.submit(Kind::Data, 4).unwrap();
        let Outcome::Suspended(wait) = d
            .dispatch(a, |_| {
                d.dispatch(b, |_| false).unwrap();
                assert_eq!(d.dispatch(c, |_| panic!()), Err(Error::Capacity));
                assert_eq!(d.dispatch(unknown, |_| panic!()), Err(Error::Capacity));
                true
            })
            .unwrap()
        else {
            panic!()
        };
        d.dispatch(c, |_| {
            d.wake(wait).unwrap();
            d.cancel(c).unwrap();
            assert_eq!(d.dispatch(a, |_| panic!()), Err(Error::Capacity));
            assert_eq!(d.retire(b), Err(Error::Capacity));
            true
        })
        .unwrap();
        d.retire(c).unwrap();
        d.retire(b).unwrap();
        d.dispatch(a, |_| false).unwrap();
        d.retire(a).unwrap();
        d.dispatch(unknown, |_| false).unwrap();
        d.retire(unknown).unwrap();
        d.fence();
        assert!(d.checkpoint_ready());
    }

    #[test]
    fn access_check_matches_per_group_reference() {
        use StateAccess::Groups;
        for bits in 0u64..4096 {
            let (r, w, s, v) = (bits & 7, (bits >> 3) & 7, (bits >> 6) & 7, bits >> 9);
            let a = Groups {
                reads: r,
                writes: w,
            };
            let b = Groups {
                reads: s,
                writes: v,
            };
            let expected = [1, 2, 4].into_iter().any(|bit| {
                let left = r & bit != 0 || w & bit != 0;
                let right = s & bit != 0 || v & bit != 0;
                left && right && (w & bit != 0 || v & bit != 0)
            });
            assert_eq!(a.conflicts(b), expected);
            assert_eq!(b.conflicts(a), expected);
            assert!(a.conflicts(StateAccess::Unknown));
        }
    }

    #[test]
    fn conflicting_reader_cannot_enter_during_writer_destruction() {
        #[derive(Debug)]
        struct Frame(Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>);
        impl Drop for Frame {
            fn drop(&mut self) {
                if let Some((tx, rx)) = self.0.take() {
                    tx.send(()).unwrap();
                    rx.recv_timeout(Duration::from_secs(5)).unwrap();
                }
            }
        }
        let d = FrameDispatcher::<Frame, 2>::new(1, 1, Mode::Concurrent, 2, 0).unwrap();
        let (tx, entered) = mpsc::channel();
        let (release, rx) = mpsc::channel();
        let writer = d
            .submit_with_access(
                Kind::Data,
                Frame(Some((tx, rx))),
                StateAccess::Groups {
                    reads: 0,
                    writes: 1 << 63,
                },
            )
            .unwrap();
        let reader = d
            .submit_with_access(
                Kind::Data,
                Frame(None),
                StateAccess::Groups {
                    reads: 1 << 63,
                    writes: 0,
                },
            )
            .unwrap();
        d.cancel(writer).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| d.retire(writer).unwrap());
            entered.recv_timeout(Duration::from_secs(5)).unwrap();
            let blocked = d.dispatch(reader, |_| false);
            release.send(()).unwrap();
            assert_eq!(blocked, Err(Error::Capacity));
        });
        d.dispatch(reader, |_| false).unwrap();
        d.retire(reader).unwrap();
        d.fence();
        assert!(d.checkpoint_ready());
    }
}

use std::task::{Poll, Waker};

struct Drain {
    requester: Option<Wait>,
    waiter: Option<Waker>,
    captured: bool,
}

/// Exclusive local snapshot window. Drop after detaching immutable bytes,
/// before awaiting persistence. Dropping a pending request also releases
/// admission. STOP and permanent fences always win over release.
#[must_use]
pub struct SnapshotWindow<'a, F, const N: usize> {
    dispatcher: &'a FrameDispatcher<F, N>,
}

impl<F, const N: usize> Drop for SnapshotWindow<'_, F, N> {
    fn drop(&mut self) {
        let old = self
            .dispatcher
            .state
            .lock()
            .expect("frame ledger poisoned")
            .drain
            .take();
        drop(old); // A custom waker may reenter the dispatcher.
    }
}

impl<F, const N: usize> SnapshotWindow<'_, F, N> {
    /// Irreversible local source seal BEFORE attempting distributed handoff.
    /// Activation still requires externally committed ownership and ingress
    /// fencing. On ambiguous commit keep this source sealed. Never transfer
    /// a parked self frame, even when the caller has cancelled it.
    pub fn seal_source(self) -> Result<(), Error> {
        let mut s = self.dispatcher.state.lock().expect("frame ledger poisoned");
        if s.gate.fenced {
            return Err(Error::Fenced);
        }
        if s.gate.slots.iter().any(Option::is_some) {
            return Err(Error::WrongPhase);
        }
        s.gate.fence();
        Ok(())
    }
}

impl<F, const N: usize> FrameState<F, N> {
    fn drain_status(&self) -> Poll<Result<(), Error>> {
        if self.gate.fenced {
            return Poll::Ready(Err(Error::Fenced));
        }
        let requester = self.drain.as_ref().expect("active drain").requester;
        if let Some(w) = requester {
            if !matches!(self.gate.entry(w.invocation), Ok(e) if e.phase == Phase::Parked(w)) {
                return Poll::Ready(Err(Error::Stale));
            }
        }
        if self
            .gate
            .slots
            .iter()
            .flatten()
            .any(|e| Some(e.ticket) != requester.map(|w| w.invocation))
        {
            Poll::Pending
        } else {
            Poll::Ready(Ok(()))
        }
    }
    fn notify_drain(&mut self) -> Option<Waker> {
        if self.drain.is_some() && self.drain_status().is_ready() {
            return self.drain.as_mut()?.waiter.take();
        }
        None
    }
}

impl<F, const N: usize> FrameDispatcher<F, N> {
    /// Supervisor path. Already admitted work may drain, including parked
    /// tasks. Schedule a deadline by dropping the future on timeout. For a
    /// self checkpoint pass ONLY the exact wait returned after physical
    /// return at a verified, loan-free, committed state boundary. The caller
    /// must wake it after release or failure. No live frame is serialized.
    /// Do not call with None from a turn waiting for its own retirement.
    pub async fn snapshot_window(
        &self,
        requester: Option<Wait>,
    ) -> Result<SnapshotWindow<'_, F, N>, Error> {
        {
            let mut s = self.state.lock().expect("frame ledger poisoned");
            if s.gate.fenced {
                return Err(Error::Fenced);
            }
            if s.drain.is_some() {
                return Err(Error::Capacity);
            }
            if let Some(w) = requester {
                if s.gate.entry(w.invocation)?.phase != Phase::Parked(w) {
                    return Err(Error::Stale);
                }
            }
            s.drain = Some(Drain {
                requester,
                waiter: None,
                captured: false,
            });
        }
        let window = SnapshotWindow { dispatcher: self };
        std::future::poll_fn(|cx| {
            let next = cx.waker().clone();
            let mut s = self.state.lock().expect("frame ledger poisoned");
            let status = s.drain_status();
            let drain = s.drain.as_mut().expect("exclusive window");
            let old = match status {
                Poll::Pending => drain.waiter.replace(next),
                Poll::Ready(result) => {
                    drain.captured = result.is_ok();
                    drain.waiter.take()
                }
            };
            drop(s);
            drop(old);
            status
        })
        .await?;
        Ok(window)
    }
    fn transition<T>(&self, change: impl FnOnce(&mut Admission<N>) -> T) -> T {
        let mut s = self.state.lock().expect("frame ledger poisoned");
        let result = change(&mut s.gate);
        let waiter = s.notify_drain();
        drop(s);
        if let Some(w) = waiter {
            w.wake();
        }
        result
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use std::future::Future;
    use std::sync::Arc;
    use std::task::{Context, Wake};

    #[derive(Default)]
    struct Signal(AtomicU64);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn poll<T: Future + ?Sized>(
        future: &mut std::pin::Pin<Box<T>>,
        signal: &Arc<Signal>,
    ) -> Poll<T::Output> {
        future
            .as_mut()
            .poll(&mut Context::from_waker(&signal.clone().into()))
    }

    #[test]
    fn stateless_prefix_respects_capture_and_permanent_seal() {
        let d = FrameDispatcher::<u8, 2>::new(1, 1, Mode::Concurrent, 2, 0).unwrap();
        let write = StateAccess::Groups {
            reads: 0,
            writes: 1,
        };
        let submit = |value| d.submit_after_stateless_waits(Kind::Data, value, write, 2);
        let a = submit(1).unwrap();
        let Outcome::Suspended(wait) = d.dispatch(a, |_| true).unwrap() else {
            panic!()
        };
        let signal = Arc::<Signal>::default();
        let Poll::Ready(Ok(window)) = poll(&mut Box::pin(d.snapshot_window(Some(wait))), &signal)
        else {
            panic!()
        };
        assert_eq!(submit(2), Err((Error::Capacity, 2)));
        d.wake(wait).unwrap();
        assert_eq!(d.dispatch(a, |_| panic!()), Err(Error::Capacity));
        drop(window);
        d.cancel(a).unwrap();
        d.retire(a).unwrap();
        let Poll::Ready(Ok(window)) = poll(&mut Box::pin(d.snapshot_window(None)), &signal) else {
            panic!()
        };
        window.seal_source().unwrap();
        assert_eq!(submit(3), Err((Error::Fenced, 3)));
    }

    #[test]
    fn drain_waits_for_every_lane_and_releases_before_storage() {
        let d = FrameDispatcher::<u8, 3>::with_limits(1, 1, Mode::Concurrent, 1, 1, 1, 1).unwrap();
        let kinds = [Kind::Data, Kind::Method, Kind::Task];
        let jobs = kinds.map(|k| d.submit(k, 5).unwrap());
        let signal = Arc::<Signal>::default();
        let mut future = Box::pin(d.snapshot_window(None));
        assert!(poll(&mut future, &signal).is_pending());
        for k in kinds {
            assert_eq!(d.submit(k, 8), Err((Error::Capacity, 8)));
        }
        let mut competitor = Box::pin(d.snapshot_window(None));
        assert!(matches!(
            poll(&mut competitor, &signal),
            Poll::Ready(Err(Error::Capacity))
        ));
        for job in jobs {
            d.dispatch(job, |_| false).unwrap();
            assert_eq!(signal.0.load(Ordering::SeqCst), 0);
            d.retire(job).unwrap();
        }
        assert_eq!(signal.0.load(Ordering::SeqCst), 1);
        let Poll::Ready(Ok(window)) = poll(&mut future, &signal) else {
            panic!()
        };
        assert_eq!(d.submit(Kind::Method, 7), Err((Error::Capacity, 7)));
        drop(window);
        assert!(d.submit(Kind::Data, 9).is_ok());
    }

    #[test]
    fn parked_self_is_excluded_but_never_transferred_or_dispatched_during_capture() {
        let d = FrameDispatcher::<(), 1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let job = d.submit(Kind::Data, ()).unwrap();
        let Outcome::Suspended(w) = d.dispatch(job, |_| true).unwrap() else {
            panic!()
        };
        let signal = Arc::<Signal>::default();
        let mut future = Box::pin(d.snapshot_window(Some(w)));
        let Poll::Ready(Ok(window)) = poll(&mut future, &signal) else {
            panic!()
        };
        d.wake(w).unwrap();
        assert_eq!(d.dispatch(job, |_| panic!()), Err(Error::Capacity));
        assert_eq!(window.seal_source(), Err(Error::WrongPhase));
        let mut stale = Box::pin(d.snapshot_window(Some(w)));
        assert!(matches!(
            poll(&mut stale, &signal),
            Poll::Ready(Err(Error::Stale))
        ));
        d.dispatch(job, |_| false).unwrap();
        d.retire(job).unwrap();
    }

    #[test]
    fn timeout_reopens_but_stop_cannot_be_undone() {
        let d = FrameDispatcher::<(), 2>::new(1, 1, Mode::Concurrent, 2, 0).unwrap();
        let a = d.submit(Kind::Data, ()).unwrap();
        let signal = Arc::<Signal>::default();
        let mut pending = Box::pin(d.snapshot_window(None));
        assert!(poll(&mut pending, &signal).is_pending());
        drop(pending);
        let b = d.submit(Kind::Data, ()).unwrap();
        let mut second = Box::pin(d.snapshot_window(None));
        assert!(poll(&mut second, &signal).is_pending());
        d.stop();
        assert_eq!(signal.0.load(Ordering::SeqCst), 1);
        assert!(matches!(
            poll(&mut second, &signal),
            Poll::Ready(Err(Error::Fenced))
        ));
        for job in [a, b] {
            d.retire(job).unwrap();
        }
        assert!(d.checkpoint_ready());
        assert_eq!(d.submit(Kind::Data, ()), Err((Error::Fenced, ())));
    }

    #[test]
    fn stop_during_capture_defers_self_destruction() {
        let d = FrameDispatcher::<(), 1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let a = d.submit(Kind::Data, ()).unwrap();
        let Outcome::Suspended(w) = d.dispatch(a, |_| true).unwrap() else {
            panic!()
        };
        let mut f = Box::pin(d.snapshot_window(Some(w)));
        let Poll::Ready(Ok(window)) = poll(&mut f, &Arc::default()) else {
            panic!()
        };
        d.stop();
        assert_eq!(d.retire(a), Err(Error::Capacity));
        assert_eq!(window.seal_source(), Err(Error::Fenced));
        d.retire(a).unwrap();
        assert!(d.checkpoint_ready());
    }

    #[test]
    fn source_stays_sealed_after_handoff() {
        let d = FrameDispatcher::<(), 1>::new(1, 1, Mode::Serial, 1, 0).unwrap();
        let mut f = Box::pin(d.snapshot_window(None));
        let Poll::Ready(Ok(window)) = poll(&mut f, &Arc::default()) else {
            panic!()
        };
        window.seal_source().unwrap();
        assert!(d.checkpoint_ready());
        assert_eq!(d.submit(Kind::Data, ()), Err((Error::Fenced, ())));
    }

    #[test]
    fn self_cancel_interrupts_drain_even_with_unrelated_work_live() {
        let d = FrameDispatcher::<(), 2>::new(1, 1, Mode::Concurrent, 2, 0).unwrap();
        let job = d.submit(Kind::Data, ()).unwrap();
        let other = d.submit(Kind::Data, ()).unwrap();
        let Outcome::Suspended(w) = d.dispatch(job, |_| true).unwrap() else {
            panic!()
        };
        let signal = Arc::<Signal>::default();
        let mut f = Box::pin(d.snapshot_window(Some(w)));
        assert!(poll(&mut f, &signal).is_pending());
        d.cancel(job).unwrap();
        assert_eq!(signal.0.load(Ordering::SeqCst), 1);
        assert!(matches!(
            poll(&mut f, &signal),
            Poll::Ready(Err(Error::Stale))
        ));
        d.retire(job).unwrap();
        d.dispatch(other, |_| false).unwrap();
        d.retire(other).unwrap();
    }

    #[test]
    fn worker_reenters_from_wake_only_after_destructor_returns() {
        use std::sync::atomic::AtomicBool;
        struct Frame(Arc<AtomicBool>);
        impl Drop for Frame {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        struct Reenter(Arc<FrameDispatcher<Frame, 1>>, Arc<AtomicBool>);
        impl Wake for Reenter {
            fn wake(self: Arc<Self>) {
                assert!(self.1.load(Ordering::SeqCst));
                assert!(!self.0.checkpoint_ready());
                self.1.store(false, Ordering::SeqCst);
            }
        }
        let d = Arc::new(FrameDispatcher::<Frame, 1>::new(1, 1, Mode::Serial, 1, 0).unwrap());
        let flag = Arc::new(AtomicBool::new(false));
        let t = d
            .submit(Kind::Data, Frame(flag.clone()))
            .map_err(|e| e.0)
            .unwrap();
        let waker = Waker::from(Arc::new(Reenter(d.clone(), flag.clone())));
        let mut f = Box::pin(d.snapshot_window(None));
        assert!(f
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                d.dispatch(t, |_| false).unwrap();
                d.retire(t).unwrap();
            });
        });
        assert!(!flag.load(Ordering::SeqCst));
        assert!(matches!(poll(&mut f, &Arc::default()), Poll::Ready(Ok(_))));
    }
}

/// Host checkpoint transport. The supervisor owns the worker thread and
/// supplies the validated state codec. No guest frames or heap pointers cross.
pub mod checkpoint {
    use super::{Error, FrameDispatcher, Wait};
    use std::io;
    use std::sync::{mpsc, Arc, Mutex};
    use std::task::{Poll, Waker};

    pub const MAX_BYTES: usize = 65_536;

    /// Version comes from the committed actor state, never a process clock.
    /// The external owner must ensure incarnation uniqueness across restarts.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Key {
        pub actor: u64,
        pub incarnation: u64,
        pub version: u64,
    }

    #[derive(Debug)]
    pub enum Failure {
        Admission(Error),
        Capture(io::Error),
        InvalidSize,
        Busy,
        Offline,
        /// A write may have reached storage. Reconcile by key before retrying.
        Unconfirmed(io::Error),
    }

    #[derive(Default)]
    struct Response {
        result: Option<io::Result<()>>,
        waiter: Option<Waker>,
    }

    struct Receipt(Arc<Mutex<Response>>);
    impl Drop for Receipt {
        fn drop(&mut self) {
            let waiter = self.0.lock().unwrap().waiter.take();
            drop(waiter);
        }
    }

    impl Receipt {
        async fn wait(self) -> Result<(), Failure> {
            std::future::poll_fn(|cx| {
                let next = cx.waker().clone();
                let mut r = self.0.lock().unwrap();
                if let Some(result) = r.result.take() {
                    return Poll::Ready(result.map_err(Failure::Unconfirmed));
                }
                let old = r.waiter.replace(next);
                drop(r);
                drop(old);
                Poll::Pending
            })
            .await
        }
    }

    struct Job {
        key: Key,
        bytes: Box<[u8]>,
        reply: Option<Arc<Mutex<Response>>>,
    }
    impl Job {
        fn complete(&mut self, result: io::Result<()>) {
            if let Some(reply) = self.reply.take() {
                let mut r = reply.lock().unwrap();
                r.result = Some(result);
                let waiter = r.waiter.take();
                drop(r);
                if let Some(w) = waiter {
                    w.wake();
                }
            }
        }
    }
    impl Drop for Job {
        fn drop(&mut self) {
            // Includes a worker panic or a dropped queue with outstanding jobs.
            self.complete(Err(io::ErrorKind::BrokenPipe.into()));
        }
    }

    #[derive(Clone)]
    pub struct Queue(mpsc::SyncSender<Job>);
    pub struct Worker(mpsc::Receiver<Job>);

    /// Shared across actors. One additional job may be in flight.
    pub fn queue(capacity: usize) -> io::Result<(Queue, Worker)> {
        if !(1..=1024).contains(&capacity) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (tx, rx) = mpsc::sync_channel(capacity);
        Ok((Queue(tx), Worker(rx)))
    }

    impl Worker {
        /// Blocking dedicated storage thread only. The sink must return Ok
        /// only after its durability policy is met. Drop all senders to drain.
        pub fn run(self, mut persist: impl FnMut(Key, &[u8]) -> io::Result<()>) {
            for mut job in self.0 {
                let result = persist(job.key, &job.bytes);
                job.complete(result);
            }
        }
    }

    impl<F, const N: usize> FrameDispatcher<F, N> {
        /// The trusted capture callback synchronously detaches committed state
        /// and its version at the same boundary. It must enforce codec limits
        /// while encoding and perform no I/O. The admission window ends before
        /// enqueue. Cancellation after enqueue does not revoke an accepted write.
        /// The supervisor owns self-wake and must reconcile uncertain outcomes.
        pub async fn checkpoint(
            &self,
            queue: &Queue,
            requester: Option<Wait>,
            capture: impl FnOnce() -> io::Result<(u64, Vec<u8>)>,
        ) -> Result<Key, Failure> {
            let window = self
                .snapshot_window(requester)
                .await
                .map_err(Failure::Admission)?;
            let (actor, incarnation) = {
                let s = self.state.lock().unwrap();
                (s.gate.actor, s.gate.incarnation)
            };
            let (version, bytes) = capture().map_err(Failure::Capture)?;
            drop(window);
            if bytes.is_empty() || bytes.len() > MAX_BYTES {
                return Err(Failure::InvalidSize);
            }
            let key = Key {
                actor,
                incarnation,
                version,
            };
            let receipt = Receipt(Arc::default());
            let job = Job {
                key,
                bytes: bytes.into_boxed_slice(),
                reply: Some(receipt.0.clone()),
            };
            queue.0.try_send(job).map_err(|err| match err {
                mpsc::TrySendError::Full(_) => Failure::Busy,
                mpsc::TrySendError::Disconnected(_) => Failure::Offline,
            })?;
            receipt.wait().await?;
            Ok(key)
        }
    }

    /// Local Unix sink for a trusted, private, pre-provisioned directory.
    /// Each key is immutable. Recovery ignores staging files and must validate
    /// codec and ownership independently. No latest pointer or distributed CAS.
    #[cfg(unix)]
    pub fn persist_local(root: &std::path::Path, key: Key, bytes: &[u8]) -> io::Result<()> {
        use std::fs::{self, File, OpenOptions};
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let dir = File::open(root)?;
        let name = format!("{}-{}-{}", key.actor, key.incarnation, key.version);
        let staging = root.join(format!(".{name}.pending"));
        let final_path = root.join(format!("{name}.snapshot"));
        // A stale pending file closes this key until supervisor reconciliation.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staging)?;
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::hard_link(&staging, final_path)?;
            Ok::<_, io::Error>(())
        })();
        let cleanup = fs::remove_file(staging);
        result?;
        cleanup?;
        dir.sync_all()
    }
}

#[cfg(test)]
mod storage_tests {
    use super::checkpoint::*;
    use super::*;
    use std::future::Future;
    use std::io;
    use std::sync::{mpsc, Arc};
    use std::task::{Context, Wake};
    use std::time::Duration;

    const LIMIT: Duration = Duration::from_secs(3);
    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }

    fn signal() -> (Waker, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        (Arc::new(Signal(tx)).into(), rx)
    }

    fn finish<T>(f: impl Future<Output = T>) -> T {
        let (w, rx) = signal();
        let mut f = std::pin::pin!(f);
        loop {
            match f.as_mut().poll(&mut Context::from_waker(&w)) {
                Poll::Ready(value) => return value,
                Poll::Pending => rx.recv_timeout(LIMIT).unwrap(),
            }
        }
    }

    fn actor() -> FrameDispatcher<(), 1> {
        FrameDispatcher::new(7, 2, Mode::Serial, 1, 0).unwrap()
    }

    #[test]
    fn slow_storage_does_not_hold_actor_or_ack_early() {
        let d = actor();
        let (q, worker) = queue(1).unwrap();
        let (entered, started) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            worker.run(|key, bytes| {
                entered.send(key).unwrap();
                resume.recv_timeout(LIMIT).unwrap();
                assert_eq!(bytes, b"before");
                Ok(())
            })
        });
        let state = std::cell::RefCell::new(b"before".to_vec());
        let (w, rx) = signal();
        let mut f = Box::pin(d.checkpoint(&q, None, || {
            assert_eq!(d.submit(Kind::Data, ()), Err((Error::Capacity, ())));
            Ok((42, state.borrow().clone()))
        }));
        let mut cx = Context::from_waker(&w);
        assert!(f.as_mut().poll(&mut cx).is_pending());
        let key = started.recv_timeout(LIMIT).unwrap();
        assert_eq!(
            key,
            Key {
                actor: 7,
                incarnation: 2,
                version: 42
            }
        );
        let t = d.submit(Kind::Data, ()).unwrap();
        d.dispatch(t, |_| {
            state.borrow_mut().clear();
            false
        })
        .unwrap();
        d.retire(t).unwrap();
        assert!(f.as_mut().poll(&mut cx).is_pending());
        release.send(()).unwrap();
        rx.recv_timeout(LIMIT).unwrap();
        assert!(matches!(f.as_mut().poll(&mut cx), Poll::Ready(Ok(k)) if k == key));
        drop(f);
        drop(q);
        thread.join().unwrap();
    }

    #[test]
    fn dropped_worker_and_backpressure_never_ack() {
        let d = actor();
        let (q, worker) = queue(1).unwrap();
        let (w, rx) = signal();
        let mut f = Box::pin(d.checkpoint(&q, None, || Ok((1, vec![1]))));
        assert!(f.as_mut().poll(&mut Context::from_waker(&w)).is_pending());
        assert!(matches!(
            finish(d.checkpoint(&q, None, || Ok((2, vec![2])))),
            Err(Failure::Busy)
        ));
        drop(worker);
        rx.recv_timeout(LIMIT).unwrap();
        assert!(matches!(finish(f), Err(Failure::Unconfirmed(_))));
        assert!(matches!(
            finish(d.checkpoint(&q, None, || Ok((3, vec![3])))),
            Err(Failure::Offline)
        ));
        assert!(d.submit(Kind::Data, ()).is_ok());
    }

    #[test]
    fn capture_and_storage_failures_release_admission() {
        let d = actor();
        let (q, worker) = queue(1).unwrap();
        let thread = std::thread::spawn(move || {
            worker.run(|_, _| Err(io::ErrorKind::PermissionDenied.into()))
        });
        assert!(matches!(
            finish(d.checkpoint(&q, None, || Err(io::ErrorKind::InvalidData.into()))),
            Err(Failure::Capture(_))
        ));
        for n in [0, MAX_BYTES + 1] {
            assert!(matches!(
                finish(d.checkpoint(&q, None, || Ok((1, vec![0; n])))),
                Err(Failure::InvalidSize)
            ));
        }
        assert!(
            matches!(finish(d.checkpoint(&q, None, || Ok((1, vec![0; MAX_BYTES])))), Err(Failure::Unconfirmed(e)) if e.kind() == io::ErrorKind::PermissionDenied)
        );
        assert!(d.submit(Kind::Data, ()).is_ok());
        drop(q);
        thread.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn cancelled_receipt_still_publishes_once_and_duplicate_cannot_overwrite() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!(
            "atto-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let d = actor();
        let (q, worker) = queue(2).unwrap();
        let mut f = Box::pin(d.checkpoint(&q, None, || Ok((8, b"original".to_vec()))));
        let (w, rx) = signal();
        assert!(f.as_mut().poll(&mut Context::from_waker(&w)).is_pending());
        drop(f);
        let root = dir.clone();
        let thread =
            std::thread::spawn(move || worker.run(|key, bytes| persist_local(&root, key, bytes)));
        assert!(
            matches!(finish(d.checkpoint(&q, None, || Ok((8, b"overwrite".to_vec())))),
            Err(Failure::Unconfirmed(e)) if e.kind() == io::ErrorKind::AlreadyExists)
        );
        finish(d.checkpoint(&q, None, || Ok((9, b"next".to_vec())))).unwrap();
        drop(q);
        thread.join().unwrap();
        assert!(rx.try_recv().is_err());
        assert_eq!(fs::read(dir.join("7-2-8.snapshot")).unwrap(), b"original");
        assert_eq!(fs::read(dir.join("7-2-9.snapshot")).unwrap(), b"next");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod prefix_tests {
    use super::*;

    #[test]
    fn cancelled_prefix_cleanup_keeps_write_access_and_resets_on_reuse() {
        let d = FrameDispatcher::<u8, 3>::new(1, 1, Mode::Concurrent, 3, 0).unwrap();
        let write = StateAccess::Groups {
            reads: 0,
            writes: 1,
        };
        let data = Kind::Data;
        assert_eq!(
            d.submit_after_stateless_waits(data, 7, write, 33),
            Err((Error::InvalidConfig, 7))
        );
        assert_eq!(
            d.submit_after_stateless_waits(data, 8, StateAccess::Unknown, 1),
            Err((Error::InvalidConfig, 8))
        );
        let a = d.submit_with_access(data, 1, write).unwrap();
        let b = d.submit_after_stateless_waits(data, 2, write, 2).unwrap();
        d.dispatch(a, |_| {
            let Outcome::Suspended(w) = d.dispatch(b, |_| true).unwrap() else {
                panic!()
            };
            d.cancel(b).unwrap();
            assert_eq!(d.wake(w), Err(Error::WrongPhase));
            assert_eq!(d.retire(b), Err(Error::Capacity));
            false
        })
        .unwrap();
        d.retire(b).unwrap();
        let c = d.submit_with_access(data, 3, write).unwrap();
        assert_eq!(b.slot, c.slot);
        let e = d.submit_with_access(data, 4, write).unwrap();
        d.dispatch(e, |_| {
            assert_eq!(d.dispatch(c, |_| panic!()), Err(Error::Capacity));
            false
        })
        .unwrap();
        d.stop();
        for t in [a, c, e] {
            d.retire(t).unwrap();
        }
        assert!(d.checkpoint_ready());
    }
}
