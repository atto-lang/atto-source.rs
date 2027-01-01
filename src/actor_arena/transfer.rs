//! Trusted same-process host transport for independently allocated byte buffers.
//! A single pending slot, serialized by exclusive access. Each receiver incarnation
//! must own a fresh mailbox. No guest pointers, borrowed slices or tenant imports.
//! The payload charge covers queued bytes only. This is not a process quota.
use super::{ArenaError, ArenaHandle, FixedActorArena};
use std::sync::Arc;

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
    Source(ArenaError),
    Destination(ArenaError),
    Stale,
}

/// Only the matching send may recover its unaccepted payload. Arc identity
/// remains unique while an old receipt exists, even across mailbox replacement.
#[derive(Debug)]
pub struct Receipt(Arc<()>);

pub struct Mailbox {
    receiver: (u64, u64, u64),
    limit: usize,
    closed: bool,
    pending: Option<(Arc<()>, Buffer)>,
}
impl Mailbox {
    pub fn new<const N: usize>(receiver: &FixedActorArena<Buffer, N>, limit: usize) -> Self {
        Self {
            receiver: (receiver.actor_id, receiver.incarnation, receiver.arena_id),
            limit,
            closed: false,
            pending: None,
        }
    }
    pub fn queued_bytes(&self) -> usize {
        self.pending.as_ref().map_or(0, |(_, b)| b.bytes.len())
    }

    /// Every rejection leaves the source slot and generation untouched.
    pub fn send<const N: usize>(&mut self, from: &mut FixedActorArena<Buffer, N>, key: ArenaHandle) -> Result<Receipt, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if self.pending.is_some() {
            return Err(Error::Full);
        }
        if from.get(key).map_err(Error::Source)?.bytes.len() > self.limit {
            return Err(Error::Budget);
        }
        let id = Arc::new(());
        let receipt = Receipt(id.clone());
        let buffer = from.take(key).map_err(Error::Source)?;
        self.pending = Some((id, buffer));
        Ok(receipt)
    }

    /// Bind delivery to the scheduler-issued actor, incarnation and arena triple.
    /// The supervisor must never reuse a live identity. Admission failure preserves escrow.
    pub fn accept<const N: usize>(&mut self, into: &mut FixedActorArena<Buffer, N>) -> Result<Option<ArenaHandle>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        let (actor, incarnation, arena) = self.receiver;
        into.bind_context(actor, incarnation, arena).map_err(Error::Destination)?;
        let Some((id, buffer)) = self.pending.take() else { return Ok(None) };
        match into.try_insert(buffer) {
            Ok(handle) => Ok(Some(handle)),
            Err((why, buffer)) => {
                self.pending = Some((id, buffer));
                Err(Error::Destination(why))
            }
        }
    }

    pub fn cancel(&mut self, receipt: Receipt) -> Result<Buffer, Error> {
        match &self.pending {
            Some((id, _)) if Arc::ptr_eq(id, &receipt.0) => Ok(self.pending.take().unwrap().1),
            _ => Err(Error::Stale),
        }
    }

    /// Terminal receiver shutdown consumes any committed, unaccepted payload.
    pub fn close(&mut self) {
        self.closed = true;
        self.pending = None;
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
