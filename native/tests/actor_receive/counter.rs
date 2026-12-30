//! Trusted v3 ABI test host. Timers are advanced deterministically.
#[allow(dead_code)]
#[path = "../../src/receive_admission_v1.rs"]
mod admission;
use admission::{Error, FrameDispatcher, Kind, Mode, Outcome, StateAccess};
use std::sync::Mutex;

extern "C" {
    fn atto_counter_serial_v3() -> i64;
    fn atto_counter_initial_v3() -> i64;
    fn atto_counter_write_pc_v3() -> i64;
    fn atto_counter_step_v3(pc: i64, payload: i64, total: i64, out: *mut i64) -> i64;
}

fn step(pc: i64, payload: i64, total: i64) -> (i64, i64) {
    let mut out = -123;
    // Only compiler-created v3 objects are linked. The pointer is valid
    // for one call and is never part of the parked frame.
    let result = unsafe { atto_counter_step_v3(pc, payload, total, &mut out) };
    (result, out)
}

const N: usize = 1000;
#[derive(Debug)]
struct Frame {
    pc: i64,
    payload: i64,
}

fn main() {
    let (mode, initial, write_pc) = unsafe {
        (atto_counter_serial_v3(), atto_counter_initial_v3(), atto_counter_write_pc_v3())
    };
    assert_eq!((initial, write_pc), (0, 2));
    assert_eq!(mode.to_string(), std::env::args().nth(1).unwrap());
    assert_eq!(step(-1, 1, 0), (-1, -123));
    assert_eq!(step(3, 1, 0), (-1, -123));
    assert_eq!(step(2, 1, i64::MAX), (-2, -123));
    assert_eq!(step(2, -1, i64::MIN), (-2, -123));
    assert_eq!(step(0, 1, i64::MAX), (1, 3_000_000));
    let (mode, width) = match mode {
        0 => (Mode::Concurrent, N),
        1 => (Mode::Serial, 1),
        _ => panic!(),
    };
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 4 { return handoff(mode, &args); }
    assert_eq!(args.len(), 2);
    worker_probe(mode, write_pc);
    let d = FrameDispatcher::<Frame, N>::with_limits(1, 1, mode, width, 0, 0, 1).unwrap();
    let state = Mutex::new(initial);
    let mut committed = 0;
    let mut cancelled = 0;
    let mut peak = 0;
    for base in (0..N).step_by(width) {
        let mut batch = Vec::new();
        for id in base..base + width {
            let f = Frame { pc: 0, payload: id as i64 + 1 };
            // Conservative upper bound. The actual state loan is shorter.
            let t = d.submit_with_access(Kind::Data, f, StateAccess::Groups { reads: 1, writes: 1 }).unwrap();
            let Outcome::Suspended(first) = d.dispatch(t, |f| {
                let (pc, delay) = step(f.pc, f.payload, 0);
                assert_eq!((pc, delay), (1, 3_000_000));
                f.pc = pc;
                true
            }).unwrap() else { panic!() };
            batch.push((id, t, first));
        }
        peak = peak.max(batch.len());
        assert!(state.try_lock().is_ok());
        assert!(matches!(d.submit(Kind::Data, Frame { pc: 0, payload: -1 }), Err((Error::Capacity, _))));
        for (id, t, first) in batch.into_iter().rev() {
            d.wake(first).unwrap();
            let Outcome::Suspended(second) = d.dispatch(t, |f| {
                let (pc, delay) = step(f.pc, f.payload, 0);
                assert_eq!((pc, delay), (write_pc, 1_000_000));
                f.pc = pc;
                true
            }).unwrap() else { panic!() };
            assert_eq!(d.wake(first), Err(Error::WrongPhase));
            if id % 7 == 0 {
                d.cancel(t).unwrap();
                assert_eq!(d.wake(second), Err(Error::WrongPhase));
                assert_eq!(d.dispatch(t, |_| panic!()), Err(Error::WrongPhase));
                cancelled += 1;
            } else {
                d.wake(second).unwrap();
                d.dispatch(t, |f| {
                    assert_eq!(f.pc, write_pc);
                    let mut current = state.try_lock().unwrap();
                    let (status, candidate) = step(f.pc, f.payload, *current);
                    assert_eq!(status, 0);
                    assert_eq!(candidate, *current + id as i64 + 1);
                    *current = candidate;
                    false
                }).unwrap();
                committed += 1;
            }
            d.retire(t).unwrap();
            assert_eq!(d.wake(second), Err(Error::Stale));
        }
    }
    d.fence();
    assert!(d.checkpoint_ready());
    let total = *state.lock().unwrap();
    assert_eq!(total, (0..N).filter(|i| i % 7 != 0).map(|i| i as i64 + 1).sum::<i64>());
    assert_eq!((committed, cancelled, peak), (857, 143, width));
    println!("PASS {mode:?} peak={peak} committed={committed} cancelled={cancelled} total={total}");
}

