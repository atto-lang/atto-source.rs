#[path = "../../../src/physical_reservation_ledger_v1.rs"]
mod physical_reservation_ledger_v1;

#[cfg(test)]
mod tests {
    use super::physical_reservation_ledger_v1::{ReservationLedger,LedgerError};
    use loom::sync::{Arc,atomic::{AtomicUsize,Ordering}};
    use loom::thread;

    #[test]
    fn competing_reserve_and_refund() {
        loom::model(||{
            let ledger=Arc::new(ReservationLedger::<2>::new(7));
            let live=Arc::new(AtomicUsize::new(0));
            let mut workers=Vec::new();
            for _ in 0..2{
                let ledger=ledger.clone();
                let live=live.clone();
                workers.push(thread::spawn(move ||{
                    match ledger.reserve(4){
                        Ok(receipt)=>{
                            assert_eq!(live.fetch_add(1,Ordering::SeqCst),0);
                            assert_eq!(ledger.used(),Ok(4));
                            thread::yield_now();
                            assert_eq!(live.fetch_sub(1,Ordering::SeqCst),1);
                            ledger.acknowledge_reclaim(receipt).unwrap();
                        },
                        Err(e)=>assert_eq!(e,LedgerError::Exhausted)
                    }
                }));
            }
            for w in workers{w.join().unwrap();}
            assert_eq!(ledger.used(),Ok(0));
            assert_eq!(live.load(Ordering::SeqCst),0);
            let again=ledger.reserve(7).unwrap();
            ledger.acknowledge_reclaim(again).unwrap();
        });
    }

    #[test]
    fn disjoint_receipts_concurrent_reclaim() {
        loom::model(||{
            let ledger=Arc::new(ReservationLedger::<2>::new(8));
            let a=ledger.clone();
            let b=ledger.clone();
            let x=thread::spawn(move||{
                let r=a.reserve(4).unwrap();
                assert!(a.used().unwrap()>=4);
                thread::yield_now();
                a.acknowledge_reclaim(r).unwrap();
            });
            let y=thread::spawn(move||{
                let r=b.reserve(4).unwrap();
                assert!(b.used().unwrap()>=4);
                thread::yield_now();
                b.acknowledge_reclaim(r).unwrap();
            });
            x.join().unwrap();y.join().unwrap();
            assert_eq!(ledger.used(),Ok(0));
        });
    }
}
