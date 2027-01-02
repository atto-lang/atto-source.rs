//! Native host-only ownership transfer cell. No compiler/actor-runtime refinement.
//! Allocate the channel before execution; offer and claim move an existing value.
//! A value returned on refusal is still producer-owned. Dropping an endpoint
//! is not a recovery protocol; the supervisor lifecycle must retain the channel.
use std::sync::{Arc, Mutex, TryLockError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Busy,
    Poisoned,
    AlreadyOffered,
    AlreadyClaimed,
    AlreadyReturned,
    WrongOwner,
    NotSealed,
}

#[must_use]
#[derive(Debug)]
pub struct Rejected<T> {
    pub reason: Refusal,
    pub value: T,
}

#[must_use]
#[derive(Debug)]
pub enum Claim<T> {
    Acquired(T),
    Empty,
    Busy,
    Poisoned,
    AlreadyClaimed,
    AlreadyReturned,
}

/// A cancellation is terminal only when it takes an offered value.
#[must_use]
#[derive(Debug)]
pub enum Cancel<T> {
    Returned(T),
    Empty,
    Busy,
    Poisoned,
    AlreadyClaimed,
    AlreadyReturned,
}

enum State<T> {
    Local,
    Offered(T),
    Claimed,
    Returned,
}

/// Unique publisher capability. No Clone implementation.
pub struct Publisher<T> {
    cell: Arc<Mutex<State<T>>>,
}

/// Supervisor capability; cloning during setup creates competing claimants.
pub struct Receiver<T> {
    cell: Arc<Mutex<State<T>>>,
}
impl<T> Clone for Receiver<T> {
    fn clone(&self) -> Self {
        Self { cell: Arc::clone(&self.cell) }
    }
}

pub fn channel<T>() -> (Publisher<T>, Receiver<T>) {
    let cell = Arc::new(Mutex::new(State::Local));
    (Publisher { cell: Arc::clone(&cell) }, Receiver { cell })
}

