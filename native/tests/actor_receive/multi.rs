//! Deterministic timer service. The generated component chooses the next
//! continuation and delay. The host owns each frame and wake identity.
#[allow(dead_code)]
#[path = "../../src/receive_admission_v1.rs"]
mod admission;
use admission::{Error, FrameDispatcher, Kind, Mode, Outcome, StateAccess, Wait};

extern "C" {
    fn atto_actor_serial_v2() -> i64;
    fn atto_actor_reads_v2() -> u64;
    fn atto_actor_writes_v2() -> u64;
    fn atto_actor_step_v2(pc: i64, payload: i64, output: *mut i64) -> i64;
}

#[derive(Debug, PartialEq, Eq)]
struct Frame {
    payload: i64,
    pc: i64,
}

fn step(pc: i64, payload: i64) -> (i64, i64) {
    let mut out = -123;
    // SAFETY: trusted linked v2 code takes two scalar values and a
    // writable, aligned, non-escaping pointer to a single i64.
    let status = unsafe { atto_actor_step_v2(pc, payload, &mut out) };
    (status, out)
}

const N: usize = 1000;
fn main() {
    let args: Vec<_> = std::env::args().collect();
    let delays: Vec<i64> = args[2].split(',').map(|v| v.parse().unwrap()).collect();
    let delta: i64 = args[3].parse().unwrap();
    // SAFETY: trusted v2 component, no arguments or host pointer access.
    let (serial, reads, writes) = unsafe {
        (
            atto_actor_serial_v2(),
            atto_actor_reads_v2(),
            atto_actor_writes_v2(),
        )
    };
    assert_eq!((reads, writes), (0, 0));
    let access = StateAccess::Groups { reads, writes };
    let mode = match serial {
        0 => Mode::Concurrent,
        1 => Mode::Serial,
        _ => panic!(),
    };
    assert_eq!(format!("{mode:?}"), args[1]);
    let terminal = delays.len() as i64;
    for pc in [-1, terminal + 1, i64::MAX] {
        assert_eq!(step(pc, 0), (-1, -123));
    }
    let extreme = if delta > 0 { i64::MAX } else { i64::MIN };
    assert_eq!(step(terminal, extreme), (-2, -123));
    assert_eq!(step(0, extreme), (1, delays[0]));
    let width = if mode == Mode::Serial { 1 } else { N };
    let d = FrameDispatcher::<Frame, N>::with_limits(1, 1, mode, width, 0, 0, 1).unwrap();
    let mut replies = vec![None; N];
    let mut peak = 0;
    let mut cancelled = 0;
    let mut now = 0;
    for start in (0..N).step_by(width) {
        let mut runnable = Vec::new();
        for id in start..start + width {
            let t = d
                .submit_with_access(
                    Kind::Data,
                    Frame {
                        payload: id as i64,
                        pc: 0,
                    },
                    access,
                )
                .unwrap();
            runnable.push((id, t, None::<Wait>));
        }
        let mut round = 0;
        while !runnable.is_empty() {
            let mut parked = Vec::new();
            for (id, t, previous) in runnable.drain(..) {
                let mut transition = None;
                let outcome = d
                    .dispatch(t, |frame| {
                        let (next, value) = step(frame.pc, frame.payload);
                        assert!(next >= 0);
                        frame.pc = next;
                        transition = Some((next, value));
                        next > 0
                    })
                    .unwrap();
                let (next, value) = transition.unwrap();
                match outcome {
                    Outcome::Suspended(wait) => {
                        assert_eq!(next, round as i64 + 1);
                        assert_eq!(value, delays[round]);
                        if let Some(old) = previous {
                            assert_ne!(old, wait);
                            assert_eq!(d.wake(old), Err(Error::WrongPhase));
                        }
                        parked.push((now + value, id, t, wait));
                    }
                    Outcome::CleanupReady => {
                        assert_eq!((round, next), (delays.len(), 0));
                        assert!(replies[id].replace(value).is_none());
                        d.retire(t).unwrap();
                        assert_eq!(d.wake(previous.unwrap()), Err(Error::Stale));
                    }
                }
            }
            peak = peak.max(parked.len());
            if round == 0 {
                assert!(matches!(
                    d.submit(Kind::Data, Frame { pc: 0, payload: -1 }),
                    Err((Error::Capacity, _))
                ));
            }
            // Reverse equal-deadline delivery to expose payload/slot mixups.
            for (deadline, id, t, wait) in parked.into_iter().rev() {
                now = now.max(deadline);
                if round == 1 && id % 7 == 0 {
                    d.cancel(t).unwrap();
                    assert_eq!(d.wake(wait), Err(Error::WrongPhase));
                    assert_eq!(d.dispatch(t, |_| panic!()), Err(Error::WrongPhase));
                    d.retire(t).unwrap();
                    assert_eq!(d.wake(wait), Err(Error::Stale));
                    cancelled += 1;
                } else {
                    d.wake(wait).unwrap();
                    assert_eq!(d.wake(wait), Err(Error::WrongPhase));
                    runnable.push((id, t, Some(wait)));
                }
            }
            round += 1;
        }
    }
    assert_eq!(peak, width);
    for (id, reply) in replies.iter().enumerate() {
        let skipped = delays.len() > 1 && id % 7 == 0;
        assert_eq!(*reply, (!skipped).then_some(id as i64 + delta));
    }
    d.fence();
    assert!(d.checkpoint_ready());
    println!(
        "PASS {mode:?} peak={peak} waits={terminal} cancelled={cancelled} replies={}",
        N - cancelled
    );
}
