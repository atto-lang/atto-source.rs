use super::{Error, FrameDispatcher, Wait};
use std::collections::{BTreeSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

#[cfg(unix)]
#[path = "checkpoint_stream.rs"]
pub mod stream;

pub const MAX_BYTES: usize = 65_536;

/// Version comes from the committed actor state, never a process clock.
/// The external owner must ensure incarnation uniqueness across restarts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Key {
    pub actor: u64,
    pub incarnation: u64,
    pub version: u64,
}

#[derive(Debug)]
pub enum Failure {
    Admission(Error),
    Capture(io::Error),
    InvalidSize,
    Busy,
    Offline,
    /// A write may have reached storage. Reconcile by key before retrying.
    Unconfirmed(io::Error),
}

#[derive(Default)]
struct Response {
    result: Option<io::Result<()>>,
    waiter: Option<Waker>,
}

struct Receipt(Arc<Mutex<Response>>);
impl Drop for Receipt {
    fn drop(&mut self) {
        let waiter = self.0.lock().unwrap().waiter.take();
        drop(waiter);
    }
}

impl Receipt {
    async fn wait(self) -> Result<(), Failure> {
        std::future::poll_fn(|cx| {
            let next = cx.waker().clone();
            let mut r = self.0.lock().unwrap();
            if let Some(result) = r.result.take() {
                return Poll::Ready(result.map_err(Failure::Unconfirmed));
            }
            let old = r.waiter.replace(next);
            drop(r);
            drop(old);
            Poll::Pending
        })
        .await
    }
}

struct Job {
    key: Key,
    bytes: Box<[u8]>,
    reply: Option<Arc<Mutex<Response>>>,
}
impl Job {
    fn publish(&mut self, result: io::Result<()>) -> Option<Waker> {
        let reply = self.reply.take()?;
        let mut r = reply.lock().unwrap();
        r.result = Some(result);
        r.waiter.take()
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        // A dropped driver cannot acknowledge a queued request.
        if let Some(w) = self.publish(Err(io::ErrorKind::BrokenPipe.into())) {
            w.wake();
        }
    }
}

struct State {
    capacity: usize,
    pending: VecDeque<Job>,
    active: BTreeSet<u64>,
    accepting: bool,
    producers: bool,
    waiter: Option<Waker>,
}

struct Senders(Arc<Mutex<State>>);
impl Drop for Senders {
    fn drop(&mut self) {
        let wake = {
            let mut state = self.0.lock().unwrap();
            state.producers = false;
            state.waiter.take()
        };
        if let Some(w) = wake {
            w.wake();
        }
    }
}

#[derive(Clone)]
pub struct Queue {
    senders: Arc<Senders>,
}

/// Single consumer integrated with the host completion reactor.
pub struct Driver(Arc<Mutex<State>>);

/// A detached write owned by the trusted provider until physical settlement.
/// Dropping the caller's future does not release this slot.
#[must_use = "finish after durable completion or drop to report an uncertain result"]
pub struct Request {
    job: Job,
    state: Arc<Mutex<State>>,
}

/// Bound all accepted writes, including requests already handed to the provider.
pub fn queue(capacity: usize) -> io::Result<(Queue, Driver)> {
    if !(1..=1024).contains(&capacity) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let state = Arc::new(Mutex::new(State {
        capacity,
        pending: VecDeque::with_capacity(capacity),
        active: BTreeSet::new(),
        accepting: true,
        producers: true,
        waiter: None,
    }));
    Ok((
        Queue {
            senders: Arc::new(Senders(state.clone())),
        },
        Driver(state),
    ))
}

impl Queue {
    fn submit(&self, job: Job) -> Result<(), Failure> {
        let wake = {
            let mut state = self.senders.0.lock().unwrap();
            if !state.accepting {
                return Err(Failure::Offline);
            }
            if state.pending.len() + state.active.len() >= state.capacity {
                return Err(Failure::Busy);
            }
            state.pending.push_back(job);
            state.waiter.take()
        };
        if let Some(w) = wake {
            w.wake();
        }
        Ok(())
    }
}

