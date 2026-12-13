//! Host-only retained supervisor anchor. Not production actor lowering.
//! Preallocate both the cell and the immutable Arc payload before failure.
//! The host must keep its root until verified disposition. There is no reset
//! or discharge API, and possession of a capability is not authentication.
use std::sync::{Arc, Mutex, TryLockError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Identity {
    pub path: u64,
    pub actor: u64,
    pub incarnation: u64,
}

#[derive(Debug)]
pub struct Frozen<T> {
    pub identity: Identity,
    pub sealed: bool,
    pub reserved: bool,
    pub payload: T,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Foreign,
    NotSealed,
    Occupied,
    Busy,
    Poisoned,
}

#[must_use]
#[derive(Debug)]
pub struct Rejected<T> {
    pub reason: Refusal,
    pub value: Arc<Frozen<T>>,
}

#[must_use]
#[derive(Debug)]
pub enum Claim<T> {
    Acquired(Arc<Frozen<T>>),
    Empty,
    Busy,
    Poisoned,
    AlreadyClaimed,
    NotPoisoned,
}

#[must_use]
#[derive(Debug)]
pub enum Observation<T> {
    Held { value: Arc<Frozen<T>>, claimed: bool, poisoned: bool },
    Empty { poisoned: bool },
    Busy,
}

enum State<T> {
    Local,
    Offered(Arc<Frozen<T>>),
    Claimed(Arc<Frozen<T>>),
}

struct Cell<T> {
    identity: Identity,
    state: Mutex<State<T>>,
}

/// Unique host root; keeps the payload even after a claimant drops its receipt.
pub struct Anchor<T> {
    cell: Arc<Cell<T>>,
}

/// Unique actor-side publisher (not Clone).
pub struct Publisher<T> {
    cell: Arc<Cell<T>>,
}

pub struct Receiver<T> {
    cell: Arc<Cell<T>>,
}
impl<T> Clone for Receiver<T> {
    fn clone(&self) -> Self {
        Self { cell: Arc::clone(&self.cell) }
    }
}

pub fn setup<T>(identity: Identity) -> (Anchor<T>, Publisher<T>) {
    let cell = Arc::new(Cell { identity, state: Mutex::new(State::Local) });
    (Anchor { cell: Arc::clone(&cell) }, Publisher { cell })
}

impl<T> Publisher<T> {
    /// Refusal returns the exact preexisting Arc. Caller must not retain mutable
    /// payload aliases; interior mutability of T is outside this reference.
    pub fn offer(&mut self, value: Arc<Frozen<T>>) -> Result<(), Rejected<T>> {
        if value.identity != self.cell.identity {
            return Err(Rejected { reason: Refusal::Foreign, value });
        }
        if !value.sealed || value.reserved {
            return Err(Rejected { reason: Refusal::NotSealed, value });
        }
        let mut state = match self.cell.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => return Err(Rejected { reason: Refusal::Busy, value }),
            Err(TryLockError::Poisoned(_)) => return Err(Rejected { reason: Refusal::Poisoned, value }),
        };
        if !matches!(&*state, State::Local) {
            return Err(Rejected { reason: Refusal::Occupied, value });
        }
        *state = State::Offered(value);
        Ok(())
    }
}

// No callback or user destructor runs during this transition: the old Arc is
// replaced only after two live references to its exact payload exist.
fn claim_locked<T>(state: &mut State<T>) -> Claim<T> {
    let value = match state {
        State::Local => return Claim::Empty,
        State::Claimed(_) => return Claim::AlreadyClaimed,
        State::Offered(value) => Arc::clone(value),
    };
    *state = State::Claimed(Arc::clone(&value));
    Claim::Acquired(value)
}

impl<T> Receiver<T> {
    pub fn claim(&self) -> Claim<T> {
        match self.cell.state.try_lock() {
            Ok(mut state) => claim_locked(&mut *state),
            Err(TryLockError::WouldBlock) => Claim::Busy,
            Err(TryLockError::Poisoned(_)) => Claim::Poisoned,
        }
    }
}

impl<T> Anchor<T> {
    pub fn receiver(&self) -> Receiver<T> {
        Receiver { cell: Arc::clone(&self.cell) }
    }

    /// Trusted root observation only, not a second claim or disposition.
    pub fn retained(&self) -> Observation<T> {
        let (state, poisoned) = match self.cell.state.try_lock() {
            Ok(state) => (state, false),
            Err(TryLockError::Poisoned(error)) => (error.into_inner(), true),
            Err(TryLockError::WouldBlock) => return Observation::Busy,
        };
        match &*state {
            State::Local => Observation::Empty { poisoned },
            State::Offered(value) => Observation::Held { value: Arc::clone(value), claimed: false, poisoned },
            State::Claimed(value) => Observation::Held { value: Arc::clone(value), claimed: true, poisoned },
        }
    }

