//! Native component ABI qualification. One dispatch thread, one timer producer.
//! The host drives the park/resume protocol. No interpreter or source parser.
#[allow(dead_code)]
#[path = "../../src/receive_admission_v1.rs"]
mod admission;
use admission::{Error, FrameDispatcher, Kind, Mode, Outcome, StateAccess, Wait};
use std::sync::mpsc;
use std::time::{Duration, Instant};

extern "C" {
    fn atto_actor_serial_v1() -> i64;
    fn atto_actor_park_ns_v1() -> i64;
    fn atto_actor_reply_v1(payload: i64) -> i64;
}

const N: usize = 1000;
fn main() {
    // SAFETY: The executable links one compiler-created v1 component with
    // these exact scalar signatures. No guest pointers cross the ABI.
    let mode = match unsafe { atto_actor_serial_v1() } {
        0 => Mode::Concurrent,
        1 => Mode::Serial,
        _ => panic!("invalid actor mode"),
    };
    let args: Vec<_> = std::env::args().collect();
    let expected_delay: i64 = args[2].parse().unwrap();
    let delta: i64 = args[3].parse().unwrap();
    assert_eq!(format!("{mode:?}"), args[1]);
    let width = if mode == Mode::Serial { 1 } else { N };
    let dispatcher = FrameDispatcher::<i64, N>::with_limits(1, 1, mode, width, 0, 0, 1).unwrap();
    let (schedule, timers) = mpsc::sync_channel::<(Instant, Wait)>(N);
    let (fire, ready) = mpsc::sync_channel(N);
    let timer = std::thread::spawn(move || {
        // One constant delay per component. Deadlines arrive in order.
        for (deadline, wait) in timers {
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
            fire.send(wait).unwrap();
        }
    });
    let mut replies = Vec::new();
    let mut peak = 0;
    for start in (0..N).step_by(width) {
        let mut batch = Vec::new();
        for i in start..start + width {
            let ticket = dispatcher
                .submit_with_access(
                    Kind::Data,
                    i as i64,
                    StateAccess::Groups {
                        reads: 0,
                        writes: 0,
                    },
                )
                .unwrap();
            let mut deadline = None;
            let result = dispatcher
                .dispatch(ticket, |_| {
                    let ns = unsafe { atto_actor_park_ns_v1() };
                    assert_eq!(ns, expected_delay);
                    deadline = Some(Instant::now() + Duration::from_nanos(ns as u64));
                    true
                })
                .unwrap();
            let Outcome::Suspended(wait) = result else {
                panic!("missing suspension")
            };
            let due = deadline.unwrap();
            schedule.send((due, wait)).unwrap();
            batch.push((ticket, wait, due));
            peak = peak.max(batch.len());
        }
        assert_eq!(
            dispatcher.submit(Kind::Data, -1),
            Err((Error::Capacity, -1))
        );
        for (ticket, wait, due) in batch {
            let signal = ready.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(signal, wait);
            assert!(Instant::now() >= due);
            dispatcher.wake(signal).unwrap();
            assert_eq!(dispatcher.wake(signal), Err(Error::WrongPhase));
            assert_eq!(
                dispatcher.dispatch(ticket, |payload| {
                    replies.push(unsafe { atto_actor_reply_v1(*payload) });
                    false
                }),
                Ok(Outcome::CleanupReady)
            );
            dispatcher.retire(ticket).unwrap();
            assert_eq!(dispatcher.wake(signal), Err(Error::Stale));
        }
    }
    drop(schedule);
    timer.join().unwrap();
    assert_eq!(peak, width);
    dispatcher.fence();
    assert!(dispatcher.checkpoint_ready());
    assert_eq!(
        replies,
        (0..N as i64).map(|i| i + delta).collect::<Vec<_>>()
    );
    println!(
        "PASS {mode:?} live={peak} workers=1 replies={} delay_ns={expected_delay}",
        replies.len()
    );
}
