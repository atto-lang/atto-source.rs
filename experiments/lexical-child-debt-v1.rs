//! Host-only structured cancellation reference. No arena allocation or carrier binding.
use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};

const MAX_DEPTH: usize = 64;
const MAX_DEBT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denial { Sealed, Depth, Capacity }

struct Local { active: bool, retired: bool, debt: usize, pins: usize }

pub struct Turn<'a> {
    parent: Option<&'a Turn<'a>>,
    depth: usize,
    sealed: AtomicBool,
    local: Mutex<Local>,
}
pub struct ChildReservation<'a> { parent: &'a Turn<'a>, armed: bool }
pub struct Pin<'a> { turn: &'a Turn<'a> }

impl Turn<'static> {
    pub fn root() -> Self { Self::new(None, 1) }
}
impl<'a> Turn<'a> {
    fn new(parent: Option<&'a Turn<'a>>, depth: usize) -> Self {
        Self { parent, depth, sealed: AtomicBool::new(false),
            local: Mutex::new(Local { active: true, retired: false, debt: 0, pins: 0 }) }
    }
    pub fn is_sealed(&self) -> bool {
        let mut cursor = Some(self);
        while let Some(turn) = cursor {
            if turn.sealed.load(Ordering::SeqCst) { return true; }
            cursor = turn.parent;
        }
        false
    }
    pub fn cancel(&self) -> bool {
        let s = self.local.lock().unwrap();
        s.active && !self.sealed.swap(true, Ordering::SeqCst)
    }
    pub fn reserve_child(&self) -> Result<ChildReservation<'_>, Denial> {
        let mut s = self.local.lock().unwrap();
        if !s.active || s.retired || self.is_sealed() { return Err(Denial::Sealed); }
        if self.depth == MAX_DEPTH { return Err(Denial::Depth); }
        if s.debt == MAX_DEBT { return Err(Denial::Capacity); }
        s.debt += 1;
        Ok(ChildReservation { parent: self, armed: true })
    }
    fn return_child(&self) {
        let mut s = self.local.lock().unwrap();
        assert!(s.active && s.debt > 0);
        s.debt -= 1;
    }
    pub fn pin(&self) -> Result<Pin<'_>, Denial> {
        let mut s = self.local.lock().unwrap();
        if !s.active || s.retired || self.is_sealed() { return Err(Denial::Sealed); }
        if s.pins == MAX_DEBT { return Err(Denial::Capacity); }
        s.pins += 1;
        Ok(Pin { turn: self })
    }
    pub fn retire(&self) { self.local.lock().unwrap().retired = true; }
    pub fn reclaimable(&self) -> bool {
        let s = self.local.lock().unwrap();
        s.retired && !s.active && s.debt == 0 && s.pins == 0
    }
    pub fn debt(&self) -> usize { self.local.lock().unwrap().debt }
    pub fn try_exit(&self) -> bool {
        let mut s = self.local.lock().unwrap();
        if !s.active { return true; }
        if s.debt != 0 { return false; }
        // Nested gate acquisition is strictly child-to-parent. Parent-side
        // admission/cancellation never acquires a descendant gate.
        // Keep the child gate through the parent refund: a duplicate exit
        // or reclamation query cannot observe a completed exit prematurely.
        self.sealed.store(true, Ordering::SeqCst);
        if let Some(parent) = self.parent { parent.return_child(); }
        s.active = false;
        true
    }
}
impl Drop for Turn<'_> {
    fn drop(&mut self) {
        // A deliberately forgotten child guard may leave permanent debt.
        // Fail closed; this reference does not own physical arena storage.
        let _ = self.try_exit();
    }
}
impl<'a> ChildReservation<'a> {
    pub fn commit(mut self) -> Turn<'a> {
        // Cancellation after reservation does not erase the cleanup obligation.
        let child = Turn::new(Some(self.parent), self.parent.depth + 1);
        self.armed = false;
        child
    }
}
impl Drop for ChildReservation<'_> {
    fn drop(&mut self) { if self.armed { self.parent.return_child(); } }
}
impl Drop for Pin<'_> {
    fn drop(&mut self) {
        let mut s = self.turn.local.lock().unwrap();
        assert!(s.pins > 0);
        s.pins -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_cancel_commit_and_pin() {
        let root = Turn::root();
        drop(root.reserve_child().unwrap());
        assert_eq!(root.debt(), 0);
        let reservation = root.reserve_child().unwrap();
        assert!(root.cancel());
        assert!(matches!(root.reserve_child(), Err(Denial::Sealed)));
        let child = reservation.commit();
        assert!(child.is_sealed());
        assert!(!root.try_exit());
        assert!(matches!(child.pin(), Err(Denial::Sealed)));
        assert!(child.try_exit());
        assert!(child.try_exit());
        assert_eq!(root.debt(), 0);
        root.retire();
        assert!(root.try_exit() && root.reclaimable());
    }
    #[test]
    fn pins_outlive_exit() {
        let root = Turn::root();
        let child = root.reserve_child().unwrap().commit();
        let pin = child.pin().unwrap();
        child.retire();
        assert!(child.try_exit());
        assert_eq!(root.debt(), 0);
        assert!(!child.reclaimable());
        drop(pin);
        assert!(child.reclaimable());
    }
    #[test]
    fn depth_limit() {
        fn descend(turn: &Turn<'_>, depth: usize) {
            if depth == MAX_DEPTH {
                assert!(matches!(turn.reserve_child(), Err(Denial::Depth)));
                return;
            }
            let child = turn.reserve_child().unwrap().commit();
            descend(&child, depth + 1);
            assert!(child.try_exit());
            assert_eq!(turn.debt(), 0);
        }
        let root = Turn::root();
        descend(&root, 1);
    }
    #[test]
    fn exit_receipt_waits_for_parent_refund() {
        use std::sync::TryLockError;
        use std::time::{Duration, Instant};
        for _ in 0..64 {
            let root = Turn::root();
            let child = root.reserve_child().unwrap().commit();
            child.retire();
            std::thread::scope(|scope| {
                let parent_gate = root.local.lock().unwrap();
                let first = scope.spawn(|| child.try_exit());
                let deadline = Instant::now() + Duration::from_secs(5);
                while !child.sealed.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::yield_now();
                }
                let reached = child.sealed.load(Ordering::SeqCst);
                let blocked = matches!(child.local.try_lock(), Err(TryLockError::WouldBlock));
                let second = scope.spawn(|| {
                    assert!(child.try_exit());
                    assert_eq!(root.debt(), 0);
                });
                // Release the parent gate before any assertion or join.
                drop(parent_gate);
                assert!(reached && blocked, "exit must hold child gate through refund");
                assert!(first.join().unwrap());
                second.join().unwrap();
            });
            assert_eq!(root.debt(), 0);
            assert!(child.reclaimable());
            assert!(root.try_exit());
        }
    }
    #[test]
    fn concurrent_cancel_admission() {
        for _ in 0..128 {
            let root = Turn::root();
            let child = root.reserve_child().unwrap().commit();
            let gate = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let result = scope.spawn(|| { gate.wait(); root.cancel() });
                gate.wait();
                let admission = child.reserve_child();
                assert!(result.join().unwrap());
                if let Ok(r) = admission {
                    let leaf = r.commit();
                    assert!(leaf.is_sealed());
                    assert!(!child.try_exit());
                    assert!(leaf.try_exit());
                }
                assert_eq!(child.debt(), 0);
                assert!(matches!(child.reserve_child(), Err(Denial::Sealed)));
            });
            assert!(child.try_exit());
            assert_eq!(root.debt(), 0);
        }
    }
}