    /// Host-root-only recovery of a fully represented offered value. Never
    /// clears poison, reopens admission or fabricates a missing payload.
    /// Assumes only this module mutates the cell (no panic-prone callbacks).
    pub fn recover_poisoned(&self) -> Claim<T> {
        match self.cell.state.try_lock() {
            Ok(_) => Claim::NotPoisoned,
            Err(TryLockError::WouldBlock) => Claim::Busy,
            Err(TryLockError::Poisoned(error)) => claim_locked(&mut *error.into_inner()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    fn id(incarnation: u64) -> Identity {
        Identity { path: 17, actor: 42, incarnation }
    }
    fn value(identity: Identity) -> Arc<Frozen<String>> {
        Arc::new(Frozen { identity, sealed: true, reserved: false, payload: "original-secondary".repeat(8) })
    }

    #[test]
    fn endpoint_destruction_preserves_exact_payload() {
        for i in 1..=1000 {
            let (root, mut publisher) = setup(id(i));
            let foreign = value(id(i+1));
            let ptr = Arc::as_ptr(&foreign);
            let rejected = publisher.offer(foreign).unwrap_err();
            assert_eq!(rejected.reason, Refusal::Foreign);
            assert_eq!(Arc::as_ptr(&rejected.value), ptr);
            let unsealed = Arc::new(Frozen { identity: id(i), sealed: false, reserved: false, payload: String::new() });
            assert_eq!(publisher.offer(unsealed).unwrap_err().reason, Refusal::NotSealed);
            let reserved = Arc::new(Frozen { identity: id(i), sealed: true, reserved: true, payload: String::new() });
            assert_eq!(publisher.offer(reserved).unwrap_err().reason, Refusal::NotSealed);
            let input = value(id(i));
            let exact = Arc::as_ptr(&input);
            let payload = input.payload.as_ptr();
            publisher.offer(input).unwrap();
            assert_eq!(publisher.offer(value(id(i))).unwrap_err().reason, Refusal::Occupied);
            drop(publisher);
            let receiver = root.receiver();
            let Claim::Acquired(receipt) = receiver.claim() else { panic!("missing claim"); };
            assert_eq!(Arc::as_ptr(&receipt), exact);
            assert_eq!(receipt.payload.as_ptr(), payload);
            assert!(matches!(receiver.claim(), Claim::AlreadyClaimed));
            drop(receiver);
            drop(receipt);
            let Observation::Held { value: held, claimed: true, poisoned: false } = root.retained()
                else { panic!("host lost responsibility"); };
            assert_eq!(Arc::as_ptr(&held), exact);
            drop(root);
            assert_eq!(held.payload.as_ptr(), payload);
        }
    }

    #[test]
    fn poisoned_offer_recovers_only_through_host_root() {
        let (root, mut publisher) = setup(id(1));
        assert!(matches!(root.recover_poisoned(), Claim::NotPoisoned));
        let input = value(id(1));
        let exact = Arc::as_ptr(&input);
        publisher.offer(input).unwrap();
        let receiver = root.receiver();
        let poison = receiver.clone();
        assert!(thread::spawn(move || {
            let _guard = poison.cell.state.lock().unwrap();
            panic!("intentional post-publication poison control");
        }).join().is_err());
        assert!(matches!(receiver.claim(), Claim::Poisoned));
        let rejected = publisher.offer(value(id(1))).unwrap_err();
        assert_eq!(rejected.reason, Refusal::Poisoned);
        let Claim::Acquired(held) = root.recover_poisoned() else { panic!("host recovery refused"); };
        assert_eq!(Arc::as_ptr(&held), exact);
        assert!(matches!(root.recover_poisoned(), Claim::AlreadyClaimed));
        assert!(matches!(receiver.claim(), Claim::Poisoned));
        drop(held);
        let Observation::Held { value: retained, claimed: true, poisoned: true } = root.retained()
            else { panic!("poisoned value lost"); };
        assert_eq!(Arc::as_ptr(&retained), exact);
    }

    #[test]
    fn poisoned_empty_cell_never_fabricates_value() {
        let (root, mut publisher) = setup::<String>(id(1));
        let poison = root.receiver();
        assert!(thread::spawn(move || {
            let _guard = poison.cell.state.lock().unwrap();
            panic!("intentional pre-publication poison control");
        }).join().is_err());
        assert!(matches!(root.recover_poisoned(), Claim::Empty));
        assert!(matches!(root.retained(), Observation::Empty { poisoned: true }));
        let input = value(id(1));
        let exact = Arc::as_ptr(&input);
        let denied = publisher.offer(input).unwrap_err();
        assert_eq!(denied.reason, Refusal::Poisoned);
        assert_eq!(Arc::as_ptr(&denied.value), exact);
    }
}
