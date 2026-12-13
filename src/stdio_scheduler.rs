//! Owner-lane adapter for the actual BufferedStdio substrate.
//! No guest ABI, physical frame allocator, cross-thread worker notification,
//! or authority to authenticate an execution. Trusted caller serializes all
//! methods, supplies live owners and retires only after physical frame access ends.
use crate::buffered_stdio::{Accounting, Admission, BufferedStdio, Error, Owner, SinkTicket, Ticket};
use crate::ready_slots::ReadySlots;
use crate::locality_budget::{LocalityBudget, LocalityStats, Preference};
#[cfg(test)]
use crate::locality_budget::LOCALITY_BYPASS_LIMIT;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome { Admitted, Cancelled, Rejected(Error) }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Resume { pub owner: Owner, pub ticket: Ticket, pub outcome: Outcome }
#[derive(Clone, Copy)]
struct Wait {
    owner: Owner,
    ticket: Ticket,
    retired: bool,
    outcome: Option<Outcome>,
    queued: bool,
    abandoned: bool,
}
/// One continuation per live execution generation on this output descriptor.
/// Slot and ready-credit capacity is fixed at construction. BufferedStdio
/// still owns allocation-backed payloads and internal receipts.
pub struct StdioScheduler {
    channel: BufferedStdio,
    slots: Vec<Option<Wait>>,
    ready: ReadySlots,
    locality: LocalityBudget,
}
impl StdioScheduler {
    pub fn new(records: usize, bytes: usize, waiters: usize, pending_bytes: usize) -> Result<Self, Error> {
        let channel = BufferedStdio::new(records, bytes, waiters, pending_bytes)?;
        Ok(Self { channel, slots: vec![None; waiters], ready: ReadySlots::new(waiters), locality: LocalityBudget::default() })
    }
    pub fn accounting(&self) -> Accounting { self.channel.accounting() }
    pub fn live_waits(&self) -> usize { self.slots.iter().flatten().count() }
    pub fn ready_count(&self) -> usize { self.ready.len() }
    pub fn locality_stats(&self) -> LocalityStats { self.locality.stats() }
    /// This query is for the trusted generation authority, not a guest API.
    fn has_wait(&self, owner: Owner) -> bool {
        self.slots.iter().flatten().any(|w| w.owner == owner)
    }
    fn abandon_owner(&mut self, owner: Owner) {
        if let Some(w) = self.slots.iter().flatten().find(|w| w.owner == owner).copied() {
            self.abandon(owner, w.ticket);
        }
    }
    /// Immediate admission has no continuation reservation. On pressure, an
    /// unused slot is identified before calling owned admission. No other
    /// method can run between these operations on the exclusive owner lane.
    pub fn write(&mut self, owner: Owner, text: &str) -> Result<Admission, Error> {
        if self.slots.iter().flatten().any(|w| w.owner == owner) { return Err(Error::Quota); }
        if self.channel.try_admit_immediate(owner, text)? { return Ok(Admission::Accepted); }
        let idx = self.slots.iter().position(Option::is_none).ok_or(Error::Quota)?;
        let admission = self.channel.admit(owner, text)?;
        if let Admission::Pending(ticket) = admission {
            self.slots[idx] = Some(Wait { owner, ticket, retired: false, outcome: None, queued: false, abandoned: false });
        }
        Ok(admission)
    }
    fn find(&self, owner: Owner, ticket: Ticket) -> Option<usize> {
        self.slots.iter().position(|w| w.is_some_and(|w| w.owner == owner && w.ticket == ticket))
    }
    fn publish(&mut self, idx: usize) {
        let capacity = self.slots.len();
        let w = self.slots[idx].as_mut().expect("live reservation");
        if w.retired && w.outcome.is_some() && !w.queued && !w.abandoned {
            assert!(self.ready.len() < capacity);
            assert!(self.ready.push_back(idx));
            w.queued = true;
        }
    }
    /// Bounded sweep only on an admission-changing event, never periodic
    /// polling. Distinct receipts discovered in a single event are ordered
    /// by slot index; channel record admission itself retains its FIFO.
    fn collect(&mut self) {
        for idx in 0..self.slots.len() {
            let Some(w) = self.slots[idx] else { continue };
            if w.abandoned || w.outcome.is_some() { continue; }
            let receipt = self.channel.take_ready(w.owner, w.ticket).expect("owned waiter or receipt");
            if let Some(result) = receipt {
                self.slots[idx].as_mut().expect("live reservation").outcome = Some(match result {
                    Ok(()) => Outcome::Admitted,
                    Err(e) => Outcome::Rejected(e),
                });
                self.publish(idx);
            }
        }
    }
    /// A successful cancel is pre-admission only. The channel may promote a
    /// different waiter after cancellation; collect those receipts too.
    pub fn cancel(&mut self, owner: Owner, ticket: Ticket) -> bool {
        let Some(idx) = self.find(owner, ticket) else { return false };
        let w = self.slots[idx].expect("live reservation");
        if w.abandoned || w.outcome.is_some() ||
            !self.channel.cancel(owner, ticket) { return false; }
        self.slots[idx].as_mut().expect("live reservation").outcome = Some(Outcome::Cancelled);
        self.publish(idx);
        self.collect();
        true
    }
    /// This is physical carrier retirement, NOT BufferedStdio::retire(owner),
    /// which abandons a generation. The trusted caller must ensure quiescence.
    pub fn retire_carrier(&mut self, owner: Owner, ticket: Ticket) -> bool {
        let Some(idx) = self.find(owner, ticket) else { return false };
        let w = self.slots[idx].as_mut().expect("live reservation");
        if w.retired { return false; }
        w.retired = true;
        if w.abandoned {
            self.slots[idx] = None;
        } else {
            self.publish(idx);
        }
        true
    }
    /// Trusted supervisor abandons an exact suspended operation. It must also
    /// revoke the execution generation at the scheduler authority boundary.
    /// No new calls by that dead generation may subsequently be admitted.
    /// This method does not retract committed output. Retain the reservation
    /// until physical retirement even if all channel receipts are discarded.
    /// Once dispatch has claimed a continuation, cancellation belongs to the
    /// running execution, not this adapter.
    pub fn abandon(&mut self, owner: Owner, ticket: Ticket) -> bool {
        let Some(idx) = self.find(owner, ticket) else { return false };
        let w = self.slots[idx].expect("live reservation");
        if w.abandoned { return false; }
        self.channel.retire(owner);
        if w.queued {
            assert!(self.ready.remove(idx));
        }
        if w.retired {
            self.slots[idx] = None;
        } else {
            let w = self.slots[idx].as_mut().expect("live reservation");
            w.abandoned = true;
            w.queued = false;
        }
        self.collect();
        true
    }
    /// Trusted scheduler consumes exactly once. Slot credit returns when
    /// dispatch is claimed, not when the channel admits the record.
    pub fn dispatch(&mut self) -> Option<Resume> {
        self.dispatch_preferred(None)
    }

