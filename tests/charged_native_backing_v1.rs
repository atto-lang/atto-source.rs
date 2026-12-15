#[path="../src/physical_reservation_ledger_v1.rs"] mod physical_reservation_ledger_v1;
#[path="../src/charged_native_backing_v1.rs"] mod charged_native_backing_v1;

use charged_native_backing_v1::{ChargedBacking,BackingError};
use physical_reservation_ledger_v1::{ReservationLedger,LedgerError};

#[test]
fn bounded_two_owner_peak_refinement() {
    // Independent requested-byte model. Every replacement needs its entire
    // new extent plus both existing owners, and two live receipts need a third slot.
    let mut histories=0usize;
    let mut transitions=0usize;
    let mut denied=0usize;
    for cap in 0u64..=12 {
        for code in 0usize..6usize.pow(5) {
            let ledger=ReservationLedger::<3>::new(cap);
            let mut owners=[ChargedBacking::new(&ledger),ChargedBacking::new(&ledger)];
            let mut expected=[Vec::<u8>::new(),Vec::<u8>::new()];
            let mut x=code;
            for depth in 0..5 {
                let op=x%6;x/=6;
                let who=op/3;
                let size=[0usize,4,8][op%3];
                let before=expected.iter().map(Vec::len).sum::<usize>();
                let accepted=size==expected[who].len()||size==0||(before+size) as u64<=cap;
                let actual=owners[who].resize(size);
                if accepted {
                    assert_eq!(actual,Ok(()));
                    expected[who].resize(size,0);
                } else {
                    assert_eq!(actual,Err(BackingError::Ledger(LedgerError::Exhausted)));
                    denied+=1;
                }
                for i in 0..2 {
                    assert_eq!(owners[i].bytes(),expected[i]);
                    assert_eq!(owners[i].len(),expected[i].len());
                }
                assert_eq!(ledger.used(),Ok(expected.iter().map(Vec::len).sum::<usize>() as u64));
                if accepted && size>0 {
                    let value=(depth+1+who*16) as u8;
                    owners[who].bytes_mut()[size-1]=value;
                    expected[who][size-1]=value;
                }
                transitions+=1;
            }
            drop(owners);
            assert_eq!(ledger.used(),Ok(0));
            histories+=1;
        }
    }
    assert_eq!(histories,101088);
    assert_eq!(transitions,505440);
    assert!(denied>0);
    println!("CHARGED_BACKING_HISTORY_PASS histories={histories} transitions={transitions} denied={denied}");
}

#[test]
fn slot_capacity_and_invalid_layout_leave_original_intact() {
    let ledger=ReservationLedger::<2>::new(64);
    let mut a=ChargedBacking::new(&ledger);
    let mut b=ChargedBacking::new(&ledger);
    a.resize(4).unwrap();b.resize(4).unwrap();
    a.bytes_mut()[0]=7;b.bytes_mut()[0]=9;
    assert_eq!(a.resize(8),Err(BackingError::Ledger(LedgerError::Exhausted)));
    assert_eq!(a.resize(usize::MAX),Err(BackingError::InvalidSize));
    assert_eq!(a.bytes(),&[7,0,0,0]);assert_eq!(b.bytes(),&[9,0,0,0]);
    assert_eq!(ledger.used(),Ok(8));
    b.release();a.resize(8).unwrap();
    assert_eq!(a.bytes(),&[7,0,0,0,0,0,0,0]);drop(a);assert_eq!(ledger.used(),Ok(0));
}
