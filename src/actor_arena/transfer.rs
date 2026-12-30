//! Trusted same-process host transport for independently allocated byte buffers.
//! A bounded FIFO, serialized by exclusive access. Each receiver incarnation
//! must own a fresh mailbox. No guest pointers, borrowed slices or tenant imports.
//! The payload charge covers queued bytes only. This is not a process quota.
use super::{ArenaError, ArenaHandle, FixedActorArena};
use std::sync::Arc;
#[path = "transfer/router.rs"]
pub mod router;

/// The payload uses the global allocator and can outlive its source arena.
/// No Clone implementation. A successful take invalidates the original handle.
#[derive(Debug)]
pub struct Buffer {
    bytes: Box<[u8]>,
    #[cfg(test)]
    witness: Option<Witness>,
}
impl Buffer {
    pub fn new(bytes: Box<[u8]>) -> Self {
        Self {
            bytes,
            #[cfg(test)]
            witness: None,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Closed,
    Full,
    Budget,
    Allocation,
    Empty,
    Source(ArenaError),
    Destination(ArenaError),
    Stale,
}

/// Only the matching send may recover its unaccepted payload. Arc identity
/// remains unique while an old receipt exists, even across mailbox replacement.
#[derive(Debug)]
pub struct Receipt(Arc<()>);

struct Entry {
    cancel: Option<Arc<()>>,
    buffer: Buffer,
}
pub struct Mailbox {
    receiver: (u64, u64, u64),
    limit: usize,
    slots: usize,
    bytes: usize,
    closed: bool,
    pending: std::collections::VecDeque<Entry>,
}
impl Mailbox {
    pub fn new<const N: usize>(receiver: &FixedActorArena<Buffer, N>, limit: usize) -> Self {
        Self::bounded(receiver, 1, limit)
    }
    /// Both limits are hard bounds. A zero slot count rejects all admission.
    pub fn bounded<const N: usize>(receiver: &FixedActorArena<Buffer, N>, slots: usize, limit: usize) -> Self {
        Self {
            receiver: (receiver.actor_id, receiver.incarnation, receiver.arena_id),
            limit,
            slots,
            bytes: 0,
            closed: false,
            pending: Default::default(),
        }
    }
    pub fn queued_bytes(&self) -> usize {
        self.bytes
    }
    pub fn queued_messages(&self) -> usize {
        self.pending.len()
    }

    fn check_slot(&self) -> Result<(), Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if self.pending.len() >= self.slots {
            return Err(Error::Full);
        }
        Ok(())
    }
    fn reserve(&mut self, len: usize) -> Result<(), Error> {
        if len > self.limit - self.bytes {
            return Err(Error::Budget);
        }
        self.pending.try_reserve(1).map_err(|_| Error::Allocation)
    }
    /// Allocate directly in escrow. No guest handle or cancellation right is
    /// minted. Only publish after both the queue and the body have storage.
    pub fn try_send_zeroed(&mut self, len: usize) -> Result<(), Error> {
        self.check_slot()?;
        if len == 0 {
            return Err(Error::Empty);
        }
        self.reserve(len)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| Error::Allocation)?;
        bytes.resize(len, 0);
        self.pending.push_back(Entry {
            cancel: None,
            buffer: Buffer::new(bytes.into_boxed_slice()),
        });
        self.bytes += len;
        Ok(())
    }
    /// Every rejection leaves the source slot and generation untouched.
    pub fn send<const N: usize>(&mut self, from: &mut FixedActorArena<Buffer, N>, key: ArenaHandle) -> Result<Receipt, Error> {
        self.check_slot()?;
        let len = from.get(key).map_err(Error::Source)?.bytes.len();
        self.reserve(len)?;
        let id = Arc::new(());
        let buffer = from.take(key).map_err(Error::Source)?;
        self.pending.push_back(Entry {
            cancel: Some(id.clone()),
            buffer,
        });
        self.bytes += len;
        Ok(Receipt(id))
    }
    pub fn accept<const N: usize>(&mut self, into: &mut FixedActorArena<Buffer, N>) -> Result<Option<ArenaHandle>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let (actor, incarnation, arena) = self.receiver;
        into.bind_context(actor, incarnation, arena).map_err(Error::Destination)?;
        let Some(Entry { cancel, buffer }) = self.pending.pop_front() else {
            return Ok(None);
        };
        let len = buffer.bytes.len();
        match into.try_insert(buffer) {
            Ok(h) => {
                self.bytes -= len;
                Ok(Some(h))
            }
            Err((e, buffer)) => {
                // Reuse the slot that pop_front just vacated.
                self.pending.push_front(Entry { cancel, buffer });
                Err(Error::Destination(e))
            }
        }
    }
    pub fn cancel(&mut self, receipt: Receipt) -> Result<Buffer, Error> {
        let index = self
            .pending
            .iter()
            .position(|e| e.cancel.as_ref().is_some_and(|id| Arc::ptr_eq(id, &receipt.0)))
            .ok_or(Error::Stale)?;
        let entry = self.pending.remove(index).expect("located under exclusive access");
        self.bytes -= entry.buffer.bytes.len();
        Ok(entry.buffer)
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.pending.clear();
        self.bytes = 0;
    }
}