    /// Optional caller-supplied locality preference, never execution authority.
    /// A head receives service after at most three younger dispatches while
    /// continuously queued and dispatch calls continue. No wall-clock bound.
    /// Serialized owner lane: removal and credit return are one operation.
    pub fn dispatch_preferred(&mut self, preferred: Option<Owner>) -> Option<Resume> {
        let ready = &self.ready;
        let slots = &self.slots;
        let head = ready.head();
        let mut preferred_slot = None;
        // LocalityBudget distinguishes head (0) from non-head (>0); no
        // ordinal is needed for indexed unlinking. Exact owner is unique.
        let pos = self.locality.select_lazy(ready.len(), preferred.is_some(), || {
            preferred_slot = preferred.and_then(|owner| ready.find(|idx| {
                slots[idx].is_some_and(|w| w.owner == owner)
            }));
            preferred_slot.map_or(Preference::Missing, |idx| {
                Preference::Ready(usize::from(Some(idx) != head))
            })
        })?;
        let idx = if pos == 0 { head } else { preferred_slot }.expect("selected queue entry");
        assert!(self.ready.remove(idx));
        let w = self.slots[idx].take().expect("published reservation");
        assert!(w.retired && w.queued && !w.abandoned);
        Some(Resume { owner: w.owner, ticket: w.ticket, outcome: w.outcome.expect("settled") })
    }
    pub fn take_sink(&mut self) -> Option<(SinkTicket, String)> { self.channel.take_sink() }
    pub fn finish_sink(&mut self, ticket: SinkTicket, success: bool) -> Result<(), Error> {
        let result = self.channel.finish_sink(ticket, success);
        self.collect();
        result
    }
    pub fn seal(&mut self) { self.channel.seal(); self.collect(); }
    pub fn abort(&mut self) { self.channel.abort(); self.collect(); }
    /// Queue drain does not establish that a dispatched guest has finished.
    pub fn drained(&self) -> bool { self.channel.drained() && self.live_waits() == 0 }
}


