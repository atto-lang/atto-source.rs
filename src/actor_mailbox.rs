//! Native Rust host-side actor mailbox with receiver admission.
//!
//! This is the host runtime primitive behind P0 #1 (receiver admission in
//! the native Rust actor mailbox). It is **not** guest lowering: Atto
//! actors still compile to Wasm guests, and this module models the
//! admission boundary a host runtime must enforce before a message may
//! enter an actor's mailbox.
//!
//! Admission rules (fail-closed, non-parking):
//! - Admission is a decision, not processing. `try_enqueue` returns
//!   immediately with a typed rejection; it never blocks on capacity.
//! - Capacity is bounded in both messages and bytes. A message is
//!   admitted only when both budgets have room for its full payload.
//! - Epoch fencing: every message carries the sender's view of the
//!   receiver's ownership epoch. Only messages stamped with the
//!   mailbox's current epoch are admitted; stale (and future) epochs
//!   are rejected, so a fenced-off old owner cannot inject work.
//! - Rejected messages are never queued and are counted by reason, so
//!   admission, processing and abandonment stay distinguishable.
//!
//! The mailbox is single-threaded by design; `SharedMailbox` wraps it
//! in a `Mutex` for multi-threaded hosts without changing semantics.

use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// Authenticated sender identity (host-issued, never actor-supplied).
    pub sender: String,
    /// Sender's view of the receiver's ownership epoch.
    pub epoch: u64,
    pub payload: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectReason {
    /// Mailbox already holds `max_messages` queued messages.
    CapacityMessages,
    /// Admitting the payload would exceed `max_bytes` queued bytes.
    CapacityBytes,
    /// Message epoch is older than the mailbox's current epoch.
    StaleEpoch,
    /// Message epoch is newer than the mailbox's current epoch.
    FutureEpoch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    Rejected(RejectReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxLimits {
    pub max_messages: usize,
    pub max_bytes: usize,
}

impl MailboxLimits {
    pub fn new(max_messages: usize, max_bytes: usize) -> Result<Self, &'static str> {
        if max_messages == 0 || max_bytes == 0 {
            return Err("E_MAILBOX_LIMITS");
        }
        Ok(Self { max_messages, max_bytes })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MailboxStats {
    pub admitted: u64,
    pub processed: u64,
    pub rejected_messages: u64,
    pub rejected_bytes: u64,
    pub rejected_stale_epoch: u64,
    pub rejected_future_epoch: u64,
}

/// Ownership epoch fence (P3). The fence is the only authority that may
/// move a receiver's epoch, and it only ever moves forward: a strictly
/// greater epoch is required, so revoked authority can never become
/// current again. Messages stamped with any epoch other than the
/// current one are rejected at admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EpochFence {
    current: u64,
}

impl EpochFence {
    pub fn new(initial: u64) -> Self {
        Self { current: initial }
    }

    pub fn current(&self) -> u64 {
        self.current
    }

    /// Advance the fence. Only a strictly greater epoch is accepted;
    /// fencing never moves backwards.
    pub fn advance_to(&mut self, new_epoch: u64) -> Result<(), &'static str> {
        if new_epoch <= self.current {
            return Err("E_EPOCH_NOT_MONOTONIC");
        }
        self.current = new_epoch;
        Ok(())
    }

    /// Check a message's epoch against the fence. `Ok(())` only when the
    /// message is stamped with the current epoch.
    pub fn check(&self, epoch: u64) -> Result<(), RejectReason> {
        if epoch < self.current {
            Err(RejectReason::StaleEpoch)
        } else if epoch > self.current {
            Err(RejectReason::FutureEpoch)
        } else {
            Ok(())
        }
    }

    pub fn is_current(&self, epoch: u64) -> bool {
        epoch == self.current
    }
}

impl Default for EpochFence {
    fn default() -> Self {
        Self::new(0)
    }
}

pub struct Mailbox {
    limits: MailboxLimits,
    fence: EpochFence,
    queue: VecDeque<Message>,
    queued_bytes: usize,
    stats: MailboxStats,
}

impl Mailbox {
    pub fn new(limits: MailboxLimits) -> Self {
        Self { limits, fence: EpochFence::default(), queue: VecDeque::new(), queued_bytes: 0, stats: MailboxStats::default() }
    }

    pub fn epoch(&self) -> u64 { self.fence.current() }
    pub fn len(&self) -> usize { self.queue.len() }
    pub fn is_empty(&self) -> bool { self.queue.is_empty() }
    pub fn queued_bytes(&self) -> usize { self.queued_bytes }
    pub fn stats(&self) -> MailboxStats { self.stats }

    /// Advance the ownership epoch via the fence. Only a strictly
    /// greater epoch is accepted; fencing never moves backwards, so
    /// revoked authority cannot become current again. Messages stamped
    /// with the old epoch are rejected from now on.
    pub fn fence(&mut self, new_epoch: u64) -> Result<(), &'static str> {
        self.fence.advance_to(new_epoch)
    }

    /// Non-parking admission: decide immediately, never wait for room.
    pub fn try_enqueue(&mut self, message: Message) -> Admission {
        if let Err(reason) = self.fence.check(message.epoch) {
            match reason {
                RejectReason::StaleEpoch => self.stats.rejected_stale_epoch += 1,
                RejectReason::FutureEpoch => self.stats.rejected_future_epoch += 1,
                _ => unreachable!("fence only reports epoch reasons"),
            }
            return Admission::Rejected(reason);
        }
        if self.queue.len() >= self.limits.max_messages {
            self.stats.rejected_messages += 1;
            return Admission::Rejected(RejectReason::CapacityMessages);
        }
        if self.queued_bytes.saturating_add(message.payload.len()) > self.limits.max_bytes {
            self.stats.rejected_bytes += 1;
            return Admission::Rejected(RejectReason::CapacityBytes);
        }
        self.queued_bytes += message.payload.len();
        self.queue.push_back(message);
        self.stats.admitted += 1;
        Admission::Admitted
    }

    /// Take the oldest admitted message for processing. Admission and
    /// processing are distinct: a message counts as processed only here.
    pub fn dequeue(&mut self) -> Option<Message> {
        let message = self.queue.pop_front()?;
        self.queued_bytes = self.queued_bytes.saturating_sub(message.payload.len());
        self.stats.processed += 1;
        Some(message)
    }

    /// Messages admitted but neither processed nor still queued (e.g.
    /// dropped by a host shutdown path). Always zero unless the host
    /// discards queued work via `drain_abandoned`.
    pub fn abandoned(&self) -> u64 {
        self.stats.admitted.saturating_sub(self.stats.processed).saturating_sub(self.queue.len() as u64)
    }

    /// Drop all queued messages without processing them, accounting
    /// them as abandoned. Used on actor stop/fence teardown.
    pub fn drain_abandoned(&mut self) -> usize {
        let dropped = self.queue.len();
        self.queue.clear();
        self.queued_bytes = 0;
        dropped
    }
}

