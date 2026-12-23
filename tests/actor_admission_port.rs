//! Admission port (P2) and epoch fence (P3) contract tests.
//!
//! The same exercise runs against both adapters (`Mailbox` and
//! `SharedMailbox`) through the `AdmissionPort` trait, so the two
//! cannot drift apart on fencing or typed-rejection semantics.
use atto_compiler::actor_mailbox::{
    Admission, AdmissionPort, EpochFence, Mailbox, MailboxLimits, Message, RejectReason,
    SharedMailbox,
};

fn msg(epoch: u64, payload: &[u8]) -> Message {
    Message { sender: "sender-1".to_string(), epoch, payload: payload.to_vec() }
}

fn limits() -> MailboxLimits {
    MailboxLimits::new(2, 16).unwrap()
}

/// The port contract, exercised generically over any adapter.
fn exercise_port<P: AdmissionPort>(port: &mut P) {
    // Current epoch admits; stale and future epochs are typed rejections.
    assert_eq!(port.admit(msg(0, b"a")), Admission::Admitted);
    assert_eq!(port.admit(msg(1, b"b")), Admission::Rejected(RejectReason::FutureEpoch));
    assert_eq!(port.current_epoch(), 0);

    // Fencing is monotonic: equal or lower epochs are refused.
    assert_eq!(port.fence(0), Err("E_EPOCH_NOT_MONOTONIC"));
    assert!(port.fence(3).is_ok());
    assert_eq!(port.current_epoch(), 3);
    assert_eq!(port.fence(2), Err("E_EPOCH_NOT_MONOTONIC"));
    assert_eq!(port.fence(3), Err("E_EPOCH_NOT_MONOTONIC"));

    // After fencing, old-epoch messages are stale; the new epoch admits.
    assert_eq!(port.admit(msg(0, b"old")), Admission::Rejected(RejectReason::StaleEpoch));
    assert_eq!(port.admit(msg(3, b"new")), Admission::Admitted);

    // Capacity is bounded in messages: the port holds 2, the third is
    // rejected by reason, never parked.
    assert_eq!(port.admit(msg(3, b"third")), Admission::Rejected(RejectReason::CapacityMessages));

    // Admission is distinct from processing: stats show 2 admitted,
    // 0 processed, and rejections counted by reason.
    let stats = port.stats();
    assert_eq!(stats.admitted, 2);
    assert_eq!(stats.processed, 0);
    assert_eq!(stats.rejected_stale_epoch, 1);
    assert_eq!(stats.rejected_future_epoch, 1);
    assert_eq!(stats.rejected_messages, 1);
}

#[test]
fn mailbox_satisfies_admission_port() {
    exercise_port(&mut Mailbox::new(limits()));
}

#[test]
fn shared_mailbox_satisfies_admission_port() {
    exercise_port(&mut SharedMailbox::new(limits()));
}

#[test]
fn byte_budget_rejection_is_typed_through_the_port() {
    let mut port = Mailbox::new(MailboxLimits::new(8, 4).unwrap());
    assert_eq!(port.admit(msg(0, b"1234")), Admission::Admitted);
    assert_eq!(port.admit(msg(0, b"x")), Admission::Rejected(RejectReason::CapacityBytes));
    assert_eq!(port.stats().rejected_bytes, 1);
}

#[test]
fn epoch_fence_only_moves_forward() {
    let mut fence = EpochFence::new(5);
    assert_eq!(fence.current(), 5);
    assert!(fence.is_current(5));
    assert!(!fence.is_current(4));
    assert_eq!(fence.check(5), Ok(()));
    assert_eq!(fence.check(4), Err(RejectReason::StaleEpoch));
    assert_eq!(fence.check(6), Err(RejectReason::FutureEpoch));
    assert_eq!(fence.advance_to(5), Err("E_EPOCH_NOT_MONOTONIC"));
    assert_eq!(fence.advance_to(4), Err("E_EPOCH_NOT_MONOTONIC"));
    assert!(fence.advance_to(6).is_ok());
    assert_eq!(fence.current(), 6);
    assert_eq!(fence.check(5), Err(RejectReason::StaleEpoch));
}

#[test]
fn epoch_fence_defaults_to_zero() {
    assert_eq!(EpochFence::default().current(), 0);
}