/// Generation registry indexed by fixed execution slots 1..=executions.
/// The host alone owns start/revoke/reclaim and authenticates calls; Owner is
/// not an unforgeable capability. Reclaim requires externally established
/// quiescence of ALL running frames, not just absence of a stdio wait.
#[derive(Clone, Copy)]
struct Generation {
    epoch: u64,
    phase: u8, // 0 free, 1 live, 2 revoked
}
pub struct AuthorizedStdio {
    scheduler: StdioScheduler,
    generations: Vec<Generation>,
}
impl AuthorizedStdio {
    pub fn new(executions: usize, records: usize, bytes: usize, waiters: usize,
               pending_bytes: usize) -> Result<Self, Error> {
        if !(1..=65_536).contains(&executions) { return Err(Error::Quota); }
        Ok(Self { scheduler: StdioScheduler::new(records, bytes, waiters, pending_bytes)?,
                  generations: vec![Generation { epoch: 0, phase: 0 }; executions] })
    }
    fn index(&self, execution: u64) -> Result<usize, Error> {
        let i = usize::try_from(execution.checked_sub(1).ok_or(Error::InvalidOwner)?)
            .map_err(|_| Error::InvalidOwner)?;
        if i >= self.generations.len() { return Err(Error::InvalidOwner); }
        Ok(i)
    }
    fn live(&self, owner: Owner) -> bool {
        self.index(owner.execution).ok().is_some_and(|i| {
            let g = self.generations[i];
            g.phase == 1 && g.epoch == owner.generation
        })
    }
    /// Start only a reclaimed slot. Never wrap a generation number.
    pub fn start(&mut self, execution: u64) -> Result<Owner, Error> {
        let i = self.index(execution)?;
        let g = &mut self.generations[i];
        if g.phase != 0 { return Err(Error::Quota); }
        g.epoch = g.epoch.checked_add(1).ok_or(Error::Exhausted)?;
        g.phase = 1;
        Ok(Owner { execution, generation: g.epoch })
    }
    pub fn write(&mut self, owner: Owner, text: &str) -> Result<Admission, Error> {
        if !self.live(owner) { return Err(Error::Stale); }
        self.scheduler.write(owner, text)
    }
    /// Revoke before abandoning receipts: no subsequent write or dispatch
    /// from this generation is authorized on this serialized owner lane.
    pub fn revoke(&mut self, owner: Owner) -> bool {
        if !self.live(owner) { return false; }
        let i = self.index(owner.execution).expect("validated slot");
        self.generations[i].phase = 2;
        self.scheduler.abandon_owner(owner);
        true
    }
    /// Trusted supervisor certifies full physical quiescence before calling.
    /// A retained abandoned stdio reservation independently blocks reuse.
    pub fn reclaim_quiesced(&mut self, owner: Owner) -> bool {
        let Ok(i) = self.index(owner.execution) else { return false; };
        let g = self.generations[i];
        if g.phase != 2 || g.epoch != owner.generation || self.scheduler.has_wait(owner) {
            return false;
        }
        self.generations[i].phase = 0;
        true
    }
    pub fn retire_carrier(&mut self, owner: Owner, ticket: Ticket) -> bool {
        // A revoked owner must still be permitted to retire its old carrier.
        self.scheduler.retire_carrier(owner, ticket)
    }
    pub fn cancel(&mut self, owner: Owner, ticket: Ticket) -> bool {
        self.live(owner) && self.scheduler.cancel(owner, ticket)
    }
    pub fn dispatch(&mut self) -> Option<Resume> {
        self.dispatch_preferred(None)
    }
    pub fn dispatch_preferred(&mut self, preferred: Option<Owner>) -> Option<Resume> {
        let preferred = preferred.filter(|owner| self.live(*owner));
        let r = self.scheduler.dispatch_preferred(preferred)?;
        assert!(self.live(r.owner), "revoked continuation reached dispatch");
        Some(r)
    }
    pub fn take_sink(&mut self) -> Option<(SinkTicket, String)> { self.scheduler.take_sink() }
    pub fn finish_sink(&mut self, ticket: SinkTicket, success: bool) -> Result<(), Error> {
        self.scheduler.finish_sink(ticket, success)
    }
    pub fn seal(&mut self) { self.scheduler.seal(); }
    pub fn abort(&mut self) { self.scheduler.abort(); }
    pub fn drained(&self) -> bool { self.scheduler.drained() }
    pub fn locality_stats(&self) -> LocalityStats { self.scheduler.locality_stats() }
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Owner = Owner { execution: 1, generation: 1 };
    const B: Owner = Owner { execution: 2, generation: 1 };
    const C: Owner = Owner { execution: 3, generation: 1 };
    fn pending(a: Admission) -> Ticket {
        match a { Admission::Pending(t) => t, Admission::Accepted => panic!("expected pressure") }
    }
    #[test]
    fn completion_and_retirement_both_orders() {
        for early in [false, true] {
            let mut s = StdioScheduler::new(1, 4, 1, 4).unwrap();
            assert_eq!(s.write(A, "éé"), Ok(Admission::Accepted));
            let t = pending(s.write(B, "x").unwrap());
            assert_eq!(s.write(B, "y"), Err(Error::Quota));
            assert_eq!(s.write(C, "y"), Err(Error::Quota));
            assert!(!s.retire_carrier(A, t));
            let (sink, text) = s.take_sink().unwrap();
            assert_eq!(text, "éé");
            assert_eq!(s.accounting().accepted_bytes, 4);
            if early { assert!(s.retire_carrier(B, t)); }
            assert_eq!(s.dispatch(), None);
            s.finish_sink(sink, true).unwrap();
            assert!(!s.cancel(B, t));
            if !early { assert_eq!(s.dispatch(), None); assert!(s.retire_carrier(B, t)); }
            assert!(!s.retire_carrier(B, t));
            assert_eq!(s.dispatch(), Some(Resume { owner: B, ticket: t, outcome: Outcome::Admitted }));
            assert_eq!(s.dispatch(), None);
            let (sink, text) = s.take_sink().unwrap();
            assert_eq!(text, "x");
            s.finish_sink(sink, true).unwrap();
            assert!(s.drained());
        }
    }
    #[test]
    fn cancellation_promotes_successor_without_barging() {
        let mut s = StdioScheduler::new(2, 4, 2, 8).unwrap();
        s.write(A, "abc").unwrap();
        let b = pending(s.write(B, "xx").unwrap());
        let c = pending(s.write(C, "y").unwrap());
        assert!(s.retire_carrier(C, c));
        assert!(!s.cancel(C, b));
        assert!(s.cancel(B, b));
        assert!(!s.cancel(B, b));
        assert_eq!(s.dispatch(), Some(Resume { owner: C, ticket: c, outcome: Outcome::Admitted }));
        assert!(s.retire_carrier(B, b));
        assert_eq!(s.dispatch(), Some(Resume { owner: B, ticket: b, outcome: Outcome::Cancelled }));
        for expected in ["abc", "y"] {
            let (sink, text) = s.take_sink().unwrap();
            assert_eq!(text, expected);
            s.finish_sink(sink, true).unwrap();
        }
        assert!(s.drained());
    }
    #[test]
    fn terminal_events_settle_once_and_preserve_active_charge() {
        for failed in [false, true] {
            let mut s = StdioScheduler::new(1, 4, 2, 8).unwrap();
            s.write(A, "éé").unwrap();
            let (sink, _) = s.take_sink().unwrap();
            let b = pending(s.write(B, "x").unwrap());
            let c = pending(s.write(C, "y").unwrap());
            assert!(s.retire_carrier(B, b));
            if failed { s.abort(); } else { s.seal(); }
            assert_eq!(s.accounting().accepted_bytes, 4);
            let expected = Outcome::Rejected(if failed { Error::SinkFailed } else { Error::Closed });
            assert_eq!(s.dispatch().unwrap().outcome, expected);
            assert_eq!(s.dispatch(), None);
            assert!(s.retire_carrier(C, c));
            assert_eq!(s.dispatch().unwrap().outcome, expected);
            assert!(!s.drained());
            s.finish_sink(sink, true).unwrap();
            assert_eq!(s.finish_sink(sink, true), Err(Error::Stale));
            assert!(s.drained());
        }
    }
    #[test]
    fn foreign_and_reused_reservations_are_rejected() {
        let mut s = StdioScheduler::new(1, 4, 1, 4).unwrap();
        let mut foreign = StdioScheduler::new(1, 4, 1, 4).unwrap();
        s.write(A, "a").unwrap(); foreign.write(A, "a").unwrap();
        let t = pending(s.write(B, "b").unwrap());
        let f = pending(foreign.write(B, "b").unwrap());
        assert!(!s.cancel(B, f)); assert!(!s.retire_carrier(B, f));
        assert!(s.cancel(B, t)); assert!(s.retire_carrier(B, t)); s.dispatch().unwrap();
        let t2 = pending(s.write(B, "c").unwrap());
        assert_ne!(t, t2);
        assert!(!s.cancel(B, t)); assert!(!s.retire_carrier(B, t));
        assert!(s.cancel(B, t2)); assert!(s.retire_carrier(B, t2)); s.dispatch().unwrap();
        assert_eq!(s.live_waits(), 0);
    }
    #[test]
    fn abandon_before_retirement_holds_credit_and_promotes_successor() {
        let mut s = StdioScheduler::new(2, 4, 2, 8).unwrap();
        s.write(A, "abc").unwrap();
        let b = pending(s.write(B, "xx").unwrap());
        let c = pending(s.write(C, "y").unwrap());
        assert!(s.retire_carrier(C, c));
        assert!(!s.abandon(C, b));
        assert!(s.abandon(B, b));
        assert!(!s.abandon(B, b));
        assert_eq!(s.live_waits(), 2);
        assert_eq!(s.dispatch(), Some(Resume { owner: C, ticket: c, outcome: Outcome::Admitted }));
        assert_eq!(s.live_waits(), 1);
        assert_eq!(s.write(B, "z"), Err(Error::Quota));
        assert!(!s.cancel(B, b));
        assert!(s.retire_carrier(B, b));
        assert!(!s.retire_carrier(B, b));
        assert_eq!(s.live_waits(), 0);
        for expected in ["abc", "y"] {
            let (sink, text) = s.take_sink().unwrap();
            assert_eq!(text, expected);
            s.finish_sink(sink, true).unwrap();
        }
        assert!(s.drained());
    }

