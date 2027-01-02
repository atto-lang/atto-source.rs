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

// This example is linked directly with rustc, without Cargo dependencies.
// Per-call MSG_DONTWAIT | MSG_NOSIGNAL from the platform socket ABI. Do
// not toggle O_NONBLOCK on an inherited file description shared by aliases.
#[cfg(target_os = "linux")]
const SEND_FLAGS: i32 = 0x40 | 0x4000;
#[cfg(target_os = "macos")]
const SEND_FLAGS: i32 = 0x80 | 0x80000;
const F_GETFL: i32 = 3;
#[cfg(target_os = "linux")]
const O_NONBLOCK: i32 = 0x800;
#[cfg(target_os = "macos")]
const O_NONBLOCK: i32 = 0x4;
#[cfg(not(any(
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
compile_error!("the one-message runtime needs a nonblocking socket ABI");

// Fixed logical charges for the scalar profile, not measurements of RSS.
fn budget(n: u64) -> Charge {
    Charge::new(4608 * n, 1024 * n, 8 * n, n).expect("bounded positive child count")
}

fn child_limit() -> Result<u64, ()> {
    match std::env::var("ATTO_WORKERS_MAX_CHILDREN") {
        Err(std::env::VarError::NotPresent) => Ok(8),
        Ok(s) if matches!(s.as_bytes(), [b'1'..=b'8']) => Ok(u64::from(s.as_bytes()[0] - b'0')),
        _ => {
            let _ = try_record(2, "E_SPAWN_POLICY\n");
            Err(())
        }
    }
}

extern "C" {
    fn atto_receive_one_v1(mail: i64) -> i64;
    fn send(fd: i32, data: *const u8, len: usize, flags: i32) -> isize;
    fn fcntl(fd: i32, command: i32, ...) -> i32;
}

// The closed profile has no continuation for a pending output. Fail the
// turn on would-block, disconnect or an unsupported descriptor. Never
// replay a prefix or spin on a stalled peer. At most 20 bytes per record.
fn try_record(fd: i32, text: &str) -> Result<(), ()> {
    // A saturated Darwin AF_UNIX stream can still wait in sendto with
    // MSG_DONTWAIT alone. Require the host to own and maintain O_NONBLOCK.
    // SAFETY: F_GETFL takes no third argument and never mutates the fd.
    let flags = unsafe { fcntl(fd, F_GETFL) };
    if flags < 0 || flags & O_NONBLOCK == 0 {
        return Err(());
    }
    let mut bytes = text.as_bytes();
    while !bytes.is_empty() {
        // SAFETY: send only reads this live slice during the call.
        let n = unsafe { send(fd, bytes.as_ptr(), bytes.len(), SEND_FLAGS) };
        if n <= 0 {
            return Err(());
        }
        bytes = &bytes[n as usize..];
    }
    Ok(())
}

// Stop the trace on its first incomplete record. A slow diagnostic
// consumer must never delay a child or corrupt subsequent records.
fn tracer() -> impl FnMut(&str) {
    let mut trace = std::env::var_os("ATTO_TRACE_ONE").is_some();
    move |record| {
        if trace && try_record(2, record).is_err() {
            trace = false;
        }
    }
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
    let mut event = tracer();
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
                    let _ = try_record(2, "E_SPAWN_QUOTA\n");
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
    for _ in &children {
        event(match mode {
            Mode::Concurrent => "ready Concurrent\n",
            Mode::Serial => "ready Serial\n",
        });
    }
    let mut value = input;
    for (actor, p) in children.iter().zip(&permits) {
        let lease = gate
            .try_enter_receive_checked(p)
            .map_err(|_| ())?
            .ok_or(())?;
        let ticket = actor.submit(Kind::Data, value).map_err(|_| ())?;
        event("sent\n");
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
    let result = try_record(1, &value.to_string());
    if result.is_ok() {
        event("output\n");
    }
    for ((actor, ticket), p) in children.into_iter().zip(tickets).zip(&permits) {
        actor.retire(ticket).map_err(|_| ())?;
        if !actor.checkpoint_ready() {
            return Err(());
        }
        drop(actor);
        gate.release_after_quiescence(p).map_err(|_| ())?;
        event(if result.is_ok() { "done\n" } else { "failed\n" });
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
    let mut event = tracer();
    let mut gate = Gate::<8, 1>::new(budget(child_limit()?));
    let p = gate.reserve(budget(1)).map_err(|_| ())?;
    let init = gate.begin_init(&p).map_err(|_| ())?;
    let actor = FrameDispatcher::<i64, 1>::new(1, 1, Mode::Serial, 1, 0);
    if !gate.complete_init(&init, actor.is_ok()).map_err(|_| ())? {
        return Err(());
    }
    let actor = actor.map_err(|_| ())?;
    event("ready Serial\n");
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
        event("sent\n");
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
        result = try_record(1, &state.to_string());
        if result.is_err() {
            break;
        }
        event("output\n");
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
    event("done\n");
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
