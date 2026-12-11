#[path = "../src/multi_pool_reservation_ledger_v1.rs"]
mod production;
use production::{Ledger, LedgerError};
use std::sync::Barrier;

fn main() {
    let (mut cases, mut attempts, mut grants, mut denials) = (0, 0, 0, 0);
    for workers in [4usize, 8, 16, 32] {
        for a in [0usize, 1, 8, 32] {
            for b in [0usize, 1, 8, 32] {
                let l = Ledger::<2, 16>::new([8*a as u64, 16*b as u64]);
                let foreign = Ledger::<2, 16>::new([128, 256]);
                let foreign_receipts: Vec<_> = (0..16).map(|_| foreign.reserve([Some(8), Some(16)]).unwrap()).collect();
                let phase = Barrier::new(workers + 1);
                let expected = workers.min(a).min(b).min(16);
                let (held, empty, successor, results) = std::thread::scope(|s| {
                    let threads: Vec<_> = (0..workers).map(|_| s.spawn(|| {
                        phase.wait();
                        let result = l.reserve([Some(8), Some(16)]);
                        phase.wait();
                        phase.wait();
                        let initial = match result.as_ref() {
                            Ok(r) => (true, foreign.acknowledge_reclaim(r) == Err(LedgerError::InvalidReceipt), l.acknowledge_reclaim(r).is_ok()),
                            Err(e) => (false, *e == LedgerError::Exhausted, true),
                        };
                        phase.wait();
                        phase.wait();
                        let stale = result.as_ref().map_or(true, |r| l.acknowledge_reclaim(r) == Err(LedgerError::InvalidReceipt));
                        phase.wait();
                        (initial, stale)
                    })).collect();
                    phase.wait();
                    phase.wait();
                    let held = l.used();
                    phase.wait();
                    phase.wait();
                    let empty = l.used();
                    let next = l.reserve([Some(8), Some(16)]);
                    phase.wait();
                    phase.wait();
                    let successor = (next.is_ok(), l.used());
                    if let Ok(r) = next { l.acknowledge_reclaim(&r).unwrap(); }
                    let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
                    (held, empty, successor, results)
                });
                let count = results.iter().filter(|((granted, _, _), _)| *granted).count();
                assert_eq!(count, expected);
                assert!(results.iter().all(|((_, authorized, refund), stale)| *authorized && *refund && *stale));
                assert_eq!(held, Ok([8*count as u64,16*count as u64]));
                assert_eq!(empty, Ok([0,0]));
                assert_eq!(successor, (count > 0, Ok(if count > 0 {[8,16]} else {[0,0]})));
                assert_eq!(l.used(), Ok([0,0]));
                assert_eq!(foreign.used(), Ok([128,256]));
                for r in foreign_receipts { foreign.acknowledge_reclaim(&r).unwrap(); }
                assert_eq!(foreign.used(), Ok([0,0]));
                cases += 1;
                attempts += workers;
                grants += count;
                denials += workers-count;
            }
        }
    }
    let full = Ledger::<2, 2>::new([u64::MAX,u64::MAX]);
    let r = full.reserve([Some(u64::MAX),Some(u64::MAX)]).unwrap();
    assert_eq!(full.reserve([Some(1),None]).unwrap_err(), LedgerError::Exhausted);
    assert_eq!(full.reserve([None,Some(1)]).unwrap_err(), LedgerError::Exhausted);
    full.acknowledge_reclaim(&r).unwrap();
    assert_eq!(full.used(), Ok([0,0]));
    assert_eq!((cases,attempts,grants,denials),(64,960,148,812));
    println!("RUST_MANY_OWNER_PASS cases={cases} attempts={attempts} grants={grants} denials={denials} stale={grants} foreign={grants} max=1");
}