impl Driver {
    /// Return the earliest eligible write. A stalled actor holds only its
    /// own lane. Poll again after registering each request with the host.
    /// None means that all senders and all accepted writes have retired.
    pub fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Request>> {
        let next = cx.waker().clone();
        let mut state = self.0.lock().unwrap();
        let old = state.waiter.take();
        let result = if let Some(i) = state
            .pending
            .iter()
            .position(|job| !state.active.contains(&job.key.actor))
        {
            let job = state.pending.remove(i).unwrap();
            state.active.insert(job.key.actor);
            Poll::Ready(Some(Request {
                job,
                state: self.0.clone(),
            }))
        } else if !state.producers && state.active.is_empty() {
            Poll::Ready(None)
        } else {
            state.waiter = Some(next);
            Poll::Pending
        };
        drop(state);
        drop(old);
        result
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap();
        state.accepting = false;
        let pending = std::mem::take(&mut state.pending);
        let waiter = state.waiter.take();
        drop(state);
        drop(waiter);
        // Outstanding provider requests retain their own settlement authority.
        drop(pending);
    }
}

impl Request {
    pub fn key(&self) -> Key {
        self.job.key
    }
    pub fn bytes(&self) -> &[u8] {
        &self.job.bytes
    }

    /// Only acknowledge after the provider's durability barrier. The
    /// provider must retain this exact handle until the operation retires.
    pub fn complete(mut self, result: io::Result<Key>) {
        let result = result.and_then(|key| {
            if key == self.key() {
                Ok(())
            } else {
                Err(io::ErrorKind::InvalidData.into())
            }
        });
        self.settle(result);
    }

    fn settle(&mut self, result: io::Result<()>) {
        if self.job.reply.is_none() {
            return;
        }
        let mut abandoned = Vec::new();
        let (driver, receipt) = {
            let mut state = self.state.lock().unwrap();
            // A queued successor may depend on uncertain state. Discard only
            // that actor's successors, with their notifications outside the lock.
            if result.is_err() {
                for i in (0..state.pending.len()).rev() {
                    if state.pending[i].key.actor == self.job.key.actor {
                        abandoned.push(state.pending.remove(i).unwrap());
                    }
                }
            }
            let receipt = self.job.publish(result);
            state.active.remove(&self.job.key.actor);
            (state.waiter.take(), receipt)
        };
        drop(abandoned);
        if let Some(w) = receipt {
            w.wake();
        }
        if let Some(w) = driver {
            w.wake();
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        self.settle(Err(io::ErrorKind::BrokenPipe.into()));
    }
}

impl<F, const N: usize> FrameDispatcher<F, N> {
    /// The trusted capture callback synchronously detaches committed state
    /// and its version at the same boundary. It must enforce codec limits
    /// while encoding and perform no I/O. The admission window ends before
    /// enqueue. Cancellation after enqueue does not revoke an accepted write.
    /// The supervisor owns self-wake and must reconcile uncertain outcomes.
    pub async fn checkpoint(
        &self,
        queue: &Queue,
        requester: Option<Wait>,
        capture: impl FnOnce() -> io::Result<(u64, Vec<u8>)>,
    ) -> Result<Key, Failure> {
        let window = self
            .snapshot_window(requester)
            .await
            .map_err(Failure::Admission)?;
        let (actor, incarnation) = {
            let s = self.state.lock().unwrap();
            (s.gate.actor, s.gate.incarnation)
        };
        let (version, bytes) = capture().map_err(Failure::Capture)?;
        drop(window);
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return Err(Failure::InvalidSize);
        }
        let key = Key {
            actor,
            incarnation,
            version,
        };
        let receipt = Receipt(Arc::default());
        let job = Job {
            key,
            bytes: bytes.into_boxed_slice(),
            reply: Some(receipt.0.clone()),
        };
        queue.submit(job)?;
        receipt.wait().await?;
        Ok(key)
    }
}
