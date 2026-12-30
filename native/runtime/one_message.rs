//! Link with a trusted oresc chain or serial counter application object. This runtime
//! owns up to eight synchronous actors with one slot each.
//! The caller consumes each output before observing physical termination.
#[allow(dead_code)]
#[path = "../src/receive_admission_v1.rs"]
mod admission;
use admission::{FrameDispatcher, Kind, Mode, Outcome};
#[allow(dead_code)]
#[path = "../../src/actor_spawn_reservation.rs"]
mod reservation;
use reservation::{Charge, Gate};
use std::io::Write;

// Fixed logical charges for the scalar profile, not measurements of RSS.
fn budget(n: u64) -> Charge {
    Charge::new(4608 * n, 1024 * n, 8 * n, n).expect("bounded positive child count")
}

fn child_limit() -> Result<u64, ()> {
    match std::env::var("ATTO_WORKERS_MAX_CHILDREN") {
        Err(std::env::VarError::NotPresent) => Ok(8),
        Ok(s) if matches!(s.as_bytes(), [b'1'..=b'8']) => Ok(u64::from(s.as_bytes()[0] - b'0')),
        _ => {
            let _ = writeln!(std::io::stderr(), "E_SPAWN_POLICY");
            Err(())
        }
    }
}

extern "C" {
    fn atto_receive_one_v1(mail: i64) -> i64;
}

fn run(serial: i64, input: i64, count: i64) -> Result<(), ()> {
    let mode = match serial {
        0 => Mode::Concurrent,
        1 => Mode::Serial,
        _ => return Err(()),
    };
    if !(1..=8).contains(&count) {
        return Err(());
    }
    let trace = std::env::var_os("ATTO_TRACE_ONE").is_some();
    let mut gate = Gate::<8, 1>::new(budget(child_limit()?));
    // Preflight the closed group before constructing or publishing any child.
    let mut permits = Vec::with_capacity(count as usize);
    for _ in 0..count {
        match gate.reserve(budget(1)) {
            Ok(p) => permits.push(p),
            Err(error) => {
                for p in &permits {
                    gate.retire(p).map_err(|_| ())?;
                    gate.release_after_quiescence(p).map_err(|_| ())?;
                }
                if gate.usage() == [0; 4] && error == reservation::Error::Quota {
                    let _ = writeln!(std::io::stderr(), "E_SPAWN_QUOTA");
                }
                return Err(());
            }
        }
    }
    let mut children = Vec::with_capacity(count as usize);
    for (index, p) in permits.iter().enumerate() {
        let init = gate.begin_init(p).map_err(|_| ())?;
        let actor = FrameDispatcher::<i64, 1>::new(index as u64 + 1, 1, mode, 1, 0);
        if !gate.complete_init(&init, actor.is_ok()).map_err(|_| ())? {
            return Err(());
        }
        children.push(actor.map_err(|_| ())?);
    }
    // One terminal receipt per child, reserved before publishing readiness.
    let mut tickets = Vec::with_capacity(children.len());
    if trace {
        for _ in &children {
            let _ = writeln!(std::io::stderr(), "ready {mode:?}");
        }
    }
    let mut value = input;
    for (actor, p) in children.iter().zip(&permits) {
        let lease = gate
            .try_enter_receive_checked(p)
            .map_err(|_| ())?
            .ok_or(())?;
        let ticket = actor.submit(Kind::Data, value).map_err(|_| ())?;
        if trace {
            let _ = writeln!(std::io::stderr(), "sent");
        }
        let outcome = actor
            .dispatch(ticket, |frame| {
                // SAFETY: the trusted companion object exports this exact scalar ABI.
                value = unsafe { atto_receive_one_v1(*frame) };
                false
            })
            .map_err(|_| ())?;
        if outcome != Outcome::CleanupReady {
            return Err(());
        }
        actor.fence();
        gate.retire(p).map_err(|_| ())?;
        gate.finish_receive(&lease).map_err(|_| ())?;
        tickets.push(ticket);
    }
    let result = {
        let mut out = std::io::stdout().lock();
        write!(out, "{value}")
            .and_then(|_| out.flush())
            .map_err(|_| ())
    };
    if trace && result.is_ok() {
        let _ = writeln!(std::io::stderr(), "output");
    }
    for ((actor, ticket), p) in children.into_iter().zip(tickets).zip(&permits) {
        actor.retire(ticket).map_err(|_| ())?;
        if !actor.checkpoint_ready() {
            return Err(());
        }
        drop(actor);
        gate.release_after_quiescence(p).map_err(|_| ())?;
        if trace {
            let _ = writeln!(
                std::io::stderr(),
                "{}",
                if result.is_ok() { "done" } else { "failed" }
            );
        }
    }
    if gate.usage() != [0; 4] {
        return Err(());
    }
    result
}

