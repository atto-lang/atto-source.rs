//! Standalone safe Rust host reference. Staged payload, not direct shared-slot writes.
use std::sync::Mutex;

const CAP: usize = 8;
const END: u64 = u64::MAX;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase { Free, Reserved, Writing, Ready, Cancelled }
#[derive(Clone, Copy)]
struct Slot { ticket: u64, owner: u32, phase: Phase, pending: bool, value: u64 }
const EMPTY: Slot = Slot { ticket: 0, owner: 0, phase: Phase::Free, pending: false, value: 0 };
struct State { head: u64, tail: u64, closed: bool, slots: [Slot; CAP] }
pub struct Queue { state: Mutex<State> }

#[derive(Clone, Copy)]
pub struct Ticket<'a> { queue: &'a Queue, sequence: u64, owner: u32 }
pub struct Reservation<'a> { ticket: Ticket<'a>, armed: bool }
pub struct Writer<'a> { ticket: Ticket<'a>, armed: bool, value: Option<u64> }
#[derive(Debug, PartialEq, Eq)]
pub enum Denial { Closed, Exhausted, Full }
#[derive(Debug, PartialEq, Eq)]
pub enum Revoke { Denied, Settled, Pending }
#[derive(Debug, PartialEq, Eq)]
pub enum Drain { Blocked, Done, Delivered(u64, u64), Cancelled(u64) }