// Fields drop in declaration order. Observe retirement after the Box is dropped.
#[cfg(test)]
#[derive(Debug)]
struct Witness(Arc<std::sync::atomic::AtomicUsize>);
#[cfg(test)]
impl Drop for Witness {
    fn drop(&mut self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Barrier, Mutex,
    };
    use std::thread;
    type Arena = FixedActorArena<Buffer, 1>;
    fn source(n: usize) -> (Arena, ArenaHandle, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let mut a = Arena::new(1, 1, 1).unwrap();
        let mut b = Buffer::new(vec![0; n].into_boxed_slice());
        b.witness = Some(Witness(count.clone()));
        for (i, x) in b.bytes_mut().iter_mut().enumerate() {
            *x = pattern(i);
        }
        let h = a.try_insert(b).unwrap();
        (a, h, count)
    }
    fn pattern(i: usize) -> u8 {
        (i as u64).wrapping_mul(0x9e3779b97f4a7c15).to_be_bytes()[0]
    }

    fn relay(n: usize, threaded: bool) {
        let (mut a, key, count) = source(n);
        let address = a.get(key).unwrap().bytes().as_ptr() as usize;
        let mut b = Arena::new(2, 1, 1).unwrap();
        let mut ab = Mailbox::new(&b, n);
        let ticket = ab.send(&mut a, key).unwrap();
        assert!(a.get(key).is_err());
        drop(a);
        assert_eq!(ab.queued_bytes(), n);
        assert_eq!(count.load(SeqCst), 0);
        let middle = move || {
            let k = ab.accept(&mut b).unwrap().unwrap();
            assert_eq!(ab.queued_bytes(), 0);
            assert!(matches!(ab.cancel(ticket), Err(Error::Stale)));
            let payload = b.get_mut(k).unwrap();
            assert_eq!(address, payload.bytes().as_ptr() as usize);
            for (i, x) in payload.bytes_mut().iter_mut().enumerate() {
                assert_eq!(*x, pattern(i));
                *x ^= 0xa5;
            }
            let c = Arena::new(3, 1, 1).unwrap();
            let mut bc = Mailbox::new(&c, n);
            drop(bc.send(&mut b, k).unwrap());
            drop(b);
            (bc, c)
        };
        let (mut bc, mut c) = if threaded {
            thread::spawn(middle).join().unwrap()
        } else {
            middle()
        };
        assert_eq!(count.load(SeqCst), 0);
        let last = move || {
            let k = bc.accept(&mut c).unwrap().unwrap();
            let payload = c.get(k).unwrap();
            assert_eq!(address, payload.bytes().as_ptr() as usize);
            assert_eq!(payload.bytes().len(), n);
            for (i, x) in payload.bytes().iter().enumerate() {
                assert_eq!(*x, pattern(i) ^ 0xa5);
            }
            drop(c);
            assert_eq!(count.load(SeqCst), 1);
        };
        if threaded {
            thread::spawn(last).join().unwrap()
        } else {
            last()
        }
    }
    #[test]
    fn relay_small() {
        relay(4097, false);
        relay(4097, true);
    }
    #[test]
    #[ignore = "explicit large-buffer qualification"]
    fn relay_100_mib() {
        relay(100 * 1024 * 1024, false);
        relay(100 * 1024 * 1024, true);
    }

    #[test]
    fn rejection_retry_and_stale_receipts() {
        let (mut a, h, count) = source(8);
        let mut b = Arena::new(2, 1, 1).unwrap();
        assert!(matches!(Mailbox::new(&b, 7).send(&mut a, h), Err(Error::Budget)));
        let mut m = Mailbox::new(&b, 8);
        let old = m.send(&mut a, h).unwrap();
        let occupied = b.try_insert(Buffer::new(Box::new([]))).unwrap();
        assert!(matches!(m.send(&mut b, occupied), Err(Error::Full)));
        assert_eq!(m.accept(&mut b), Err(Error::Destination(ArenaError::CapacityExhausted)));
        assert_eq!(m.queued_bytes(), 8);
        drop(b.take(occupied).unwrap());
        let k = m.accept(&mut b).unwrap().unwrap();
        let current = m.send(&mut b, k).unwrap();
        assert!(matches!(m.cancel(old), Err(Error::Stale)));
        let recovered = m.cancel(current).unwrap();
        assert_eq!(m.queued_bytes(), 0);
        assert_eq!(count.load(SeqCst), 0);
        let fresh = a.try_insert(recovered).unwrap();
        assert!(matches!(m.send(&mut a, h), Err(Error::Source(ArenaError::StaleGeneration))));
        m.close();
        assert!(matches!(m.send(&mut a, fresh), Err(Error::Closed)));
        assert!(a.get(fresh).is_ok());
        drop(a);
        assert_eq!(count.load(SeqCst), 1);
    }

