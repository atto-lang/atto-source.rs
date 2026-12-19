// Actual trusted-host ledger differential, not scheduler authentication or guest ABI.
// Shared production source; this test exercises only part of its API.
#[allow(dead_code)]
#[path = "../src/actor_task_lifecycle.rs"]
mod actor_task_lifecycle;
use actor_task_lifecycle::{ActorIncarnation, ActorTaskLedger, TaskError as E, TaskStage as S, TaskWakeTicket};

#[derive(Clone, Copy)]
struct Slot { stage: Option<S>, cancelled: bool }
const OWNER: ActorIncarnation = ActorIncarnation { id: 7, generation: 11 };
#[test]
fn bounded_two_task_lifecycle_product() {
    const ALPHABET: u32 = 17;
    const DEPTH: u32 = 4;
    let (mut histories, mut ops, mut denied, mut busy, mut wakes, mut retired, mut stopped) = (0u64,0u64,0u64,0u64,0u64,0u64,0u64);
    let mut donor = ActorTaskLedger::new(ActorIncarnation{id:8,generation:1},1).unwrap();
    let other = ActorIncarnation{id:8,generation:1};
    let did = donor.admit_in_authenticated_turn(other,None).unwrap();
    donor.start_or_resume(other,did).unwrap();
    let invalid = donor.suspend(other,did).unwrap();
    for mut word in 0..ALPHABET.pow(DEPTH) {
        let mut ledger = ActorTaskLedger::new(OWNER,2).unwrap();
        let ids = [ledger.admit_in_authenticated_turn(OWNER,None).unwrap(),ledger.admit_in_authenticated_turn(OWNER,None).unwrap()];
        let mut slots = [Slot{stage:Some(S::Ready),cancelled:false};2];
        let mut tickets: [Option<TaskWakeTicket>;2] = [None,None];
        let mut stop = false;
        for _ in 0..DEPTH {
            let op = word % ALPHABET; word /= ALPHABET;
            if op == 16 {
                assert_eq!(ledger.stop(OWNER),Ok(()));
                stop=true; stopped+=1;
                for s in &mut slots { if s.stage.is_some() {s.cancelled=true;} }
            } else {
                let i=(op%2) as usize; let action=op/2; let s=slots[i];
                let id=ids[i]; let ticket=tickets[i].unwrap_or(invalid);
                let occupied=matches!(slots[1-i].stage,Some(S::Running|S::Suspending));
                let expected = if matches!(action,0|1|3) && stop {Err(E::Stopped)}
                    else if s.stage.is_none() {Err(E::MissingTask)}
                    else { match action {
                        0 => if s.cancelled {Err(E::Cancelled)} else if s.stage==Some(S::Suspended){Err(E::WakeRequired)} else if s.stage!=Some(S::Ready){Err(E::InvalidTransition)} else if occupied {Err(E::ActorBusy)} else {Ok(())},
                        1 => if s.cancelled {Err(E::Cancelled)} else if s.stage!=Some(S::Running){Err(E::InvalidTransition)} else {Ok(())},
                        2 => if s.stage==Some(S::Suspending)&&tickets[i].is_some(){Ok(())}else{Err(E::InvalidWake)},
                        3 => if s.cancelled {Err(E::Cancelled)} else if s.stage!=Some(S::Suspended)||tickets[i].is_none(){Err(E::InvalidWake)}else if occupied{Err(E::ActorBusy)}else{Ok(())},
                        4 => Ok(()),
                        5 => if s.stage==Some(S::Running){Ok(())}else{Err(E::InvalidTransition)},
                        6 => if s.cancelled&&matches!(s.stage,Some(S::Ready|S::Suspended)){Ok(())}else{Err(E::NotQuiescent)},
                        7 => if s.stage==Some(S::Done){Ok(())}else{Err(E::NotQuiescent)},
                        _ => unreachable!()
                    }};
                let actual=match action {
                    0=>ledger.start_or_resume(OWNER,id),
                    1=>ledger.suspend(OWNER,id).map(|t|{tickets[i]=Some(t);}),
                    2=>ledger.confirm_suspended_turn_returned(OWNER,id,ticket),
                    3=>ledger.resume_from_authenticated_wake(OWNER,id,ticket),
                    4=>ledger.request_cancel(OWNER,id),
                    5=>ledger.complete_turn(OWNER,id),
                    6=>ledger.cleanup_cancelled(OWNER,id),
                    7=>ledger.retire(OWNER,id),
                    _=>unreachable!()
                };
                assert_eq!(actual,expected,"action {action} slot {i}");
                if expected==Ok(()) {match action{
                    0|3=>{slots[i].stage=Some(S::Running);if action==3{wakes+=1;}},
                    1=>slots[i].stage=Some(S::Suspending),
                    2=>slots[i].stage=Some(S::Suspended),
                    4=>slots[i].cancelled=true,
                    5|6=>slots[i].stage=Some(S::Done),
                    7=>{slots[i].stage=None;retired+=1;},
                    _=>unreachable!()
                }}else{denied+=1;if expected==Err(E::ActorBusy){busy+=1;}}
            }
            ops+=1;
            for i in 0..2 {
                assert_eq!(ledger.stage(ids[i]),slots[i].stage);
                assert_eq!(ledger.is_cancel_requested(ids[i]),slots[i].stage.map(|_|slots[i].cancelled));
            }
            let live=slots.iter().filter(|s|s.stage.is_some()).count();
            assert_eq!(ledger.outstanding(),live);
            assert_eq!(ledger.is_physically_quiescent(),live==0);
            assert!(slots.iter().filter(|s|matches!(s.stage,Some(S::Running|S::Suspending))).count()<=1);
        }
        histories+=1;
    }
    assert_eq!(histories,83521);assert_eq!(ops,334084);
    assert!(denied>0&&busy>0&&wakes>0&&retired>0&&stopped>0);
    println!("RUST_TASK_PRODUCT_PASS histories={histories} operations={ops} denials={denied} busy={busy} wakes={wakes} retired={retired} stop={stopped}");
}

