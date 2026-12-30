//! Trusted process-local routing. Serialize directory operations, then release
//! the directory lock before running a handler. Only payload ownership moves.
//! A supervisor owns registration and distributes references to allowed peers.
use super::{ArenaHandle, Buffer, Entry, Error, FixedActorArena, Mailbox, Receipt};
use std::collections::BTreeMap;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    Arc,
};

#[derive(Debug)]
struct State {
    open: AtomicBool,
    active: AtomicUsize,
}

/// A reference pins only the identity, never the queue or its payloads.
#[derive(Clone, Debug)]
pub struct Route {
    id: u64,
    incarnation: u64,
    state: Arc<State>,
}
impl Route {
    pub fn incarnation(&self) -> u64 {
        self.incarnation
    }
    pub fn active(&self) -> usize {
        self.state.active.load(SeqCst)
    }
}

struct Endpoint {
    route: Route,
    mailbox: Mailbox,
    staging: FixedActorArena<Buffer, 1>,
    max_active: usize,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        self.route.state.open.store(false, SeqCst);
        self.mailbox.close();
    }
}

#[derive(Default)]
pub struct Router {
    next: u64,
    endpoints: BTreeMap<u64, Endpoint>,
}

/// One invocation owns its accepted buffer until forwarding or physical drop.
/// No reference into another actor's heap escapes the callback.
pub struct Delivery {
    owner: Route,
    payload: Option<Buffer>,
}
impl Delivery {
    /// Shutdown prevents subsequent access. Work admitted before the fence can
    /// finish safely, even if another thread removes the endpoint meanwhile.
    pub fn with_bytes<T>(&mut self, f: impl FnOnce(&mut [u8]) -> T) -> Result<T, Error> {
        if !self.owner.state.open.load(SeqCst) {
            return Err(Error::Closed);
        }
        Ok(f(self.payload.as_mut().ok_or(Error::Stale)?.bytes_mut()))
    }
}
impl Drop for Delivery {
    fn drop(&mut self) {
        drop(self.payload.take());
        self.owner.state.active.fetch_sub(1, SeqCst);
    }
}

impl Router {
    pub fn register(
        &mut self,
        id: u64,
        slots: usize,
        bytes: usize,
        max_active: usize,
    ) -> Result<Route, Error> {
        if self.endpoints.contains_key(&id) {
            return Err(Error::Stale);
        }
        let incarnation = self.next.checked_add(1).ok_or(Error::Stale)?;
        let staging = FixedActorArena::new(id, incarnation, 1).map_err(Error::Destination)?;
        let mailbox = Mailbox::bounded(&staging, slots, bytes);
        let route = Route {
            id,
            incarnation,
            state: Arc::new(State {
                open: AtomicBool::new(true),
                active: AtomicUsize::new(0),
            }),
        };
        self.next = incarnation;
        self.endpoints.insert(
            id,
            Endpoint {
                route: route.clone(),
                mailbox,
                staging,
                max_active,
            },
        );
        Ok(route)
    }

    fn endpoint(&mut self, r: &Route) -> Result<&mut Endpoint, Error> {
        self.endpoints
            .get_mut(&r.id)
            .filter(|e| Arc::ptr_eq(&e.route.state, &r.state))
            .ok_or(Error::Stale)
    }

    pub fn stop(&mut self, r: &Route) -> Result<(), Error> {
        self.endpoint(r)?;
        self.endpoints.remove(&r.id);
        Ok(())
    }

    pub fn queued_bytes(&self, r: &Route) -> Result<usize, Error> {
        self.endpoints
            .get(&r.id)
            .filter(|e| Arc::ptr_eq(&e.route.state, &r.state))
            .map(|e| e.mailbox.queued_bytes())
            .ok_or(Error::Stale)
    }

    pub fn send<const N: usize>(
        &mut self,
        r: &Route,
        from: &mut FixedActorArena<Buffer, N>,
        key: ArenaHandle,
    ) -> Result<Receipt, Error> {
        self.endpoint(r)?.mailbox.send(from, key)
    }

    pub fn cancel(&mut self, r: &Route, receipt: Receipt) -> Result<Buffer, Error> {
        self.endpoint(r)?.mailbox.cancel(receipt)
    }

    pub fn accept(&mut self, r: &Route) -> Result<Option<Delivery>, Error> {
        let e = self.endpoint(r)?;
        if r.active() >= e.max_active {
            return Err(Error::Full);
        }
        let Some(key) = e.mailbox.accept(&mut e.staging)? else {
            return Ok(None);
        };
        let payload = e.staging.take(key).expect("fresh private staging handle");
        r.state.active.fetch_add(1, SeqCst);
        Ok(Some(Delivery {
            owner: r.clone(),
            payload: Some(payload),
        }))
    }