impl<T> Publisher<T> {
    /// Nonblocking offer; errors return the exact moved value.
    pub fn offer(&mut self, value: T) -> Result<(), Rejected<T>> {
        let mut state = match self.cell.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => return Err(Rejected { reason: Refusal::Busy, value }),
            Err(TryLockError::Poisoned(_)) => return Err(Rejected { reason: Refusal::Poisoned, value }),
        };
        let reason = match &*state {
            State::Local => {
                *state = State::Offered(value);
                return Ok(());
            }
            State::Offered(_) => Refusal::AlreadyOffered,
            State::Claimed => Refusal::AlreadyClaimed,
            State::Returned => Refusal::AlreadyReturned,
        };
        Err(Rejected { reason, value })
    }

    /// Race a receiver under the same lock. Empty cancellation is a no-op;
    /// only taking an offered value consumes this single-use channel.
    /// Poison and contention leave the cell untouched.
    pub fn cancel(&mut self) -> Cancel<T> {
        let mut state = match self.cell.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => return Cancel::Busy,
            Err(TryLockError::Poisoned(_)) => return Cancel::Poisoned,
        };
        match &*state {
            State::Local => return Cancel::Empty,
            State::Claimed => return Cancel::AlreadyClaimed,
            State::Returned => return Cancel::AlreadyReturned,
            State::Offered(_) => {}
        }
        match std::mem::replace(&mut *state, State::Returned) {
            State::Offered(value) => Cancel::Returned(value),
            _ => unreachable!("state guarded by exclusive mutex"),
        }
    }
}
impl<T> Receiver<T> {
    /// The winning receiver takes the stored value, not a borrowed pointer.
    pub fn claim(&self) -> Claim<T> {
        let mut state = match self.cell.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => return Claim::Busy,
            Err(TryLockError::Poisoned(_)) => return Claim::Poisoned,
        };
        match &*state {
            State::Local => return Claim::Empty,
            State::Claimed => return Claim::AlreadyClaimed,
            State::Returned => return Claim::AlreadyReturned,
            State::Offered(_) => {}
        }
        match std::mem::replace(&mut *state, State::Claimed) {
            State::Offered(value) => Claim::Acquired(value),
            _ => unreachable!("state guarded by exclusive mutex"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{atomic::{AtomicUsize, Ordering}, Barrier};
    use std::thread;

    #[test]
    fn refusal_and_owned_payload_survive_endpoint_drop() {
        let (mut publisher, receiver) = channel::<String>();
        assert!(matches!(receiver.claim(), Claim::Empty));
        let value = String::from("primary-and-secondary");
        let ptr = value.as_ptr();
        publisher.offer(value).unwrap();
        let rejected = publisher.offer(String::from("later")).unwrap_err();
        assert_eq!(rejected.reason, Refusal::AlreadyOffered);
        assert_eq!(rejected.value, "later");
        drop(publisher);
        let Claim::Acquired(value) = receiver.claim() else { panic!("missing value") };
        assert_eq!(value.as_ptr(), ptr);
        assert_eq!(value, "primary-and-secondary");
        assert!(matches!(receiver.claim(), Claim::AlreadyClaimed));
    }

    #[test]
    fn busy_and_poisoned_do_not_consume_offers() {
        let (mut p, r) = channel::<String>();
        let guard = r.cell.lock().unwrap();
        let value = String::from("retained");
        let ptr = value.as_ptr();
        let rejected = p.offer(value).unwrap_err();
        assert_eq!(rejected.reason, Refusal::Busy);
        assert_eq!(rejected.value.as_ptr(), ptr);
        assert!(matches!(r.claim(), Claim::Busy));
        drop(guard);
        let poison = r.clone();
        assert!(thread::spawn(move || {
            let _guard = poison.cell.lock().unwrap();
            panic!("deliberate poison control");
        }).join().is_err());
        let rejected = p.offer(rejected.value).unwrap_err();
        assert_eq!(rejected.reason, Refusal::Poisoned);
        assert_eq!(rejected.value.as_ptr(), ptr);
        assert!(matches!(r.claim(), Claim::Poisoned));
    }

    #[test]
    fn poison_after_offer_retains_owned_value_in_cell() {
        let (mut p, r) = channel::<String>();
        let value = String::from("already offered");
        let ptr = value.as_ptr();
        p.offer(value).unwrap();
        let poison = r.clone();
        assert!(thread::spawn(move || {
            let _guard = poison.cell.lock().unwrap();
            panic!("deliberate poison after publication");
        }).join().is_err());
        assert!(matches!(r.claim(), Claim::Poisoned));
        let refused = p.offer(String::from("second")).unwrap_err();
        assert_eq!(refused.reason, Refusal::Poisoned);
        assert_eq!(refused.value, "second");
        // White-box evidence only. Production API does not clear poison or claim.
        let guard = match r.cell.lock() {
            Err(poisoned) => poisoned.into_inner(),
            Ok(_) => panic!("missing poison"),
        };
        let State::Offered(retained) = &*guard else { panic!("offered value lost"); };
        assert_eq!(retained.as_ptr(), ptr);
        assert_eq!(retained, "already offered");
    }

    #[test]
    fn cancellation_and_claim_linearize_once() {
        for round in 0..2000u64 {
            let (mut p, r) = channel::<(u64, String)>();
            assert!(matches!(p.cancel(), Cancel::Empty));
            let value = (round, String::from("error"));
            // Integer address used only for equality, never dereferenced.
            let address = value.1.as_ptr() as usize;
            p.offer(value).unwrap();
            let gate = Barrier::new(2);
            let claimed = thread::scope(|scope| {
                let gate_ref = &gate;
                let receiver = &r;
                let claimant = scope.spawn(move || {
                    gate_ref.wait();
                    loop {
                        match receiver.claim() {
                            Claim::Acquired(v) => break Some(v),
                            Claim::AlreadyReturned => break None,
                            Claim::Busy => thread::yield_now(),
                            _ => panic!("unexpected claim outcome"),
                        }
                    }
                });
                gate.wait();
                let returned = loop {
                    match p.cancel() {
                        Cancel::Returned(v) => break Some(v),
                        Cancel::AlreadyClaimed => break None,
                        Cancel::Busy => thread::yield_now(),
                        _ => panic!("unexpected cancel outcome"),
                    }
                };
                (claimant.join().unwrap(), returned)
            });
            assert_ne!(claimed.0.is_some(), claimed.1.is_some());
            let won_by_claim = claimed.0.is_some();
            let v = claimed.0.or(claimed.1).unwrap();
            assert_eq!(v.0, round);
            assert_eq!(v.1.as_ptr() as usize, address);
            assert_eq!(v.1, "error");
            let refusal = p.offer(v).unwrap_err();
            assert_eq!(refusal.value.1.as_ptr() as usize, address);
            if won_by_claim {
                assert_eq!(refusal.reason, Refusal::AlreadyClaimed);
                assert!(matches!(p.cancel(), Cancel::AlreadyClaimed));
                assert!(matches!(r.claim(), Claim::AlreadyClaimed));
            } else {
                assert_eq!(refusal.reason, Refusal::AlreadyReturned);
                assert!(matches!(p.cancel(), Cancel::AlreadyReturned));
                assert!(matches!(r.claim(), Claim::AlreadyReturned));
            }
        }
    }

    #[test]
    fn cancellation_busy_poison_and_retained_offer() {
        let (mut p, r) = channel::<String>();
        let value = String::from("retained");
        let ptr = value.as_ptr();
        p.offer(value).unwrap();
        let guard = r.cell.lock().unwrap();
        assert!(matches!(p.cancel(), Cancel::Busy));
        drop(guard);
        let poison = r.clone();
        assert!(thread::spawn(move || {
            let _guard = poison.cell.lock().unwrap();
            panic!("deliberate poison control");
        }).join().is_err());
        assert!(matches!(p.cancel(), Cancel::Poisoned));
        assert!(matches!(r.claim(), Claim::Poisoned));
        let guard = match r.cell.lock() {
            Err(poisoned) => poisoned.into_inner(),
            Ok(_) => panic!("missing poison"),
        };
        let State::Offered(retained) = &*guard else { panic!("offer lost"); };
        assert_eq!(retained.as_ptr(), ptr);
    }

    #[test]
    fn exactly_one_winner_four_contenders() {
        for round in 0..2000u64 {
            let (mut p, r) = channel::<(u64, String)>();
            let gate = Barrier::new(5);
            let winners = AtomicUsize::new(0);
            thread::scope(|scope| {
                for _ in 0..4 {
                    let r = r.clone();
                    let gate = &gate;
                    let winners = &winners;
                    scope.spawn(move || {
                        gate.wait();
                        loop {
                            match r.claim() {
                                Claim::Acquired((id, payload)) => {
                                    assert_eq!(id, round);
                                    assert_eq!(payload, "error");
                                    winners.fetch_add(1, Ordering::Relaxed);
                                    break;
                                }
                                Claim::AlreadyClaimed => break,
                                Claim::Empty | Claim::Busy => thread::yield_now(),
                                Claim::Poisoned | Claim::AlreadyReturned => panic!("unexpected terminal state"),
                            }
                        }
                    });
                }
                gate.wait();
                let mut value = (round, String::from("error"));
                loop {
                    match p.offer(value) {
                        Ok(()) => break,
                        Err(rejected) if rejected.reason == Refusal::Busy => {
                            value = rejected.value;
                            thread::yield_now();
                        }
                        Err(_) => panic!("unexpected refusal"),
                    }
                }
            });
            assert_eq!(winners.load(Ordering::Relaxed), 1);
            assert!(matches!(r.claim(), Claim::AlreadyClaimed));
        }
    }
}