    #[test]
    fn shutdown_and_replacement() {
        let (mut a, h, count) = source(1);
        let dest = Arena::new(2, 1, 1).unwrap();
        let mut m = Mailbox::new(&dest, 1);
        let old = m.send(&mut a, h).unwrap();
        m.close();
        m.close();
        assert_eq!(count.load(SeqCst), 1);
        let (mut b, k, other) = source(1);
        let mut next = Mailbox::new(&dest, 1);
        next.send(&mut b, k).unwrap();
        assert!(matches!(next.cancel(old), Err(Error::Stale)));
        drop(next);
        assert_eq!(other.load(SeqCst), 1);
    }

    #[test]
    fn accept_cancel_close_race() {
        for _ in 0..64 {
            let (mut a, h, count) = source(256);
            let mut b = Arena::new(2, 1, 1).unwrap();
            let mut m = Mailbox::new(&b, 256);
            let ticket = m.send(&mut a, h).unwrap();
            drop(a);
            let lock = Mutex::new(m);
            let gate = Barrier::new(3);
            thread::scope(|s| {
                let accept = s.spawn(|| {
                    gate.wait();
                    let result = lock.lock().unwrap().accept(&mut b);
                    matches!(result, Ok(Some(_)))
                });
                let cancel = s.spawn(|| {
                    gate.wait();
                    lock.lock().unwrap().cancel(ticket).is_ok()
                });
                gate.wait();
                let closed = {
                    let mut m = lock.lock().unwrap();
                    let pending = m.queued_bytes() != 0;
                    m.close();
                    pending
                };
                assert_eq!(
                    usize::from(accept.join().unwrap()) + usize::from(cancel.join().unwrap()) + usize::from(closed),
                    1
                );
            });
            drop(b);
            assert_eq!(count.load(SeqCst), 1);
        }
    }
    #[test]
    fn wrong_destination_cannot_consume_or_release_escrow() {
        let (mut a, h, count) = source(37);
        let mut b = Arena::new(2, 7, 3).unwrap();
        let mut m = Mailbox::new(&b, 37);
        m.send(&mut a, h).unwrap();
        drop(a);
        for (actor, inc, arena, error) in [
            (1, 7, 3, ArenaError::WrongOwner),
            (2, 8, 3, ArenaError::WrongIncarnation),
            (2, 7, 4, ArenaError::WrongArena),
        ] {
            let mut wrong = Arena::new(actor, inc, arena).unwrap();
            assert_eq!(m.accept(&mut wrong), Err(Error::Destination(error)));
            assert!(wrong.is_empty());
            assert_eq!(m.queued_bytes(), 37);
            assert_eq!(count.load(SeqCst), 0);
        }
        let k = m.accept(&mut b).unwrap().unwrap();
        assert_eq!(b.get(k).unwrap().bytes().len(), 37);
        assert_eq!(m.accept(&mut b), Ok(None));
        drop(b);
        assert_eq!(count.load(SeqCst), 1);
    }
    // Enumerate all length-six schedules after a committed send. A fresh
    // receiver and one cancellation right per trace keep the state finite.
    #[test]
    fn bounded_settlement_histories() {
        for trace in 0..5usize.pow(6) {
            let (mut a, h, count) = source(1);
            let mut b = Arena::new(2, 1, 1).unwrap();
            let mut wrong = Arena::new(2, 2, 1).unwrap();
            let mut m = Mailbox::new(&b, 1);
            let mut receipt = Some(m.send(&mut a, h).unwrap());
            let mut recovered = None;
            let mut sender = Some(a);
            let mut pending = true;
            let mut closed = false;
            let mut steps = trace;
            for _ in 0..6 {
                match steps % 5 {
                    0 => {
                        let result = m.accept(&mut b);
                        if closed {
                            assert_eq!(result, Err(Error::Closed));
                        } else {
                            assert_eq!(result.unwrap().is_some(), pending);
                        }
                        pending = false;
                    }
                    1 => {
                        if let Some(ticket) = receipt.take() {
                            let result = m.cancel(ticket);
                            assert_eq!(result.is_ok(), pending);
                            recovered = result.ok();
                            pending = false;
                        }
                    }
                    2 => {
                        m.close();
                        closed = true;
                        pending = false;
                    }
                    3 => {
                        drop(sender.take());
                    }
                    _ => {
                        let error = if closed {
                            Error::Closed
                        } else {
                            Error::Destination(ArenaError::WrongIncarnation)
                        };
                        assert_eq!(m.accept(&mut wrong), Err(error));
                    }
                }
                steps /= 5;
                assert!(wrong.is_empty());
                assert_eq!(m.queued_bytes(), usize::from(pending));
                assert_eq!(
                    m.queued_bytes() + b.len() + usize::from(recovered.is_some()) + count.load(SeqCst),
                    1,
                    "trace {trace}"
                );
            }
            drop((sender, b, recovered, m));
            assert_eq!(count.load(SeqCst), 1, "trace {trace}");
        }
    }
}