// The script bounds the entire process with timeout. A broken overlap
// contract must fail the run even if one participant misses a barrier.
fn worker_probe(mode: Mode, write_pc: i64) {
    use std::sync::{Barrier, mpsc};
    use std::time::Duration;
    let width = if mode == Mode::Serial { 1 } else { 4 };
    let d = FrameDispatcher::<Frame, 4>::with_limits(2, 1, mode, width, 0, 0, width).unwrap();
    let write = StateAccess::Groups {reads: 1, writes: 1};
    let tickets: Vec<_> = (1..=width).map(|id| {
        d.submit_after_stateless_waits(Kind::Data, Frame {pc:0,payload:id as i64},
            write, u8::try_from(write_pc).unwrap()).unwrap()
    }).collect();
    let barrier = Barrier::new(width);
    for (pc, delay) in [(0,3_000_000),(1,1_000_000)] {
        std::thread::scope(|scope| {
            let mut joins = Vec::new();
            let d = &d;
            let barrier = &barrier;
            for &t in &tickets {
                joins.push(scope.spawn(move || {
                    let Outcome::Suspended(w) = d.dispatch(t, |f| {
                        assert_eq!(f.pc, pc);
                        barrier.wait();
                        let (next, ns) = step(f.pc, f.payload, 0);
                        assert_eq!((next,ns), (pc+1,delay));
                        f.pc = next;
                        barrier.wait();
                        true
                    }).unwrap() else {panic!()};
                    w
                }));
            }
            for handle in joins {
                let w = handle.join().unwrap();
                assert!(matches!(d.submit(Kind::Data, Frame {pc:0,payload:0}), Err((Error::Capacity,_))));
                d.wake(w).unwrap();
                assert_eq!(d.wake(w), Err(Error::WrongPhase));
            }
        });
    }
    d.fence();
    let total = Mutex::new(0);
    let commit = |f: &mut Frame| {
        let mut current = total.try_lock().unwrap();
        assert_eq!(f.pc, write_pc);
        let (status, next) = step(f.pc, f.payload, *current);
        assert_eq!(status, 0);
        *current = next;
        false
    };
    std::thread::scope(|scope| {
        let (entered, ready) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let d = &d;
        let first = tickets[0];
        scope.spawn(move || {
            assert_eq!(d.dispatch(first, |f| {
                entered.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(10)).unwrap();
                commit(f)
            }), Ok(Outcome::CleanupReady));
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(!d.checkpoint_ready());
        for &other in &tickets[1..] {
            assert_eq!(d.dispatch(other, |_| panic!()), Err(Error::Capacity));
        }
        release.send(()).unwrap();
    });
    for &other in &tickets[1..] {
        assert_eq!(d.dispatch(other, commit), Ok(Outcome::CleanupReady));
    }
    assert!(!d.checkpoint_ready());
    for t in tickets { d.retire(t).unwrap(); }
    assert!(d.checkpoint_ready());
    assert_eq!(*total.lock().unwrap(), (width*(width+1)/2) as i64);
    println!("PASS {mode:?} overlapping_wait_turns={width} exclusive_writers=1");
}

// Linux test fixture for a single externally fenced writer. No wake,
// process-local ticket, pointer or worker identity is persisted.
fn handoff(mode: Mode, args: &[String]) {
    use std::{fs, io::Write, path::Path};
    let dir = Path::new(&args[3]);
    let live = dir.join("live");
    let temp = dir.join("pending");
    let (epoch, prior, payload) = match args[2].as_str() {
        "verify" => {
            let bytes = fs::read(&live).unwrap();
            assert_eq!(bytes.len(), 25);
            assert_eq!(&bytes[..8], b"ATTOCTR3");
            assert_eq!(bytes[8], (mode == Mode::Serial) as u8);
            assert_eq!(bytes[9..17], 2u64.to_le_bytes());
            assert_eq!(bytes[17..25], 42i64.to_le_bytes());
            return;
        }
        "seed" => (1u64, 0i64, 17),
        "interrupt" | "restore" | "reject" => {
            let bytes = fs::read(&live).unwrap();
            // The fixture coordinator authorizes only epoch 1 and the
            // counter schema in the requested actor mode.
            let valid = bytes.len() == 25 && &bytes[..8] == b"ATTOCTR3"
                && bytes[8] == (mode == Mode::Serial) as u8
                && bytes[9..17] == 1u64.to_le_bytes();
            if args[2] == "reject" {
                assert!(!valid);
                return;
            }
            assert!(valid);
            let prior = i64::from_le_bytes(bytes[17..25].try_into().unwrap());
            assert_eq!(prior, 17);
            (2, prior, if args[2] == "interrupt" { 99 } else { 25 })
        }
        _ => panic!(),
    };
    let d = FrameDispatcher::<Frame, 1>::new(3, epoch, mode, 1, 0).unwrap();
    let t = d.submit(Kind::Data, Frame {pc:0,payload}).unwrap();
    d.fence();
    assert!(matches!(d.submit(Kind::Data, Frame {pc:0,payload:1}), Err((Error::Fenced,_))));
    for pc in 0..2 {
        let Outcome::Suspended(w) = d.dispatch(t, |f| {
            let (next, ns) = step(f.pc, f.payload, 0);
            assert_eq!(next, pc+1);
            assert!(ns>0);
            f.pc = next;
            true
        }).unwrap() else {panic!()};
        assert!(!d.checkpoint_ready());
        d.wake(w).unwrap();
    }
    let mut total = prior;
    d.dispatch(t, |f| {
        let (status, new) = step(f.pc, f.payload, total);
        assert_eq!(status,0);
        total = new;
        false
    }).unwrap();
    assert!(!d.checkpoint_ready());
    d.retire(t).unwrap();
    assert!(d.checkpoint_ready());
    assert_eq!(total, prior + payload);
    let mut file = fs::File::create(&temp).unwrap();
    file.write_all(b"ATTOCTR3").unwrap();
    file.write_all(&[(mode == Mode::Serial) as u8]).unwrap();
    file.write_all(&epoch.to_le_bytes()).unwrap();
    file.write_all(&total.to_le_bytes()).unwrap();
    file.sync_all().unwrap();
    if args[2] == "interrupt" {
        std::process::exit(86);
    }
    fs::rename(temp, live).unwrap();
    fs::File::open(dir).unwrap().sync_all().unwrap();
    println!("PASS {mode:?} epoch={epoch} total={total}");
}