    #[test]
    fn abandonment_after_admission_never_retracts_output() {
        for retired in [false, true] {
            let mut s = StdioScheduler::new(1, 4, 1, 4).unwrap();
            s.write(A, "a").unwrap();
            let b = pending(s.write(B, "b").unwrap());
            if retired { assert!(s.retire_carrier(B, b)); }
            let (sink, _) = s.take_sink().unwrap();
            s.finish_sink(sink, true).unwrap();
            assert!(s.abandon(B, b));
            assert_eq!(s.dispatch(), None);
            if !retired {
                assert_eq!(s.live_waits(), 1);
                assert_eq!(s.write(C, "c"), Err(Error::Quota));
                assert!(s.retire_carrier(B, b));
            }
            assert_eq!(s.live_waits(), 0);
            let (sink, text) = s.take_sink().unwrap();
            assert_eq!(text, "b");
            s.finish_sink(sink, true).unwrap();
            assert!(s.drained());
        }
    }

    #[test]
    fn abandonment_after_dispatch_is_rejected() {
        let mut s = StdioScheduler::new(1, 4, 1, 4).unwrap();
        s.write(A, "a").unwrap();
        let b = pending(s.write(B, "b").unwrap());
        assert!(s.cancel(B, b));
        assert!(s.retire_carrier(B, b));
        assert_eq!(s.dispatch().unwrap().outcome, Outcome::Cancelled);
        assert!(!s.abandon(B, b));
        assert_eq!(s.live_waits(), 0);
    }

