//! Link to a compiler-produced object. Controlled time and in-memory output
//! make message loss, reordered replies and premature resumption observable.
#[allow(dead_code)]
#[path = "../../src/receive_admission_v1.rs"]
mod admission;
use admission::{FrameDispatcher, Kind, Mode, Outcome};
use std::{collections::VecDeque, fmt::Write};

extern "C" {
    fn atto_recovery_input_v1(index: i64) -> i64;
    fn atto_recovery_step_v1(pc: i64, mail: i64, state: i64, out: *mut i64) -> i64;
}

type Dispatcher = FrameDispatcher<(i64, i64), 1>;

fn start(incarnation: u64) -> Dispatcher {
    Dispatcher::new(1, incarnation, Mode::Serial, 1, 0).unwrap()
}

fn step(pc: i64, mail: i64, state: i64) -> (i64, [i64; 3]) {
    let mut out = [-1; 3];
    // Linked, trusted object. Only the writable three-word buffer crosses FFI.
    let tag = unsafe { atto_recovery_step_v1(pc, mail, state, out.as_mut_ptr()) };
    (tag, out)
}

fn main() {
    let mut committed = unsafe { atto_recovery_input_v1(0) };
    let mut mailbox = VecDeque::new();
    for index in 1..=65 {
        let value = unsafe { atto_recovery_input_v1(index) };
        if value == -1 {
            break;
        }
        mailbox.push_back(value);
    }
    assert!((1..=64).contains(&mailbox.len()));
    for invalid in [-1, i64::MAX] {
        assert_eq!(step(invalid, 0, committed), (-1, [-1; 3]));
    }
    let mut generation = 1;
    let mut dispatcher = start(generation);
    let mut events = String::new();
    let mut now_ms = 0;
    while let Some(message) = mailbox.pop_front() {
        write!(events, "mail {message} ").unwrap();
        let ticket = dispatcher.submit(Kind::Data, (0, message)).unwrap();
        let mut last_wait = None;
        loop {
            let mut delay = None;
            let mut restart = false;
            let outcome = dispatcher
                .dispatch(ticket, |(pc, mail)| loop {
                    let (status, [state, next, data]) = step(*pc, *mail, committed);
                    match status {
                        2 => {
                            assert_eq!(state, committed);
                            assert!(next > *pc);
                            *pc = next;
                            write!(events, "print {state} ").unwrap();
                        }
                        1 => {
                            assert!(next > *pc && data >= 0);
                            assert_eq!(step(next, -1, state), (-1, [-1; 3]));
                            committed = state;
                            *pc = next;
                            delay = Some(data);
                            write!(events, "await {data} commit {state} ").unwrap();
                            return true;
                        }
                        0 => {
                            committed = state;
                            write!(events, "return {state} ").unwrap();
                            return false;
                        }
                        -3 | -2 => {
                            assert_eq!((state, next), (-1, -1));
                            let bytes = data.to_le_bytes();
                            let reason = if status == -2 {
                                assert_eq!(data, -1);
                                "overflow"
                            } else {
                                std::str::from_utf8(&bytes).unwrap().trim_end_matches('\0')
                            };
                            write!(events, "restart {reason} ").unwrap();
                            restart = true;
                            return false;
                        }
                        other => panic!("unknown transition {other}"),
                    }
                })
                .unwrap();
            match outcome {
                Outcome::Suspended(wait) => {
                    let due = now_ms + delay.unwrap();
                    // Only a timer producer can release this turn. Attempt a
                    // premature dispatch before delivering the virtual callback.
                    assert!(dispatcher.dispatch(ticket, |_| panic!("early")).is_err());
                    assert!(dispatcher.submit(Kind::Data, (0, 0)).is_err());
                    now_ms = due;
                    dispatcher.wake(wait).unwrap();
                    assert!(dispatcher.wake(wait).is_err());
                    last_wait = Some(wait);
                }
                Outcome::CleanupReady => {
                    dispatcher.retire(ticket).unwrap();
                    if restart {
                        dispatcher.fence();
                        assert!(dispatcher.checkpoint_ready());
                        generation += 1;
                        dispatcher = start(generation);
                    }
                    if let Some(wait) = last_wait {
                        assert!(dispatcher.wake(wait).is_err());
                    }
                    assert!(dispatcher.dispatch(ticket, |_| panic!("replay")).is_err());
                    break;
                }
            }
        }
    }
    dispatcher.fence();
    assert!(dispatcher.checkpoint_ready());
    write!(
        events,
        "final {committed} incarnation {generation} time {now_ms}"
    )
    .unwrap();
    assert_eq!(
        events,
        std::env::args().nth(1).expect("expected transcript")
    );
}