#[cfg(test)]
mod fifo_tests {
    use super::*;
    type Arena = FixedActorArena<Buffer, 1>;
    #[test]
    fn mixed_entries_keep_order_and_charge_on_retry_and_cancellation() {
        let mut sender = Arena::new(1, 1, 1).unwrap();
        let mut receiver = Arena::new(2, 1, 1).unwrap();
        let mut queue = Mailbox::bounded(&receiver, 3, 10);
        queue.try_send_zeroed(3).unwrap();
        let h = sender.try_insert(Buffer::new(vec![7; 4].into_boxed_slice())).unwrap();
        let ticket = queue.send(&mut sender, h).unwrap();
        assert_eq!(queue.try_send_zeroed(4), Err(Error::Budget));
        queue.try_send_zeroed(2).unwrap();
        assert_eq!(queue.try_send_zeroed(1), Err(Error::Full));
        assert_eq!((queue.queued_messages(), queue.queued_bytes()), (3, 9));
        let recovered = queue.cancel(ticket).unwrap();
        assert_eq!(recovered.bytes(), &[7; 4]);
        let h = sender.try_insert(recovered).unwrap();
        let ticket = queue.send(&mut sender, h).unwrap();
        let first = queue.accept(&mut receiver).unwrap().unwrap();
        assert_eq!(queue.accept(&mut receiver), Err(Error::Destination(ArenaError::CapacityExhausted)));
        assert_eq!((queue.queued_messages(), queue.queued_bytes()), (2, 6));
        assert_eq!(receiver.take(first).unwrap().bytes(), &[0; 3]);
        for expected in [&[0u8; 2][..], &[7u8; 4][..]] {
            let k = queue.accept(&mut receiver).unwrap().unwrap();
            assert_eq!(receiver.take(k).unwrap().bytes(), expected);
        }
        assert!(matches!(queue.cancel(ticket), Err(Error::Stale)));
        assert_eq!((queue.queued_messages(), queue.queued_bytes()), (0, 0));
    }
    #[test]
    fn capacity_overflow_empty_and_shutdown_leave_no_charge() {
        let receiver = Arena::new(2, 1, 1).unwrap();
        let mut q = Mailbox::bounded(&receiver, 2, usize::MAX);
        assert_eq!(q.try_send_zeroed(0), Err(Error::Empty));
        assert_eq!(q.try_send_zeroed(usize::MAX), Err(Error::Allocation));
        assert_eq!((q.queued_messages(), q.queued_bytes()), (0, 0));
        q.try_send_zeroed(3).unwrap();
        q.try_send_zeroed(4).unwrap();
        q.close();
        q.close();
        assert_eq!(q.try_send_zeroed(1), Err(Error::Closed));
        assert_eq!((q.queued_messages(), q.queued_bytes()), (0, 0));
        assert_eq!(Mailbox::bounded(&receiver, 0, 100).try_send_zeroed(1), Err(Error::Full));
    }

    #[test]
    fn concurrent_admission_cannot_oversubscribe_bytes_or_slots() {
        use std::sync::{Barrier, Mutex};
        let mut receiver = Arena::new(2, 1, 1).unwrap();
        for (slots, budget, expected) in [(4, 100, 4), (12, 31, 3)] {
            let q = Mutex::new(Mailbox::bounded(&receiver, slots, budget));
            let gate = Barrier::new(16);
            std::thread::scope(|scope| {
                for _ in 0..16 {
                    scope.spawn(|| {
                        gate.wait();
                        assert!(matches!(
                            q.lock().unwrap().try_send_zeroed(10),
                            Ok(()) | Err(Error::Full | Error::Budget)
                        ));
                    });
                }
            });
            let mut q = q.into_inner().unwrap();
            assert_eq!((q.queued_messages(), q.queued_bytes()), (expected, 10 * expected));
            while let Some(h) = q.accept(&mut receiver).unwrap() {
                drop(receiver.take(h).unwrap());
            }
            assert_eq!(q.queued_bytes(), 0);
        }
    }
}