/// Thread-safe host mailbox. Admission semantics are identical to
/// `Mailbox`; the lock only serializes the decision, never waits for
/// capacity.
pub struct SharedMailbox {
    inner: Mutex<Mailbox>,
}

impl SharedMailbox {
    pub fn new(limits: MailboxLimits) -> Self {
        Self { inner: Mutex::new(Mailbox::new(limits)) }
    }
    pub fn try_enqueue(&self, message: Message) -> Admission {
        self.inner.lock().expect("mailbox lock poisoned").try_enqueue(message)
    }
    pub fn dequeue(&self) -> Option<Message> {
        self.inner.lock().expect("mailbox lock poisoned").dequeue()
    }
    pub fn fence(&self, new_epoch: u64) -> Result<(), &'static str> {
        self.inner.lock().expect("mailbox lock poisoned").fence(new_epoch)
    }
    pub fn stats(&self) -> MailboxStats {
        self.inner.lock().expect("mailbox lock poisoned").stats()
    }
    pub fn len(&self) -> usize {
        self.inner.lock().expect("mailbox lock poisoned").len()
    }
}

/// Host admission port (P2): the single boundary through which every
/// sender — TCP transport, future guest host imports, or a local
/// scheduler — must pass before a message may enter a receiver's
/// mailbox. Adapters (`Mailbox`, `SharedMailbox`) implement it; the
/// contract is fixed here so no sender can bypass admission:
///
/// - Admission is a decision, not processing: `admit` returns
///   immediately with a typed rejection and never parks on capacity.
/// - Epoch fencing (P3) is enforced inside `admit`: only messages
///   stamped with the current epoch are admitted.
/// - Rejections are typed (`RejectReason`) and counted, so admission,
///   processing and abandonment stay distinguishable.
pub trait AdmissionPort {
    /// Non-parking admission decision for one message.
    fn admit(&mut self, message: Message) -> Admission;
    /// Advance the receiver's ownership epoch (monotonic only).
    fn fence(&mut self, new_epoch: u64) -> Result<(), &'static str>;
    /// The receiver's current ownership epoch.
    fn current_epoch(&self) -> u64;
    /// Admission/processing accounting for this port.
    fn stats(&self) -> MailboxStats;
}

impl AdmissionPort for Mailbox {
    fn admit(&mut self, message: Message) -> Admission {
        self.try_enqueue(message)
    }
    fn fence(&mut self, new_epoch: u64) -> Result<(), &'static str> {
        Mailbox::fence(self, new_epoch)
    }
    fn current_epoch(&self) -> u64 {
        self.epoch()
    }
    fn stats(&self) -> MailboxStats {
        self.stats()
    }
}

impl AdmissionPort for SharedMailbox {
    fn admit(&mut self, message: Message) -> Admission {
        self.try_enqueue(message)
    }
    fn fence(&mut self, new_epoch: u64) -> Result<(), &'static str> {
        SharedMailbox::fence(self, new_epoch)
    }
    fn current_epoch(&self) -> u64 {
        self.inner.lock().expect("mailbox lock poisoned").epoch()
    }
    fn stats(&self) -> MailboxStats {
        self.stats()
    }
}
