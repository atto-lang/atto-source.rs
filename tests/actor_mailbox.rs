//! Receiver admission in the native Rust actor mailbox (P0 #1).
use atto_compiler::actor_mailbox::{Admission, Mailbox, MailboxLimits, Message, RejectReason, SharedMailbox};

fn msg(sender: &str, epoch: u64, payload: &[u8]) -> Message {
    Message { sender: sender.to_string(), epoch, payload: payload.to_vec() }
}

#[test]
fn admits_within_both_budgets_and_processes_in_order() {
    let mut mb = Mailbox::new(MailboxLimits::new(2, 10).unwrap());
    assert_eq!(mb.try_enqueue(msg("a", 0, b"hi")), Admission::Admitted);
    assert_eq!(mb.try_enqueue(msg("b", 0, b"yo!")), Admission::Admitted);
    assert_eq!(mb.len(), 2);
    assert_eq!(mb.queued_bytes(), 5);
    assert_eq!(mb.dequeue().unwrap().sender, "a");
    assert_eq!(mb.dequeue().unwrap().sender, "b");
    assert!(mb.dequeue().is_none());
    assert_eq!(mb.stats().admitted, 2);
    assert_eq!(mb.stats().processed, 2);
    assert_eq!(mb.abandoned(), 0);
}

#[test]
fn rejects_message_capacity_without_queueing() {
    let mut mb = Mailbox::new(MailboxLimits::new(1, 100).unwrap());
    assert_eq!(mb.try_enqueue(msg("a", 0, b"x")), Admission::Admitted);
    assert_eq!(mb.try_enqueue(msg("b", 0, b"y")), Admission::Rejected(RejectReason::CapacityMessages));
    assert_eq!(mb.len(), 1);
    assert_eq!(mb.stats().rejected_messages, 1);
    // Room frees only after processing, not by rejection.
    assert_eq!(mb.dequeue().unwrap().sender, "a");
    assert_eq!(mb.try_enqueue(msg("b", 0, b"y")), Admission::Admitted);
}

#[test]
fn rejects_byte_capacity_for_full_payload() {
    let mut mb = Mailbox::new(MailboxLimits::new(10, 5).unwrap());
    assert_eq!(mb.try_enqueue(msg("a", 0, b"12345")), Admission::Admitted);
    assert_eq!(mb.try_enqueue(msg("b", 0, b"1")), Admission::Rejected(RejectReason::CapacityBytes));
    assert_eq!(mb.stats().rejected_bytes, 1);
    assert_eq!(mb.len(), 1);
}

#[test]
fn epoch_fencing_rejects_stale_and_future_senders() {
    let mut mb = Mailbox::new(MailboxLimits::new(10, 100).unwrap());
    assert_eq!(mb.try_enqueue(msg("a", 0, b"x")), Admission::Admitted);
    mb.fence(42).unwrap();
    // Old owner (epoch 41) is fenced off; future epochs are not yet current.
    assert_eq!(mb.try_enqueue(msg("old", 41, b"x")), Admission::Rejected(RejectReason::StaleEpoch));
    assert_eq!(mb.try_enqueue(msg("future", 43, b"x")), Admission::Rejected(RejectReason::FutureEpoch));
    assert_eq!(mb.try_enqueue(msg("new", 42, b"x")), Admission::Admitted);
    assert_eq!(mb.stats().rejected_stale_epoch, 1);
    assert_eq!(mb.stats().rejected_future_epoch, 1);
    // Fencing never moves backwards.
    assert_eq!(mb.fence(42), Err("E_EPOCH_NOT_MONOTONIC"));
    assert_eq!(mb.fence(1), Err("E_EPOCH_NOT_MONOTONIC"));
    assert_eq!(mb.epoch(), 42);
}

#[test]
fn drain_abandoned_accounts_unprocessed_work() {
    let mut mb = Mailbox::new(MailboxLimits::new(10, 100).unwrap());
    mb.try_enqueue(msg("a", 0, b"x"));
    mb.try_enqueue(msg("b", 0, b"y"));
    mb.dequeue();
    assert_eq!(mb.drain_abandoned(), 1);
    assert_eq!(mb.abandoned(), 1);
    assert_eq!(mb.queued_bytes(), 0);
}

#[test]
fn shared_mailbox_bounds_concurrent_producers() {
    use std::sync::Arc;
    let mb = Arc::new(SharedMailbox::new(MailboxLimits::new(4, 1000).unwrap()));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let mb = Arc::clone(&mb);
        handles.push(std::thread::spawn(move || {
            (0..10).filter(|_| mb.try_enqueue(msg("p", 0, b"payload")) == Admission::Admitted).count()
        }));
    }
    for h in handles { h.join().unwrap(); }
    // Exactly the capacity was admitted; everything else was rejected, never queued.
    assert_eq!(mb.len(), 4);
    assert_eq!(mb.stats().admitted, 4);
    assert_eq!(mb.stats().rejected_messages, 76);
}

#[test]
fn limits_must_be_positive() {
    assert_eq!(MailboxLimits::new(0, 10), Err("E_MAILBOX_LIMITS"));
    assert_eq!(MailboxLimits::new(10, 0), Err("E_MAILBOX_LIMITS"));
}