    #[test]
    fn revoked_generation_cannot_write_or_restart_before_retirement() {
        let mut a = AuthorizedStdio::new(2, 1, 8, 1, 8).unwrap();
        let first = a.start(1).unwrap();
        let writer = a.start(2).unwrap();
        assert_eq!(a.write(first, "old"), Ok(Admission::Accepted));
        let t = pending(a.write(writer, "pending").unwrap());
        assert!(a.revoke(writer));
        assert_eq!(a.write(writer, "invalid"), Err(Error::Stale));
        assert_eq!(a.start(2), Err(Error::Quota));
        assert!(!a.reclaim_quiesced(writer));
        assert!(a.retire_carrier(writer, t));
        assert!(a.reclaim_quiesced(writer));
        let next = a.start(2).unwrap();
        assert_eq!(next.generation, writer.generation + 1);
        assert_eq!(a.write(writer, "old"), Err(Error::Stale));
        assert!(!a.revoke(writer));
        assert!(!a.retire_carrier(writer, t));
        assert_eq!(a.dispatch(), None);
        let (sink, text) = a.take_sink().unwrap();
        assert_eq!(text, "old");
        a.finish_sink(sink, true).unwrap();
        assert_eq!(a.write(next, "new"), Ok(Admission::Accepted));
    }

