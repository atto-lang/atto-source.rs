//! Candidate single-episode host ledger; not a production actor registry.
//! Matches Java ActorRestartActivation's signed-positive generation profile.
//! Caller authenticates receipts, reserves capacity and proves old quiescence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase { Staging, Active, RollingBack, Escalated }

struct Activation {
    episode: i64,
    old: Box<[i64]>,
    staged: Box<[i64]>,
    size: usize,
    phase: Phase,
}
impl Activation {
    fn new(episode: i64, old: &[i64]) -> Option<Self> {
        if episode <= 0 || old.is_empty() || old.len() > 4096
            || old.iter().any(|&g| g <= 0 || g == i64::MAX) { return None; }
        Some(Self { episode, old: old.into(), staged: vec![0; old.len()].into_boxed_slice(),
            size: 0, phase: Phase::Staging })
    }
    fn stage(&mut self, e: i64, child: usize, generation: i64) -> bool {
        if self.phase != Phase::Staging || e != self.episode || child != self.size
            || child >= self.old.len() || generation <= self.old[child] { return false; }
        self.staged[child] = generation;
        self.size += 1;
        true
    }
    fn commit(&mut self, e: i64) -> bool {
        if self.phase != Phase::Staging || e != self.episode || self.size != self.old.len() { return false; }
        self.phase = Phase::Active;
        true
    }
    fn abort(&mut self, e: i64) -> bool {
        if self.phase != Phase::Staging || e != self.episode { return false; }
        self.phase = if self.size == 0 { Phase::Escalated } else { Phase::RollingBack };
        true
    }
    fn retired(&mut self, e: i64, child: usize, generation: i64) -> bool {
        if self.phase != Phase::RollingBack || e != self.episode || self.size == 0
            || child != self.size - 1 || generation != self.staged[child] { return false; }
        self.size -= 1;
        self.staged[self.size] = 0;
        if self.size == 0 { self.phase = Phase::Escalated; }
        true
    }
    fn visible(&self, child: usize, generation: i64) -> bool {
        self.phase == Phase::Active && self.staged.get(child).is_some_and(|&g| g == generation)
    }
}

#[test]
fn shared_java_profile() {
    let mut traces = 0;
    for n in 1..=8 {
        for cut in 0..=n {
            let mut old = vec![1; n];
            let mut a = Activation::new(7, &old).unwrap();
            old[0] = i64::MAX;
            for i in 0..cut {
                assert!(!a.stage(6, i, 2));
                assert!(!a.stage(7, i, 1));
                assert!(!a.stage(7, i + 1, 2));
                assert!(a.stage(7, i, 2));
                for j in 0..n { assert!(!a.visible(j, 2)); }
            }
            assert!(!a.commit(6));
            if cut < n { assert!(!a.commit(7)); }
            assert!(a.abort(7));
            assert!(!a.commit(7));
            for i in (0..cut).rev() {
                assert!(!a.retired(6, i, 2));
                assert!(!a.retired(7, i, 1));
                assert!(!a.retired(7, i.wrapping_sub(1), 2));
                assert!(a.retired(7, i, 2));
                for j in 0..n { assert!(!a.visible(j, 2)); }
            }
            assert_eq!(a.phase, Phase::Escalated);
            assert_eq!(a.size, 0);
            assert!(!a.stage(7, 0, 3));
            traces += 1;
        }
        let mut a = Activation::new(7, &vec![1; n]).unwrap();
        for i in 0..n { assert!(a.stage(7, i, 2)); }
        assert!(a.commit(7));
        assert!(!a.abort(7));
        for i in 0..n { assert!(a.visible(i, 2)); assert!(!a.visible(i, 1)); }
        traces += 1;
    }
    assert_eq!(traces, 52);
    println!("HOST_ONLY shared_java_profile traces={traces}");
}

#[test]
fn concurrent_commit_abort() {
    use std::sync::{Arc, Barrier, Mutex};
    for _ in 0..256 {
        let mut a = Activation::new(9, &[1, 1]).unwrap();
        assert!(a.stage(9, 0, 2)); assert!(a.stage(9, 1, 2));
        let a = Arc::new(Mutex::new(a));
        let gate = Arc::new(Barrier::new(2));
        let mut jobs = Vec::new();
        for commit in [true, false] {
            let a = Arc::clone(&a); let gate = Arc::clone(&gate);
            jobs.push(std::thread::spawn(move || {
                gate.wait();
                let mut a = a.lock().unwrap();
                if commit { a.commit(9) } else { a.abort(9) }
            }));
        }
        let wins = jobs.into_iter().map(|j| usize::from(j.join().unwrap())).sum::<usize>();
        assert_eq!(wins, 1);
        let a = a.lock().unwrap();
        assert_eq!(a.visible(0, 2), a.visible(1, 2));
    }
    println!("HOST_ONLY commit_abort_races=256");
}

#[test]
fn limits_and_generation_identity() {
    for old in [0, -1, i64::MAX] { assert!(Activation::new(1, &[old]).is_none()); }
    assert!(Activation::new(0, &[1]).is_none());
    assert!(Activation::new(1, &[]).is_none());
    assert!(Activation::new(1, &vec![1; 4097]).is_none());
    let mut a = Activation::new(i64::MAX, &[i64::MAX - 1]).unwrap();
    assert!(a.stage(i64::MAX, 0, i64::MAX));
    assert!(a.commit(i64::MAX));
    assert!(a.visible(0, i64::MAX));
    assert!(!a.visible(1, i64::MAX));
    assert!(!a.visible(0, i64::MAX - 1));
}