#[no_mangle]
// Static binding for the sole workers supervisor. There is one root call,
// one local edge and one terminal result per child. No actor reference escapes
// and no revocation or replacement can race this synchronous scope.
pub extern "C" fn atto_workers_run_one_v1(serial: i64, input: i64, count: i64) -> i32 {
    if run(serial, input, count).is_ok() {
        0
    } else {
        1
    }
}

fn counter(mut state: i64, count: i64, receive: extern "C" fn(i64, i64) -> i64) -> Result<(), ()> {
    if !(1..=64).contains(&count) || state < 0 {
        return Err(());
    }
    let trace = std::env::var_os("ATTO_TRACE_ONE").is_some();
    let mut gate = Gate::<8, 1>::new(budget(child_limit()?));
    let p = gate.reserve(budget(1)).map_err(|_| ())?;
    let init = gate.begin_init(&p).map_err(|_| ())?;
    let actor = FrameDispatcher::<i64, 1>::new(1, 1, Mode::Serial, 1, 0);
    if !gate.complete_init(&init, actor.is_ok()).map_err(|_| ())? {
        return Err(());
    }
    let actor = actor.map_err(|_| ())?;
    if trace {
        let _ = writeln!(std::io::stderr(), "ready Serial");
    }
    let mut out = std::io::stdout().lock();
    let mut result = Ok(());
    for i in 0..count {
        // SAFETY: the compiler supplies this trusted scalar turn input accessor.
        let mail = unsafe { atto_receive_one_v1(i) };
        let lease = gate
            .try_enter_receive_checked(&p)
            .map_err(|_| ())?
            .ok_or(())?;
        let access = admission::StateAccess::Groups {
            reads: 1,
            writes: 1,
        };
        let ticket = actor
            .submit_with_access(Kind::Data, mail, access)
            .map_err(|_| ())?;
        if trace {
            let _ = writeln!(std::io::stderr(), "sent");
        }
        let outcome = actor
            .dispatch(ticket, |frame| {
                state = receive(state, *frame);
                false
            })
            .map_err(|_| ())?;
        if outcome != Outcome::CleanupReady {
            return Err(());
        }
        actor.retire(ticket).map_err(|_| ())?;
        gate.finish_receive(&lease).map_err(|_| ())?;
        result = write!(out, "{state}")
            .and_then(|_| out.flush())
            .map_err(|_| ());
        if result.is_err() {
            break;
        }
        if trace {
            let _ = writeln!(std::io::stderr(), "output");
        }
    }
    actor.fence();
    gate.retire(&p).map_err(|_| ())?;
    if !actor.checkpoint_ready() {
        return Err(());
    }
    drop(actor);
    gate.release_after_quiescence(&p).map_err(|_| ())?;
    if gate.usage() != [0; 4] {
        return Err(());
    }
    result?;
    if trace {
        let _ = writeln!(std::io::stderr(), "done");
    }
    Ok(())
}

#[no_mangle]
pub extern "C" fn atto_workers_counter_v1(
    initial: i64,
    count: i64,
    receive: extern "C" fn(i64, i64) -> i64,
) -> i32 {
    i32::from(counter(initial, count, receive).is_err())
}