    /// Check both incarnations and reserve capacity before relinquishing the
    /// payload. Forwarding keeps the invocation live until its guard drops.
    pub fn forward(&mut self, delivery: &mut Delivery, to: &Route) -> Result<(), Error> {
        self.endpoint(&delivery.owner)?;
        let len = delivery.payload.as_ref().ok_or(Error::Stale)?.bytes().len();
        let q = &mut self.endpoint(to)?.mailbox;
        q.check_slot()?;
        q.reserve(len)?;
        let buffer = delivery.payload.take().expect("validated payload");
        q.pending.push_back(Entry {
            cancel: None,
            buffer,
        });
        q.bytes += len;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::Witness;
    use super::*;
    use std::sync::Barrier;

    fn enqueue(router: &mut Router, to: &Route, value: u8) -> (Receipt, Arc<AtomicUsize>) {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut buf = Buffer::new(vec![value; 8].into_boxed_slice());
        buf.witness = Some(Witness(drops.clone()));
        let mut from = FixedActorArena::<Buffer, 1>::new(99, 1, 1).unwrap();
        let key = from.try_insert(buf).unwrap();
        let receipt = router.send(to, &mut from, key).unwrap();
        assert!(from.is_empty());
        (receipt, drops)
    }

    #[test]
    fn stop_during_mutation_fences_old_work_but_defers_active_free() {
        let mut router = Router::default();
        let old = router.register(12, 2, 16, 1).unwrap();
        let (receipt, active) = enqueue(&mut router, &old, 7);
        let (_, pending) = enqueue(&mut router, &old, 8);
        let mut delivery = router.accept(&old).unwrap().unwrap();
        assert!(matches!(router.accept(&old), Err(Error::Full)));
        let barrier = Arc::new(Barrier::new(2));
        let peer = barrier.clone();
        let worker = std::thread::spawn(move || {
            delivery
                .with_bytes(|bytes| {
                    bytes[0] = 42;
                    peer.wait();
                    peer.wait();
                    assert_eq!(bytes[0], 42);
                })
                .unwrap();
            delivery
        });
        barrier.wait();
        router.stop(&old).unwrap();
        let fresh = router.register(12, 2, 16, 1).unwrap();
        let counts = (active.load(SeqCst), pending.load(SeqCst), old.active());
        barrier.wait();
        let mut delivery = worker.join().unwrap();
        assert_eq!(counts, (0, 1, 1));
        assert!(fresh.incarnation() > old.incarnation());
        assert_eq!(delivery.with_bytes(|_| ()), Err(Error::Closed));
        assert_eq!(router.forward(&mut delivery, &fresh), Err(Error::Stale));
        assert_eq!(router.stop(&old), Err(Error::Stale));
        assert!(matches!(router.cancel(&fresh, receipt), Err(Error::Stale)));
        assert!(router.accept(&fresh).unwrap().is_none());
        drop(delivery);
        assert_eq!((old.active(), active.load(SeqCst)), (0, 1));
    }

    #[test]
    fn rejected_forward_keeps_payload_and_success_moves_once() {
        let mut router = Router::default();
        let a = router.register(81, 2, 16, 2).unwrap();
        let b = router.register(3, 1, 8, 1).unwrap();
        let c = router.register(27, 1, 7, 1).unwrap();
        let (_, drops) = enqueue(&mut router, &a, 3);
        enqueue(&mut router, &a, 4);
        let mut first = router.accept(&a).unwrap().unwrap();
        let second = router.accept(&a).unwrap().unwrap();
        assert_eq!(a.active(), 2);
        let address = first.with_bytes(|data| data.as_ptr() as usize).unwrap();
        let (receipt, _) = enqueue(&mut router, &b, 5);
        assert_eq!(router.forward(&mut first, &b), Err(Error::Full));
        assert_eq!(router.forward(&mut first, &c), Err(Error::Budget));
        drop(router.cancel(&b, receipt).unwrap());
        router.stop(&b).unwrap();
        let target = router.register(3, 1, 8, 1).unwrap();
        assert_eq!(router.forward(&mut first, &b), Err(Error::Stale));
        router.forward(&mut first, &target).unwrap();
        assert_eq!(router.forward(&mut first, &target), Err(Error::Stale));
        assert_eq!(first.with_bytes(|_| ()), Err(Error::Stale));
        router.stop(&a).unwrap();
        drop((first, second));
        let mut received = router.accept(&target).unwrap().unwrap();
        received
            .with_bytes(|bytes| {
                assert_eq!(bytes.as_ptr() as usize, address);
                assert_eq!(bytes, &[3; 8]);
            })
            .unwrap();
        drop(received);
        assert_eq!(drops.load(SeqCst), 1);
    }

    #[test]
    fn foreign_directory_and_exhaustion_fail_closed() {
        let mut a = Router::default();
        let mut b = Router::default();
        let r = a.register(1, 1, 8, 1).unwrap();
        b.register(1, 1, 8, 1).unwrap();
        assert!(matches!(b.accept(&r), Err(Error::Stale)));
        assert!(a.register(1, 1, 8, 1).is_err());
        a.next = u64::MAX;
        assert!(a.register(2, 1, 8, 1).is_err());
        enqueue(&mut a, &r, 42);
        let mut d = a.accept(&r).unwrap().unwrap();
        drop(a);
        assert_eq!(d.with_bytes(|_| ()), Err(Error::Closed));
    }
}
