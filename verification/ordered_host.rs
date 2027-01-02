//! Deterministic single-thread executor. Each pending poll returns all the
//! way to this driver before the owner releases the carrier. No Tokio or VM.
#![allow(dead_code)]
#[path = "../src/buffered_stdio.rs"]
mod buffered_stdio;
#[path = "../src/locality_budget.rs"]
mod locality_budget;
#[path = "../src/ready_slots.rs"]
mod ready_slots;
#[path = "../src/stdio_scheduler.rs"]
mod stdio_scheduler;
use buffered_stdio::{Admission, Error, Owner, Ticket};
use std::{
    cell::{Cell, RefCell},
    future::{poll_fn, Future},
    task::{Context, Poll, Waker},
};
use stdio_scheduler::{AuthorizedStdio, ImmediateWrite, Outcome};
pub struct Output {
    lane: std::rc::Rc<RefCell<AuthorizedStdio>>,
    owner: Owner,
    serial: Cell<u64>,
    pending: Cell<Option<Ticket>>,
    completion: Cell<Option<Outcome>>,
}
impl Output {
    // Only the host observes admission for accounting. No guest return slot.
    #[inline]
    fn write_discard(&self, text: &str) {
        let _ = self.try_write(text);
    }
    fn try_write(&self, text: &str) -> Result<ImmediateWrite, Error> {
        self.lane
            .borrow_mut()
            .try_write(self.owner, self.serial.get(), text)
    }
    async fn write(&self, text: &str) -> Result<(), Error> {
        let admission = self
            .lane
            .borrow_mut()
            .write(self.owner, self.serial.get(), text)?;
        if let Admission::Pending(ticket) = admission {
            assert!(self.pending.replace(Some(ticket)).is_none());
            // Only dispatch can poll this future again. Never resubmit text.
            poll_fn(|_| match self.completion.take() {
                None => Poll::Pending,
                Some(Outcome::Admitted) => Poll::Ready(Ok(())),
                Some(Outcome::Rejected(e)) => Poll::Ready(Err(e)),
                Some(Outcome::Cancelled) => panic!("cancelled frames are retired without repoll"),
            })
            .await?;
        }
        Ok(())
    }
}
include!(env!("ORDERED_GUEST"));
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Normal,
    Broken,
    Cancel,
    Prefill,
}
fn run(slots: usize, mode: Mode, expected: &str, parks: usize) {
    let mut lane = AuthorizedStdio::new(2, slots, slots * 2, 2, 8).unwrap();
    let owner = lane.start(1).unwrap();
    let peer = lane.start(2).unwrap();
    let serial = lane.enter_carrier(owner).unwrap();
    if mode == Mode::Prefill {
        assert_eq!(lane.write(owner, serial, "P\n"), Ok(Admission::Accepted));
    }
    let io = Output {
        lane: std::rc::Rc::new(RefCell::new(lane)),
        owner,
        serial: Cell::new(serial),
        pending: Cell::new(None),
        completion: Cell::new(None),
    };
    let mut guest = Box::pin(guest(&io));
    let mut cx = Context::from_waker(Waker::noop());
    let mut output = String::new();
    let mut peers = 0;
    loop {
        assert!(peers <= parks);
        let result = guest.as_mut().poll(&mut cx);
        let mut lane = io.lane.borrow_mut();
        if let Poll::Ready(value) = result {
            assert!(lane.exit_carrier(owner, io.serial.get()));
            assert_eq!(
                value,
                match mode {
                    Mode::Broken => Err(Error::SinkFailed),
                    _ if slots == 1 => Ok(ImmediateWrite::WouldBlock),
                    _ => Ok(ImmediateWrite::Accepted),
                }
            );
            break;
        }
        let ticket = io.pending.take().unwrap();
        assert!(lane.retire_carrier(owner, io.serial.get(), ticket));
        assert!(lane.dispatch().unwrap().is_none());
        // A second execution runs on this same worker before any drain.
        let p = lane.enter_carrier(peer).unwrap();
        drop(lane);
        let other = Output {
            lane: io.lane.clone(),
            owner: peer,
            serial: Cell::new(p),
            pending: Cell::new(None),
            completion: Cell::new(None),
        };
        assert_eq!(peer_guest::guest(&other), Ok(ImmediateWrite::WouldBlock));
        assert!(other.pending.get().is_none());
        let mut lane = io.lane.borrow_mut();
        assert!(lane.exit_carrier(peer, p));
        peers += 1;
        if mode == Mode::Cancel {
            assert!(lane.cancel(owner, ticket));
        } else {
            let (sink, record) = lane.take_sink().unwrap();
            if mode == Mode::Broken {
                assert_eq!(lane.finish_sink(sink, false), Err(Error::SinkFailed));
            } else {
                output.push_str(&record);
                lane.finish_sink(sink, true).unwrap();
            }
        }
        let (resume, next) = lane.dispatch().unwrap().unwrap();
        assert_eq!((resume.owner, resume.ticket), (owner, ticket));
        assert!(lane.dispatch().unwrap().is_none());
        assert_ne!(next, io.serial.replace(next));
        if mode == Mode::Cancel {
            assert_eq!(resume.outcome, Outcome::Cancelled);
            assert!(lane.exit_carrier(owner, next));
            break;
        }
        io.completion.set(Some(resume.outcome));
    }
    drop(guest);
    let mut lane = io.lane.borrow_mut();
    lane.seal();
    while let Some((sink, record)) = lane.take_sink() {
        output.push_str(&record);
        lane.finish_sink(sink, true).unwrap();
    }
    assert!(lane.drained());
    assert_eq!(peers, parks);
    assert_eq!(output, expected);
    let counts = lane.immediate_counts();
    assert_eq!(counts.accepted + counts.would_block, 1 + peers as u64);
    assert_eq!(counts.failed, 0);
    println!("{mode:?} slots={slots} peer_turns={peers} output={output:?}");
}
fn standalone() {
    let mut lane = AuthorizedStdio::new(1, 1, 2, 1, 2).unwrap();
    let owner = lane.start(1).unwrap();
    let serial = lane.enter_carrier(owner).unwrap();
    let io = Output {
        lane: std::rc::Rc::new(RefCell::new(lane)),
        owner,
        serial: Cell::new(serial),
        pending: Cell::new(None),
        completion: Cell::new(None),
    };
    let call: fn(&Output) -> () = discarded::guest;
    call(&io);
    call(&io);
    io.lane.borrow_mut().seal();
    call(&io);
    assert!(io.pending.get().is_none());
    let mut lane = io.lane.borrow_mut();
    let counts = lane.immediate_counts();
    assert_eq!(
        (counts.accepted, counts.would_block, counts.failed),
        (1, 1, 1)
    );
    let (ticket, record) = lane.take_sink().unwrap();
    assert_eq!(record, "B\n");
    lane.finish_sink(ticket, true).unwrap();
    assert!(lane.exit_carrier(owner, serial));
    assert!(lane.drained());
    println!("void: accepted=1 would_block=1 failed=1");
}
fn main() {
    standalone();
    run(3, Mode::Normal, "A\nB\nC\n", 0);
    run(2, Mode::Normal, "A\nB\nC\n", 1);
    run(1, Mode::Normal, "A\nC\n", 1);
    run(1, Mode::Prefill, "P\nA\nC\n", 2);
    run(1, Mode::Broken, "", 1);
    run(1, Mode::Cancel, "A\n", 1);
}
