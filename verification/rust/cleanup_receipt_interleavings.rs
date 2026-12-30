// Direct tests of the existing trusted-host ledger, not a second implementation.
// The physical scheduler must authenticate the receipts; this tests logical fences.
#[path = "../../src/actor_task_lifecycle.rs"]
mod actor_task_lifecycle;
use actor_task_lifecycle::{ActorIncarnation, ActorTaskLedger, TaskError, TaskId, TaskStage};

const OWNER: ActorIncarnation = ActorIncarnation { id: 7, generation: 11 };

fn ready(l: &mut ActorTaskLedger, owner: ActorIncarnation, count: u8) -> TaskId {
    let t = l.admit_in_authenticated_turn(owner, None).unwrap();
    l.start_or_resume(owner, t).unwrap();
    for n in 0..count { l.commit_cleanup(owner, t, n).unwrap(); }
    l.complete_turn(owner, t).unwrap();
    t
}

#[test]
fn cancellation_at_every_cleanup_boundary_preserves_debt() {
    for count in 1u8..=64 {
        // Request cancellation before each claim, during each active receipt,
        // or after all callbacks. Each schedule must preserve all ordinals.
        for cut in 0..=2 * usize::from(count) {
            let mut l = ActorTaskLedger::new(OWNER, 1).unwrap();
            let t = ready(&mut l, OWNER, count);
            for (i, ordinal) in (0..count).rev().enumerate() {
                if cut == 2*i { l.request_cancel(OWNER, t).unwrap(); }
                let receipt = l.claim_cleanup(OWNER, t).unwrap();
                assert_eq!(receipt.ordinal(), ordinal);
                if cut == 2*i+1 { l.request_cancel(OWNER, t).unwrap(); }
                assert_eq!(l.stage(t), Some(TaskStage::Cleaning));
                assert_eq!(l.cleanup_cancelled(OWNER, t), Err(TaskError::NotQuiescent));
                assert_eq!(l.retire(OWNER, t), Err(TaskError::NotQuiescent));
                l.confirm_cleanup_turn_returned(OWNER, t, receipt).unwrap();
                assert_eq!(l.confirm_cleanup_turn_returned(OWNER, t, receipt),
                    Err(TaskError::InvalidCleanup));
            }
            if cut == 2*usize::from(count) { l.request_cancel(OWNER, t).unwrap(); }
            assert_eq!(l.stage(t), Some(TaskStage::Done));
            assert_eq!(l.is_cancel_requested(t), Some(true));
            assert!(!l.is_physically_quiescent());
            l.retire(OWNER, t).unwrap();
            assert!(l.is_physically_quiescent());
        }
    }
}

#[test]
fn old_incarnation_receipt_rejected_even_with_equal_task_and_ordinal() {
    let next = ActorIncarnation { id: OWNER.id, generation: OWNER.generation + 1 };
    let mut old = ActorTaskLedger::new(OWNER, 1).unwrap();
    let t = ready(&mut old, OWNER, 1);
    let stale = old.claim_cleanup(OWNER, t).unwrap();
    old.confirm_cleanup_turn_returned(OWNER, t, stale).unwrap();
    old.retire(OWNER, t).unwrap();
    let mut new = ActorTaskLedger::new(next, 1).unwrap();
    let u = ready(&mut new, next, 1);
    let receipt = new.claim_cleanup(next, u).unwrap();
    assert_eq!(t, u);
    assert_eq!(receipt.ordinal(), stale.ordinal());
    assert_eq!(new.confirm_cleanup_turn_returned(next, u, stale), Err(TaskError::InvalidCleanup));
    assert_eq!(new.quarantine_cleanup_turn(next, u, stale), Err(TaskError::InvalidCleanup));
    assert_eq!(new.confirm_cleanup_turn_returned(OWNER, u, receipt), Err(TaskError::StaleActor));
    assert_eq!(new.stage(u), Some(TaskStage::Cleaning));
    assert_eq!(new.retire(next, u), Err(TaskError::NotQuiescent));
    new.confirm_cleanup_turn_returned(next, u, receipt).unwrap();
    new.retire(next, u).unwrap();
    assert!(new.is_physically_quiescent());
}

#[test]
fn retired_task_receipt_cannot_settle_or_quarantine_reused_capacity() {
    let mut l = ActorTaskLedger::new(OWNER, 1).unwrap();
    let a = ready(&mut l, OWNER, 1);
    let stale = l.claim_cleanup(OWNER, a).unwrap();
    l.confirm_cleanup_turn_returned(OWNER, a, stale).unwrap();
    l.retire(OWNER, a).unwrap();
    let b = ready(&mut l, OWNER, 1);
    let current = l.claim_cleanup(OWNER, b).unwrap();
    assert_ne!(a, b);
    assert_eq!(stale.ordinal(), current.ordinal());
    assert_eq!(l.confirm_cleanup_turn_returned(OWNER, b, stale), Err(TaskError::InvalidCleanup));
    assert_eq!(l.quarantine_cleanup_turn(OWNER, b, stale), Err(TaskError::InvalidCleanup));
    assert_eq!(l.stage(b), Some(TaskStage::Cleaning));
    l.stop(OWNER).unwrap();
    assert_eq!(l.retire(OWNER, b), Err(TaskError::NotQuiescent));
    l.confirm_cleanup_turn_returned(OWNER, b, current).unwrap();
    l.retire(OWNER, b).unwrap();
    assert!(l.is_physically_quiescent());
}
