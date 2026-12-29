//! Bounded actual host ledger history witness, not guest runtime qualification.
#[path = "../src/multi_pool_reservation_ledger_v1.rs"]
mod production;
use production::{Ledger, LedgerError};
use std::sync::{Barrier, atomic::{AtomicUsize, Ordering::SeqCst}};
type Counts = [u64; 2];
const ORDERS: [[usize; 3]; 6] = [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]];
fn request(c: Counts) -> [Option<u64>;2] { c.map(Some) }
fn matches(cap: Counts, peer: Counts, req: [Counts;2], granted: [bool;2],
           observed: Counts, bounds: [(usize,usize);3]) -> bool {
    ORDERS.iter().any(|order| {
        for i in 0..3 { for j in i+1..3 {
            if bounds[order[j]].1 < bounds[order[i]].0 { return false; }
        }}
        let mut used=peer;
        let mut accepted=[false;2];
        for &k in order {
            if k==2 { for p in 0..2 { used[p]-=peer[p]; } }
            else {
                accepted[k]=(0..2).all(|p| req[k][p]<=cap[p]-used[p]);
                if accepted[k] { for p in 0..2 { used[p]+=req[k][p]; } }
            }
        }
        accepted==granted && used==observed
    })
}
fn main() {
    assert!(!matches([1,1],[1,1],[[1,1];2],[true,false],[1,1],[(1,2),(3,4),(5,6)]));
    assert!(matches([1,1],[1,1],[[1,1];2],[true,false],[1,1],[(3,4),(5,6),(1,2)]));
    let (mut histories,mut stale,mut duplicate)=(0,0,0);
    for ca in 1..=3 { for cb in 1..=3 { for pa in 0..=ca { for pb in 0..=cb {
    for a in 1..=2 { for b in 1..=2 { for x in 1..=2 { for y in 1..=2 {
        let cap=[ca,cb]; let peer=[pa,pb]; let req=[[a,b],[x,y]];
        let l=Ledger::<2,3>::new(cap);
        let old=l.reserve(request(peer)).unwrap();
        let start=Barrier::new(3);
        let clock=AtomicUsize::new(0);
        let stamp=|| clock.fetch_add(1,SeqCst)+1;
        let reserve=|k:usize| {
            start.wait(); let begin=stamp();
            let result=l.reserve(request(req[k])); let end=stamp();
            (result,(begin,end))
        };
        let (ra,rb,released,bounds)=std::thread::scope(|s| {
            let ta=s.spawn(|| reserve(0));
            let tb=s.spawn(|| reserve(1));
            let tr=s.spawn(|| {
                start.wait(); let begin=stamp();
                let result=l.acknowledge_reclaim(&old); let end=stamp();
                (result,(begin,end))
            });
            let (ra,ba)=ta.join().unwrap();
            let (rb,bb)=tb.join().unwrap();
            let (rr,br)=tr.join().unwrap();
            (ra,rb,rr,[ba,bb,br])
        });
        assert_eq!(released,Ok(()));
        for result in [&ra,&rb] { if let Err(e)=result { assert_eq!(*e,LedgerError::Exhausted); } }
        let observed=l.used().unwrap();
        assert!(matches(cap,peer,req,[ra.is_ok(),rb.is_ok()],observed,bounds));
        assert_eq!(l.acknowledge_reclaim(&old),Err(LedgerError::InvalidReceipt));
        assert_eq!(l.used(),Ok(observed)); stale+=1;
        if let Ok(r)=ra { l.acknowledge_reclaim(&r).unwrap(); }
        if let Ok(r)=rb { l.acknowledge_reclaim(&r).unwrap(); }
        assert_eq!(l.used(),Ok([0,0]));
        let next=l.reserve(request(cap)).unwrap();
        assert_eq!(l.acknowledge_reclaim(&old),Err(LedgerError::InvalidReceipt));
        assert_eq!(l.used(),Ok(cap)); stale+=1;
        let race=Barrier::new(2);
        let outcomes=std::thread::scope(|s| {
            let a=s.spawn(|| { race.wait(); l.acknowledge_reclaim(&next) });
            let b=s.spawn(|| { race.wait(); l.acknowledge_reclaim(&next) });
            [a.join().unwrap(),b.join().unwrap()]
        });
        assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(),1);
        assert_eq!(outcomes.iter().filter(|r| **r==Err(LedgerError::InvalidReceipt)).count(),1);
        assert_eq!(l.used(),Ok([0,0])); duplicate+=1; histories+=1;
    }}}}}}}}
    assert_eq!((histories,stale,duplicate),(1296,2592,1296));
    println!("RUST_LEDGER_HISTORY_PASS histories={histories} stale={stale} duplicate_races={duplicate} ordering_controls=2");
}