// Two independent cleanup stacks with the same ordinals; receipt identity
// is not interchangeable. Each scenario begins after guest turns return.
// This checks the actual serial host ledger, not scheduler authenticity.
#[test]
fn cleanup_receipt_identity_product() {
    const ALPHABET: u32 = 11;
    const DEPTH: u32 = 5;
    #[derive(Clone, Copy)]
    struct Debt { stage: Option<S>, remaining: u8, cancelled: bool }
    let (mut histories, mut operations, mut denied, mut wrong_identity, mut quarantines, mut retirements) =
        (0u64,0u64,0u64,0u64,0u64,0u64);
    for mut word in 0..ALPHABET.pow(DEPTH) {
        let mut ledger=ActorTaskLedger::new(OWNER,2).unwrap();
        let ids=[ledger.admit_in_authenticated_turn(OWNER,None).unwrap(),
                 ledger.admit_in_authenticated_turn(OWNER,None).unwrap()];
        for id in ids {
            ledger.start_or_resume(OWNER,id).unwrap();
            ledger.commit_cleanup(OWNER,id,0).unwrap();
            ledger.commit_cleanup(OWNER,id,1).unwrap();
            ledger.complete_turn(OWNER,id).unwrap();
        }
        let mut debt=[Debt{stage:Some(S::CleanupReady),remaining:2,cancelled:false};2];
        let mut receipts=[None;2];
        for _ in 0..DEPTH {
            let op=word%ALPHABET;word/=ALPHABET;
            if op==10 {
                assert_eq!(ledger.stop(OWNER),Ok(()));
                for d in &mut debt {if d.stage.is_some(){d.cancelled=true;}}
            } else {
                let i=(op%2) as usize;
                let action=op/2;
                let d=debt[i];
                let id=ids[i];
                let expected=if d.stage.is_none(){Err(E::MissingTask)}else{match action {
                    0=>if d.stage!=Some(S::CleanupReady){Err(E::InvalidCleanup)}
                       else if debt.iter().any(|x|x.stage==Some(S::Quarantined)){Err(E::Quarantined)}
                       else if debt.iter().any(|x|x.stage==Some(S::Cleaning)){Err(E::ActorBusy)}
                       else{Ok(())},
                    1|3=>if d.stage==Some(S::Cleaning){Ok(())}else{Err(E::InvalidCleanup)},
                    2=>Err(E::InvalidCleanup),
                    4=>if d.stage==Some(S::Done){Ok(())}else{Err(E::NotQuiescent)},
                    _=>unreachable!()
                }};
                // When there is no saved receipt, use an actual receipt from a
                // separate donor with a distinct actor incarnation.
                let foreign=||{
                    let owner=ActorIncarnation{id:8,generation:11};
                    let mut donor=ActorTaskLedger::new(owner,1).unwrap();
                    let t=donor.admit_in_authenticated_turn(owner,None).unwrap();
                    donor.start_or_resume(owner,t).unwrap();
                    donor.commit_cleanup(owner,t,0).unwrap();
                    donor.complete_turn(owner,t).unwrap();
                    donor.claim_cleanup(owner,t).unwrap()
                };
                let actual=match action {
                    0=>ledger.claim_cleanup(OWNER,id).map(|receipt|{
                        assert_eq!(receipt.ordinal(),d.remaining-1);
                        receipts[i]=Some(receipt);
                    }),
                    1=>ledger.confirm_cleanup_turn_returned(OWNER,id,receipts[i].unwrap_or_else(foreign)),
                    2=>ledger.confirm_cleanup_turn_returned(OWNER,id,receipts[1-i].unwrap_or_else(foreign)),
                    3=>ledger.quarantine_cleanup_turn(OWNER,id,receipts[i].unwrap_or_else(foreign)),
                    4=>ledger.retire(OWNER,id),
                    _=>unreachable!()
                };
                assert_eq!(actual,expected,"action {action}, slot {i}");
                if expected.is_ok(){
                    match action {
                        0=>debt[i].stage=Some(S::Cleaning),
                        1=>{debt[i].remaining-=1;debt[i].stage=Some(if debt[i].remaining==0{S::Done}else{S::CleanupReady});},
                        3=>{debt[i].stage=Some(S::Quarantined);quarantines+=1;
                            for x in &mut debt{if x.stage.is_some(){x.cancelled=true;}}},
                        4=>{debt[i].stage=None;retirements+=1;},
                        _=>unreachable!()
                    }
                }else{
                    denied+=1;
                    if action==2&&d.stage==Some(S::Cleaning)&&receipts[1-i].is_some(){wrong_identity+=1;}
                }
            }
            operations+=1;
            for i in 0..2 {
                assert_eq!(ledger.stage(ids[i]),debt[i].stage);
                assert_eq!(ledger.is_cancel_requested(ids[i]),debt[i].stage.map(|_|debt[i].cancelled));
            }
            let live=debt.iter().filter(|d|d.stage.is_some()).count();
            assert_eq!(ledger.outstanding(),live);
            assert_eq!(ledger.is_physically_quiescent(),live==0);
            assert!(debt.iter().filter(|d|d.stage==Some(S::Cleaning)).count()<=1);
        }
        histories+=1;
    }
    // Five steps permit exactly two complete two-obligation retirement words.
    assert_eq!((histories,operations,denied,wrong_identity,quarantines,retirements),
        (161051,805255,589656,94,18384,2));
    println!("RUST_CLEANUP_IDENTITY_PASS histories={histories} operations={operations} denials={denied} wrong_identity={wrong_identity} quarantines={quarantines} retirements={retirements}");
}