    #[test]
    fn authority_revokes_ready_but_preserves_admitted_bytes() {
        let mut a = AuthorizedStdio::new(2, 1, 4, 1, 4).unwrap();
        let x = a.start(1).unwrap();
        let y = a.start(2).unwrap();
        a.write(x, "a").unwrap();
        let t = pending(a.write(y, "b").unwrap());
        assert!(a.retire_carrier(y, t));
        let (sink, _) = a.take_sink().unwrap();
        a.finish_sink(sink, true).unwrap();
        assert!(a.revoke(y));
        assert_eq!(a.dispatch(), None);
        assert!(a.reclaim_quiesced(y));
        let (sink, text) = a.take_sink().unwrap();
        assert_eq!(text, "b");
        a.finish_sink(sink, true).unwrap();
        assert!(a.drained());
    }

    #[test]
    fn locality_preference_is_bounded_under_repeated_younger_work() {
        let mut s = StdioScheduler::new(1, 8, 2, 8).unwrap();
        s.write(A, "a").unwrap();
        let b = pending(s.write(B, "b").unwrap());
        assert!(s.cancel(B, b));
        assert!(s.retire_carrier(B, b));
        for i in 0..=LOCALITY_BYPASS_LIMIT {
            let c = pending(s.write(C, "c").unwrap());
            assert!(s.cancel(C, c));
            assert!(s.retire_carrier(C, c));
            let expected = if i == LOCALITY_BYPASS_LIMIT { B } else { C };
            assert_eq!(s.dispatch_preferred(Some(C)).unwrap().owner, expected);
        }
        assert_eq!(s.dispatch().unwrap().owner, C);
        assert_eq!(s.dispatch_preferred(Some(C)), None);
        assert_eq!(s.live_waits(), 0);
        assert_eq!(s.locality_stats(), LocalityStats {
            fifo: 1, preference_hits: 3, preference_misses: 0, forced_fifo: 0,
            budget_fifo_unclassified: 1,
        });
    }

    #[test]
    fn stale_preference_is_fifo_and_unretired_work_is_ineligible() {
        let mut s = StdioScheduler::new(1, 8, 2, 8).unwrap();
        s.write(A, "a").unwrap();
        let b = pending(s.write(B, "b").unwrap());
        let c = pending(s.write(C, "c").unwrap());
        assert!(s.cancel(B, b));
        assert!(s.retire_carrier(B, b));
        assert!(s.cancel(C, c));
        assert_eq!(s.dispatch_preferred(Some(C)).unwrap().owner, B);
        assert_eq!(s.dispatch_preferred(Some(C)), None);
        let b2 = pending(s.write(B, "b2").unwrap());
        assert!(s.cancel(B, b2));
        assert!(s.retire_carrier(B, b2));
        assert!(s.retire_carrier(C, c));
        let stale = Owner { generation: C.generation + 1, ..C };
        assert_eq!(s.dispatch_preferred(Some(stale)).unwrap().owner, B);
        assert_eq!(s.dispatch().unwrap().owner, C);
        assert_eq!(s.dispatch(), None);
    }

    #[test]
    fn generation_exhaustion_does_not_wrap() {
        let mut a = AuthorizedStdio::new(1, 1, 1, 1, 1).unwrap();
        assert_eq!(a.start(0), Err(Error::InvalidOwner));
        assert_eq!(a.start(2), Err(Error::InvalidOwner));
        a.generations[0].epoch = u64::MAX - 1;
        let owner = a.start(1).unwrap();
        assert_eq!(owner.generation, u64::MAX);
        assert!(a.revoke(owner));
        assert!(a.reclaim_quiesced(owner));
        assert_eq!(a.start(1), Err(Error::Exhausted));
        assert_eq!(a.write(owner, "x"), Err(Error::Stale));
    }

}
