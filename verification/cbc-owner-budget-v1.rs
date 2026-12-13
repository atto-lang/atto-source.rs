//! Bounded host reference, not a production capability API.
use std::sync::{Arc, Barrier, Mutex};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State { version: u64, stamps: [u64; 2] }
impl State { fn active(self) -> u64 { self.stamps.iter().filter(|&&s| s != 0).count() as u64 } }
#[derive(Clone)]
struct Receipt { realm: Arc<()>, owner: usize, stamp: u64 }
struct Ledger { realm: Arc<()>, limit: u64, state: Mutex<State> }
impl Ledger {
    fn new(limit: u64, s: State) -> Self {
        assert!(limit > 0 && s.version <= limit && s.stamps.iter().all(|&x| x <= s.version)
            && (s.stamps[0] == 0 || s.stamps[1] == 0 || s.stamps[0] != s.stamps[1])
            && s.active() <= limit - s.version);
        Self { realm: Arc::new(()), limit, state: Mutex::new(s) }
    }
    fn read(&self) -> State { *self.state.lock().unwrap() }
    fn receipt(&self, owner: usize, stamp: u64) -> Receipt { Receipt { realm: self.realm.clone(), owner, stamp } }
    fn apply(&self, op: usize, o: usize, h: Option<&Receipt>, fits: bool) -> Option<Receipt> {
        if o >= 2 { return None; }
        let mut s = self.state.lock().unwrap();
        let auth = h.is_some_and(|r| Arc::ptr_eq(&r.realm, &self.realm) && r.owner == o && r.stamp != 0 && r.stamp == s.stamps[o]);
        let slack = self.limit - s.version - s.active();
        let ok = match op { 0 => s.stamps[o] == 0 && fits && slack >= 2, 1 => auth && fits && slack >= 1, 2 => auth, _ => false };
        if !ok { return None; }
        let v = s.version.checked_add(1).unwrap();
        s.version = v; s.stamps[o] = if op == 2 { 0 } else { v };
        Some(self.receipt(o, v))
    }
}
fn main() {
    let (mut cases, mut accepted, mut denied) = (0u64, 0u64, 0u64);
    for l in 1..=16 { for v in 0..=l { for a in 0..=v { for b in 0..=v {
        let init = State { version: v, stamps: [a,b] }; let n = init.active();
        if (a > 0 && a == b) || n > l-v { continue; }
        for op in 0..3 { for o in 0..2 { for owner in 0..2 { for h in 0..=v+1 { for realm in [false,true] { for fits in [false,true] {
            let x = Ledger::new(l,init);
            let r = if realm { x.receipt(owner,h) } else { Receipt { realm: Arc::new(()), owner, stamp:h } };
            let auth = realm && owner==o && h>0 && h==init.stamps[o];
            let expected = match op { 0 => init.stamps[o]==0 && fits && v+n+2<=l, 1 => auth && fits && v+n+1<=l, _ => auth };
            let result = x.apply(op,o,Some(&r),fits); cases+=1;
            assert_eq!(result.is_some(),expected);
            let after=x.read();
            if expected { accepted+=1; let mut next=init;next.version+=1;next.stamps[o]=if op==2 {0} else {v+1};assert_eq!(after,next);
                if op!=0 { assert!(x.apply(2,o,Some(&r),false).is_none());assert_eq!(x.read(),after); }
            } else { denied+=1;assert_eq!(after,init); }
            assert!(after.active()<=l-after.version);
        }}}}}}
    }}}}
    let m=u64::MAX;
    let x=Ledger::new(m,State{version:m-2,stamps:[m-3,m-2]}); let a=x.receipt(0,m-3);let b=x.receipt(1,m-2);
    assert!(x.apply(1,0,Some(&a),true).is_none());assert!(x.apply(2,0,Some(&a),false).is_some());
    assert!(x.apply(2,0,Some(&a),false).is_none());assert!(x.apply(2,1,Some(&b),false).is_some());
    assert_eq!(x.read(),State{version:m,stamps:[0,0]});
    for _ in 0..128 {
        let x=Ledger::new(4,State{version:0,stamps:[0,0]});
        let h=x.apply(0,0,None,true).unwrap();let barrier=Barrier::new(2);
        std::thread::scope(|scope| {
            let a=scope.spawn(|| {barrier.wait();x.apply(2,0,Some(&h),false).is_some()});
            let b=scope.spawn(|| {barrier.wait();x.apply(2,0,Some(&h),false).is_some()});
            assert_ne!(a.join().unwrap(),b.join().unwrap());
        });
        assert_eq!(x.read(),State{version:2,stamps:[0,0]});
    }
    assert_eq!((cases,accepted,denied),(2663424,63020,2600404));
    println!("CBC_OWNER_BUDGET_PASS cases={cases} accepted={accepted} denied={denied} races=128");
}
