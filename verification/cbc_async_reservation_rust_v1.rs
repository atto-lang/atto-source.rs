// HOST_REFERENCE_ONLY: logical shared-ledger adapter, no actual I/O or actor integration.
// One mutex serializes both registries and the heterogeneous capacity vector.
use std::sync::{atomic::{AtomicU64, Ordering}, Condvar, Mutex};
use std::time::{Duration, Instant};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
#[derive(Clone, Copy)]
struct Handle { world: u64, registry: usize, slot: usize, generation: u64 }
#[derive(Clone, Copy)]
struct Slot { generation: u64, pending: u64, charge: [u64; 2], cancelled: bool }
const EMPTY: Slot = Slot { generation: 1, pending: 0, charge: [0; 2], cancelled: false };
struct State { closed: [bool; 2], used: [u64; 2], slots: [[Slot; 2]; 2] }
struct World { id: u64, cap: [u64; 2], state: Mutex<State>, changed: Condvar }
#[derive(Debug, PartialEq, Eq)]
enum Completion { Rejected, Pending, Retired }
#[derive(Debug, PartialEq, Eq)]
enum Drain { Open, Pending, Drained }

impl World {
    fn new(cap: [u64; 2]) -> Self {
        let id = NEXT_ID.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
            |n| n.checked_add(1)).expect("identity exhausted");
        Self { id, cap, state: Mutex::new(State { closed: [false; 2],
            used: [0; 2], slots: [[EMPTY; 2]; 2] }), changed: Condvar::new() }
    }
    fn admit(&self, r: usize, charge: [u64; 2], pending: u64) -> Option<Handle> {
        let mut s = self.state.lock().unwrap();
        if r >= 2 || s.closed[r] || pending == 0 ||
            (0..2).any(|p| charge[p] > self.cap[p] - s.used[p]) { return None; }
        let i = s.slots[r].iter().position(|v| v.pending == 0 && v.generation < u64::MAX)?;
        let generation = s.slots[r][i].generation;
        s.slots[r][i] = Slot { generation, pending, charge, cancelled: false };
        for (p, c) in charge.into_iter().enumerate() { s.used[p] += c; }
        Some(Handle { world: self.id, registry: r, slot: i, generation })
    }
    fn lookup<'a>(&self, s: &'a mut State, r: usize, h: Handle) -> Option<&'a mut Slot> {
        if h.world != self.id || h.registry != r { return None; }
        let v = s.slots.get_mut(r)?.get_mut(h.slot)?;
        (v.pending != 0 && v.generation == h.generation).then_some(v)
    }
    fn cancel(&self, r: usize, h: Handle) -> bool {
        let mut s = self.state.lock().unwrap();
        let Some(v) = self.lookup(&mut s, r, h) else { return false; };
        if v.cancelled { return false; }
        v.cancelled = true; true
    }
    fn close(&self, r: usize) {
        self.state.lock().unwrap().closed[r] = true;
    }
    fn used(&self) -> [u64; 2] { self.state.lock().unwrap().used }
    fn complete(&self, r: usize, h: Handle, bit: u64) -> Completion {
        let mut s = self.state.lock().unwrap();
        let Some(v) = self.lookup(&mut s, r, h) else { return Completion::Rejected; };
        if bit.count_ones() != 1 || v.pending & bit == 0 { return Completion::Rejected; }
        v.pending &= !bit;
        if v.pending != 0 { return Completion::Pending; }
        let charge = v.charge;
        v.charge = [0; 2]; v.cancelled = false;
        v.generation = v.generation.checked_add(1).expect("generation invariant");
        for (p, c) in charge.into_iter().enumerate() { s.used[p] -= c; }
        self.changed.notify_all();
        Completion::Retired
    }
    fn wait(&self, r: usize, deadline: Instant) -> Drain {
        let mut s = self.state.lock().unwrap();
        if !s.closed[r] { return Drain::Open; }
        loop {
            if s.slots[r].iter().all(|v| v.pending == 0) { return Drain::Drained; }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Drain::Pending;
            };
            if left.is_zero() { return Drain::Pending; }
            s = self.changed.wait_timeout(s, left).unwrap().0;
        }
    }
}
fn main() {
    for _ in 0..32 {
        let w = World::new([64, 2]);
        let other = World::new([64, 2]);
        let old = w.admit(0, [64, 2], 3).unwrap();
        let foreign = other.admit(0, [64, 2], 3).unwrap();
        assert_eq!(other.complete(0, old, 1), Completion::Rejected);
        assert_eq!(other.complete(0, foreign, 1), Completion::Pending);
        assert_eq!(other.complete(0, foreign, 2), Completion::Retired);
        assert_eq!(w.wait(0, Instant::now()), Drain::Open);
        w.close(0);
        assert!(w.cancel(0, old)); assert!(!w.cancel(0, old));
        assert_eq!(w.wait(0, Instant::now()), Drain::Pending);
        assert!(w.admit(1, [1, 0], 1).is_none());
        assert!(w.admit(1, [0, 1], 1).is_none());
        assert_eq!(w.complete(0, old, 3), Completion::Rejected);
        assert_eq!(w.complete(0, old, 1), Completion::Pending);
        assert_eq!(w.complete(0, old, 1), Completion::Rejected);
        assert_eq!(w.used(), [64, 2]);
        std::thread::scope(|scope| {
            let waiter = scope.spawn(|| w.wait(0, Instant::now() + Duration::from_secs(5)));
            let a = scope.spawn(|| w.complete(0, old, 2));
            let b = scope.spawn(|| w.complete(0, old, 2));
            let a = a.join().unwrap(); let b = b.join().unwrap();
            assert!((a == Completion::Retired && b == Completion::Rejected) ||
                    (b == Completion::Retired && a == Completion::Rejected));
            assert_eq!(waiter.join().unwrap(), Drain::Drained);
        });
        let next = w.admit(1, [64, 2], 1).unwrap();
        assert_eq!(w.complete(1, old, 1), Completion::Rejected);
        assert_eq!(w.complete(1, next, 1), Completion::Retired);
        let newer = w.admit(1, [64, 2], 1).unwrap();
        assert_eq!(w.complete(1, next, 1), Completion::Rejected);
        assert_eq!(w.used(), [64, 2]);
        assert_eq!(w.complete(1, newer, 1), Completion::Retired);
        assert_eq!(w.used(), [0, 0]);
    }
    println!("CBC_RUST_ASYNC_REFERENCE_PASS cases=32 duplicate_races=32");
}