// Theatre refinement: full capacity remains charged through cancellation,
// physical turn return, and every cleanup acknowledgement, until retirement.
// Actual trusted-host ledger only; this does not authenticate the scheduler's
// physical acknowledgements or exercise guest lowering.
#[test]
fn theatre_capacity_reuse_after_cleanup_product() {
    let mut cycles = 0u64;
    let mut discharged = 0u64;
    let mut full_denials = 0u64;
    for capacity in [1usize, 2, 4] {
        for width in [0u8, 1, 2, 64] {
            for mode in 0..3 {
                let mut ledger = ActorTaskLedger::new(OWNER, capacity).unwrap();
                // Fill all but one record with ready tasks. The final record
                // is recycled, but identities must continue increasing.
                let fillers: Vec<_> = (1..capacity)
                    .map(|_| ledger.admit_in_authenticated_turn(OWNER, None).unwrap())
                    .collect();
                let mut previous = None;
                for _ in 0..32 {
                    let id = ledger.admit_in_authenticated_turn(OWNER, None).unwrap();
                    if let Some(prior) = previous { assert!(id > prior); }
                    previous = Some(id);
                    assert_eq!(ledger.outstanding(), capacity);
                    ledger.start_or_resume(OWNER, id).unwrap();
                    for ordinal in 0..width {
                        ledger.commit_cleanup(OWNER, id, ordinal).unwrap();
                    }
                    assert_eq!(ledger.admit_in_authenticated_turn(OWNER, None), Err(E::Capacity));
                    full_denials += 1;
                    match mode {
                        0 => ledger.complete_turn(OWNER, id).unwrap(),
                        1 => {
                            ledger.request_cancel(OWNER, id).unwrap();
                            assert_eq!(ledger.cleanup_cancelled(OWNER, id), Err(E::NotQuiescent));
                            assert_eq!(ledger.retire(OWNER, id), Err(E::NotQuiescent));
                            ledger.complete_turn(OWNER, id).unwrap();
                        }
                        2 => {
                            let wake = ledger.suspend(OWNER, id).unwrap();
                            ledger.request_cancel(OWNER, id).unwrap();
                            assert_eq!(ledger.cleanup_cancelled(OWNER, id), Err(E::NotQuiescent));
                            assert_eq!(ledger.retire(OWNER, id), Err(E::NotQuiescent));
                            ledger.confirm_suspended_turn_returned(OWNER, id, wake).unwrap();
                            ledger.cleanup_cancelled(OWNER, id).unwrap();
                        }
                        _ => unreachable!(),
                    }
                    for ordinal in (0..width).rev() {
                        assert_eq!(ledger.stage(id), Some(S::CleanupReady));
                        assert_eq!(ledger.retire(OWNER, id), Err(E::NotQuiescent));
                        let receipt = ledger.claim_cleanup(OWNER, id).unwrap();
                        assert_eq!(receipt.ordinal(), ordinal);
                        assert_eq!(ledger.retire(OWNER, id), Err(E::NotQuiescent));
                        assert_eq!(ledger.admit_in_authenticated_turn(OWNER, None), Err(E::Capacity));
                        full_denials += 1;
                        ledger.confirm_cleanup_turn_returned(OWNER, id, receipt).unwrap();
                        discharged += 1;
                        assert_eq!(ledger.outstanding(), capacity);
                    }
                    assert_eq!(ledger.stage(id), Some(S::Done));
                    assert!(!ledger.is_physically_quiescent());
                    assert_eq!(ledger.admit_in_authenticated_turn(OWNER, None), Err(E::Capacity));
                    full_denials += 1;
                    ledger.retire(OWNER, id).unwrap();
                    assert_eq!(ledger.outstanding(), capacity - 1);
                    assert_eq!(ledger.stage(id), None);
                    assert_eq!(ledger.is_physically_quiescent(), capacity == 1);
                    cycles += 1;
                }
                for id in fillers {
                    ledger.request_cancel(OWNER, id).unwrap();
                    ledger.cleanup_cancelled(OWNER, id).unwrap();
                    ledger.retire(OWNER, id).unwrap();
                }
                assert!(ledger.is_physically_quiescent());
            }
        }
    }
    assert_eq!((cycles, discharged, full_denials), (1152, 19296, 21600));
    println!("RUST_THEATRE_REUSE_PASS cycles={cycles} cleanup_acks={discharged} full_denials={full_denials}");
}