impl Queue {
    pub fn new() -> Self { Self::at(0) }
    fn at(start: u64) -> Self {
        Self { state: Mutex::new(State { head: start, tail: start, closed: false, slots: [EMPTY; CAP] }) }
    }
    fn slot(t: u64) -> usize { (t % CAP as u64) as usize }
    fn exact(&self, t: Ticket<'_>, s: &Slot) -> bool {
        std::ptr::eq(self, t.queue) && s.phase != Phase::Free && s.ticket == t.sequence && s.owner == t.owner
    }
    pub fn reserve(&self, owner: u32) -> Result<Reservation<'_>, Denial> {
        let mut s = self.state.lock().unwrap();
        if s.closed { return Err(Denial::Closed); }
        if s.tail == END { return Err(Denial::Exhausted); }
        if s.tail - s.head == CAP as u64 { return Err(Denial::Full); }
        let sequence = s.tail;
        let i = Self::slot(sequence);
        assert_eq!(s.slots[i].phase, Phase::Free);
        s.slots[i] = Slot { ticket: sequence, owner, phase: Phase::Reserved, ..EMPTY };
        s.tail += 1;
        Ok(Reservation { ticket: Ticket { queue: self, sequence, owner }, armed: true })
    }
    fn begin(&self, t: Ticket<'_>) -> bool {
        let mut s = self.state.lock().unwrap();
        let x = &mut s.slots[Self::slot(t.sequence)];
        if !self.exact(t, x) || x.phase != Phase::Reserved { return false; }
        x.phase = Phase::Writing;
        true
    }
    pub fn revoke(&self, t: Ticket<'_>) -> Revoke {
        let mut s = self.state.lock().unwrap();
        let x = &mut s.slots[Self::slot(t.sequence)];
        if !self.exact(t, x) { return Revoke::Denied; }
        match x.phase {
            Phase::Reserved => { x.phase = Phase::Cancelled; Revoke::Settled }
            Phase::Writing => { x.pending = true; Revoke::Pending }
            _ => Revoke::Denied,
        }
    }
    fn finish(&self, t: Ticket<'_>, value: Option<u64>) -> bool {
        let mut s = self.state.lock().unwrap();
        let x = &mut s.slots[Self::slot(t.sequence)];
        if !self.exact(t, x) || x.phase != Phase::Writing { return false; }
        if let Some(v) = value.filter(|_| !x.pending) { x.value = v; x.phase = Phase::Ready; }
        else { x.phase = Phase::Cancelled; }
        // Deferred revocation is meaningful only while the writer is active.
        x.pending = false;
        true
    }
    pub fn close(&self) { self.state.lock().unwrap().closed = true; }
    pub fn drain(&self) -> Drain {
        let mut s = self.state.lock().unwrap();
        if s.head == s.tail { return if s.closed { Drain::Done } else { Drain::Blocked }; }
        let i = Self::slot(s.head);
        let x = s.slots[i];
        assert_eq!(x.ticket, s.head);
        let result = match x.phase {
            Phase::Ready => Drain::Delivered(x.ticket, x.value),
            Phase::Cancelled => Drain::Cancelled(x.ticket),
            _ => return Drain::Blocked,
        };
        s.slots[i] = EMPTY;
        s.head += 1;
        result
    }
}
impl Default for Queue { fn default() -> Self { Self::new() } }
impl<'a> Reservation<'a> {
    pub fn ticket(&self) -> Ticket<'a> { self.ticket }
    pub fn begin(mut self) -> Option<Writer<'a>> {
        if !self.ticket.queue.begin(self.ticket) { return None; }
        self.armed = false;
        Some(Writer { ticket: self.ticket, armed: true, value: None })
    }
}
impl Drop for Reservation<'_> {
    fn drop(&mut self) { if self.armed { let _ = self.ticket.queue.revoke(self.ticket); } }
}
impl Writer<'_> {
    pub fn write(&mut self, value: u64) { self.value = Some(value); }
    pub fn finish(mut self) -> bool {
        let ok = self.ticket.queue.finish(self.ticket, self.value);
        self.armed = false;
        ok
    }
}
impl Drop for Writer<'_> {
    fn drop(&mut self) { if self.armed { let _ = self.ticket.queue.finish(self.ticket, None); } }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revocation_and_fifo() {
        let q = Queue::new();
        let a = q.reserve(0).unwrap(); let ta = a.ticket();
        let b = q.reserve(1).unwrap(); let tb = b.ticket();
        let mut w = a.begin().unwrap();
        assert_eq!(q.revoke(ta), Revoke::Pending);
        assert_eq!(q.revoke(ta), Revoke::Pending);
        assert_eq!(q.revoke(tb), Revoke::Settled);
        assert!(b.begin().is_none());
        assert_eq!(q.drain(), Drain::Blocked);
        w.write(12); assert!(w.finish());
        assert_eq!(q.drain(), Drain::Cancelled(0));
        assert_eq!(q.drain(), Drain::Cancelled(1));
        for i in 2..20 {
            let mut w = q.reserve(0).unwrap().begin().unwrap(); w.write(i); assert!(w.finish());
            assert_eq!(q.drain(), Drain::Delivered(i, i));
        }
        assert_eq!(q.revoke(ta), Revoke::Denied);
        assert_eq!(q.revoke(tb), Revoke::Denied);
    }
    #[test]
    fn drop_and_foreign_queue() {
        let a = Queue::new(); let b = Queue::new();
        let r = a.reserve(0).unwrap(); let ticket = r.ticket();
        let other = b.reserve(0).unwrap();
        assert_eq!(b.revoke(ticket), Revoke::Denied);
        drop(r); assert_eq!(a.drain(), Drain::Cancelled(0));
        drop(other.begin().unwrap()); assert_eq!(b.drain(), Drain::Cancelled(0));
    }
    #[test]
    fn empty_writer_and_revocation_metadata_settle() {
        let q = Queue::new();
        for pending in [false, true] {
            let reservation = q.reserve(7).unwrap();
            let ticket = reservation.ticket();
            let writer = reservation.begin().unwrap();
            if pending { assert_eq!(q.revoke(ticket), Revoke::Pending); }
            assert!(writer.finish());
            {
                let state = q.state.lock().unwrap();
                let slot = &state.slots[Queue::slot(ticket.sequence)];
                assert_eq!(slot.phase, Phase::Cancelled);
                assert!(!slot.pending);
            }
            assert_eq!(q.drain(), Drain::Cancelled(ticket.sequence));
        }
    }
    #[test]
    fn capacity_and_exhaustion() {
        let q = Queue::at(END - 17);
        for _ in 0..2 {
            let reservations: Vec<_> = (0..CAP).map(|_| q.reserve(0).unwrap()).collect();
            assert!(matches!(q.reserve(0), Err(Denial::Full)));
            drop(reservations);
            for _ in 0..CAP { assert!(matches!(q.drain(), Drain::Cancelled(_))); }
        }
        let mut w = q.reserve(0).unwrap().begin().unwrap(); w.write(42); assert!(w.finish());
        assert_eq!(q.drain(), Drain::Delivered(END - 1, 42));
        assert!(matches!(q.reserve(0), Err(Denial::Exhausted)));
        q.close(); assert_eq!(q.drain(), Drain::Done);
        assert!(matches!(q.reserve(0), Err(Denial::Closed)));
    }
    // Match Java's forced close/drain schedules, adding active-writer revocation.
    #[test]
    fn forced_close_drain_at_ticket_boundaries() {
        for start in [0, (i64::MAX as u64) - 3, END - CAP as u64] {
            for cancel_head in [false, true] {
                let q = Queue::at(start);
                let reservations: Vec<_> = (0..CAP).map(|i| q.reserve(i as u32).unwrap()).collect();
                let tickets: Vec<_> = reservations.iter().map(|r| r.ticket()).collect();
                for (i, ticket) in tickets.iter().enumerate() {
                    assert_eq!(ticket.sequence, start + i as u64);
                }
                if start == END - CAP as u64 {
                    assert!(matches!(q.reserve(99), Err(Denial::Exhausted)));
                } else {
                    assert!(matches!(q.reserve(99), Err(Denial::Full)));
                }
                let mut writers: Vec<_> = reservations.into_iter().map(|r| r.begin().unwrap()).collect();
                for i in (1..CAP).rev() {
                    let mut writer = writers.pop().unwrap();
                    writer.write(i as u64);
                    assert!(writer.finish());
                }
                let mut head = writers.pop().unwrap();
                head.write(0);
                if cancel_head {
                    assert_eq!(q.revoke(tickets[0]), Revoke::Pending);
                }
                q.close();
                assert!(matches!(q.reserve(99), Err(Denial::Closed)));
                assert_eq!(q.drain(), Drain::Blocked);
                assert_eq!(q.revoke(tickets[1]), Revoke::Denied);
                assert!(head.finish());
                {
                    let state = q.state.lock().unwrap();
                    assert!(state.slots.iter().all(|slot| !slot.pending));
                }
                for i in 0..CAP {
                    let ticket = start + i as u64;
                    let expected = if i == 0 && cancel_head { Drain::Cancelled(ticket) }
                        else { Drain::Delivered(ticket, i as u64) };
                    assert_eq!(q.drain(), expected);
                }
                assert_eq!(q.drain(), Drain::Done);
                assert_eq!(q.drain(), Drain::Done);
                for ticket in tickets { assert_eq!(q.revoke(ticket), Revoke::Denied); }
                let state = q.state.lock().unwrap();
                assert_eq!(state.head, state.tail);
                assert!(state.slots.iter().all(|slot| slot.phase == Phase::Free));
            }
        }
    }
    #[test]
    fn concurrent_scoped_producers() {
        let q = Queue::new();
        std::thread::scope(|scope| {
            let mut producers = Vec::new();
            for p in 0..4 {
                let q = &q;
                producers.push(scope.spawn(move || {
                    for i in 0..1000 {
                        let r = loop {
                            match q.reserve(p) { Ok(r) => break r, Err(Denial::Full) => std::thread::yield_now(), Err(e) => panic!("{e:?}") }
                        };
                        let t = r.ticket();
                        let mut w = r.begin().unwrap();
                        w.write((p as u64) * 1000 + i);
                        if i % 7 == 0 { assert_eq!(q.revoke(t), Revoke::Pending); }
                        assert!(w.finish());
                    }
                }));
            }
            let consumer = scope.spawn(|| {
                let mut next = 0;
                let mut delivered = 0;
                let mut cancelled = 0;
                let mut seen = [false; 4000];
                loop {
                    match q.drain() {
                        Drain::Delivered(t, value) => {
                            assert_eq!(t, next);
                            assert!(value < 4000 && (value % 1000) % 7 != 0);
                            assert!(!seen[value as usize]);
                            seen[value as usize] = true;
                            next += 1; delivered += 1;
                        }
                        Drain::Cancelled(t) => { assert_eq!(t, next); next += 1; cancelled += 1; }
                        Drain::Blocked => std::thread::yield_now(),
                        Drain::Done => break,
                    }
                }
                assert_eq!((next, delivered, cancelled), (4000, 3428, 572));
                for (value, observed) in seen.into_iter().enumerate() {
                    assert_eq!(observed, (value % 1000) % 7 != 0);
                }
            });
            for p in producers { p.join().unwrap(); }
            q.close(); consumer.join().unwrap();
        });
    }
}
