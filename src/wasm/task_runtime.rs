//! Guest-side task runtime for the `atto.task.v1` ABI (docs/TASK_ABI_V1.md).
//!
//! The guest owns task *frames*; the host OresScheduler owns *scheduling*.
//! A frame is a fixed-size, generation-fenced arena block:
//!
//! ```text
//!   0 i32 task type      4 i32 resume PC      8 i32 state
//!  12 i32 generation    16 i64 result        24 i64 request
//!  32 i32 free link     36 i32 optional checked wake epoch
//!  40 .. 40+8*64 frame slots (params, then locals)
//! ```
//!
//! States: 1 LIVE (resumable), 2 RUNNING, 3 DONE, 5 CLOSED (on free list).
//! Handles are `generation << 32 | offset`; every export re-validates them,
//! so a stale, forged or recycled handle traps with panic code 7 instead of
//! reaching another task's frame.
//!
//! Each suspending callable compiles to `resume_k() -> i32 status`, reading
//! its frame from a module global set by `atto_task_resume`. Status values:
//! 0 DONE, 1 CALL, 2 AWAIT, 3 SPAWN, 4 DETACH, 5 SLEEP, 6 COOPERATE.
use super::*;
use crate::check::{TSuspend, TTask, TTaskStep};
use crate::check::{MAX_TASK_SLOTS, task_slot_offset};

pub const PANIC_TASK: i32 = 7;
fn slot_offset(index: usize) -> u32 {
    task_slot_offset(index).expect("typed task frame slot in bounds")
}
// One bit per eight-byte-aligned address in the original 1 MiB memory.
// Reserve the tail from ALL bump allocations in task modules, including
// strings/classes. Static literals are capped at 32 KiB by the checker.
const TASK_BITMAP_BYTES: i32 = (HEAP_PAGES as i32 * 65536) / 64;
pub(super) const TASK_HEAP_LIMIT: i32 = HEAP_PAGES as i32 * 65536 - TASK_BITMAP_BYTES;

fn bitmap_addr(e: &mut Emit, ptr: u32) {
    e.get(ptr); e.i32c(6); e.op(0x76); // ptr >>u 6
    e.i32c(TASK_HEAP_LIMIT); e.op(0x6A);
}
fn bitmap_mask(e: &mut Emit, ptr: u32) {
    e.i32c(1); e.get(ptr); e.i32c(3); e.op(0x76);
    e.i32c(7); e.op(0x71); e.op(0x74); // 1 << ((ptr >>u 3) & 7)
}
fn bitmap_load(e: &mut Emit) { e.op(0x2D); uleb(&mut e.code, 0); uleb(&mut e.code, 0); }
fn bitmap_store(e: &mut Emit) { e.op(0x3A); uleb(&mut e.code, 0); uleb(&mut e.code, 0); }
pub(super) const TASK_FRAME_BYTES: i32 = crate::check::TASK_FRAME_BYTES as i32;
const LIVE: i32 = 1;
const RUNNING: i32 = 2;
const DONE: i32 = 3;
const CLOSED: i32 = 5;
// Internal close-only PC; no normal step graph can reach it.
const CLOSE_CLEANUP_PC: i32 = -1;
const WAKE_EPOCH_OFFSET: u32 = 36;
/// Back-edge budget per turn before a task cooperates (status 6).
const FUEL_PER_TURN: i32 = 4096;
pub(super) const RT_NEW: u32 = 0;
pub(super) const RT_CHECK: u32 = 1;
pub(super) const RT_HANDLE: u32 = 2;
pub(super) const RT_MAIN: u32 = 3;
pub(super) const RT_RESUME: u32 = 4;
pub(super) const RT_REQUEST: u32 = 5;
pub(super) const RT_RESULT: u32 = 6;
pub(super) const RT_CLOSE: u32 = 7;
const RT_WAKE_EPOCH: u32 = 8;
const LEGACY_NAMES: [&str; 8] = [
    "atto.task_new", "atto.task_check", "atto.task_handle", "atto_task_main",
    "atto_task_resume", "atto_task_request", "atto_task_result", "atto_task_close",
];
const CHECKED_NAMES: [&str; 9] = [
    "atto.task_new", "atto.task_check", "atto.task_handle", "atto_task_main",
    "atto_task_resume_checked", "atto_task_request", "atto_task_result", "atto_task_close",
    "atto_task_wake_epoch",
];
const LEGACY_EXPORTS: [u32; 5] = [RT_MAIN, RT_RESUME, RT_REQUEST, RT_RESULT, RT_CLOSE];
const CHECKED_EXPORTS: [u32; 6] = [RT_MAIN, RT_RESUME, RT_REQUEST, RT_RESULT, RT_CLOSE, RT_WAKE_EPOCH];

pub(super) fn exports(checked_wakes: bool) -> &'static [u32] {
    if checked_wakes { &CHECKED_EXPORTS } else { &LEGACY_EXPORTS }
}

pub(super) fn runtime_names(checked_wakes: bool) -> &'static [&'static str] {
    if checked_wakes { &CHECKED_NAMES } else { &LEGACY_NAMES }
}

fn task_panic(e: &mut Emit) {
    panic(&mut e.code, PANIC_TASK);
}

/// Typed slot load/store for a frame slot of value type `t`.
fn slot_load(e: &mut Emit, t: Type, offset: u32) {
    match vt(t).expect("value slot") {
        I32 => e.load_i32(offset),
        I64 => e.load_i64(offset),
        _ => { e.op(0x2B); uleb(&mut e.code, 3); uleb(&mut e.code, offset as u64); }
    }
}

fn slot_store(e: &mut Emit, t: Type, offset: u32) {
    match vt(t).expect("value slot") {
        I32 => e.store_i32(offset),
        I64 => e.store_i64(offset),
        _ => { e.op(0x39); uleb(&mut e.code, 3); uleb(&mut e.code, offset as u64); }
    }
}

fn rt(l: &Layout, which: u32) -> u32 {
    l.func(l.task_first_func + which)
}

fn load_live_frame(e: &mut Emit<'_>, ptr: u32) {
    e.get(0);
    e.call(rt(e.l, RT_CHECK));
    e.set(ptr);
    e.get(ptr);
    e.load_i32(8);
    e.i32c(LIVE);
    e.op(0x47); // i32.ne
    e.open(0x04, 0x40, Frame::Other);
    task_panic(e);
    e.close();
}

/// Scratch locals of a resume body, after params, locals and ticket.
pub(super) struct ResumeLocals { pub fp: u32, pub pc: u32, pub fuel: u32, pub child: u32, pub args: u32 }

pub(super) fn max_child_args(task: &TTask) -> usize {
    task.steps.iter().filter_map(|s| match s {
        TTaskStep::Suspend(TSuspend::Call { args, .. } | TSuspend::Spawn { args, .. }) => Some(args.len()),
        _ => None,
    }).max().unwrap_or(0)
}

// All admitted persistent sites are top-level and statically ordered.
// Consume the persisted activation before calling a trusted observer.
// A host trap leaves RUNNING, which cannot be recycled by the close ABI.
fn task_defers(e: &mut Emit, body: &[TStmt], fp: u32) {
    for stmt in body.iter().rev() {
        if let TStmt::Defer { flag, args, body, .. } = stmt {
            e.get(*flag);
            e.open(0x04, 0x40, Frame::Other);
            e.i32c(0); e.set(*flag);
            e.get(fp); e.i64c(0); e.store_i64(slot_offset(*flag as usize));
            e.stmts(body);
            for (slot, _) in args.iter().rev() {
                e.get(fp); e.i64c(0); e.store_i64(slot_offset(*slot as usize));
            }
            e.close();
        }
    }
}

fn has_task_defers(body: &[TStmt]) -> bool {
    body.iter().any(|s| matches!(s, TStmt::Defer { .. }))
}

/// Emit the body of `resume_k` for one planned task. `slots` are the frame
/// slot types (callable params then locals).
pub(super) fn resume_body(e: &mut Emit, p: &TProgram, task: &TTask, slots: &[Type], r: ResumeLocals) {
    let (frame, wake, _) = e.l.task_globals.expect("task globals");
    let save = |e: &mut Emit| {
        e.get(r.fp); e.get(r.pc); e.store_i32(4);
        for (i, t) in slots.iter().enumerate() {
            e.get(r.fp); e.get(i as u32); slot_store(e, *t, slot_offset(i));
        }
    };
    e.global_get(frame); e.set(r.fp);
    e.get(r.fp); e.load_i32(4); e.set(r.pc);
    for (i, t) in slots.iter().enumerate() {
        e.get(r.fp); slot_load(e, *t, slot_offset(i)); e.set(i as u32);
    }
    let body = &p.funcs[task.function as usize].body;
    let cleanup = has_task_defers(body);
    if cleanup {
        e.get(r.pc); e.i32c(CLOSE_CLEANUP_PC); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        task_defers(e, body, r.fp);
        e.i32c(0); e.op(0x0F);
        e.close();
    }
    e.i32c(FUEL_PER_TURN); e.set(r.fuel);
    e.open(0x03, 0x40, Frame::Task);
    for (pc, step) in task.steps.iter().enumerate() {
        e.get(r.pc); e.i32c(pc as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        let next = |e: &mut Emit, to: u32| { e.i32c(to as i32); e.set(r.pc); e.br_to(Frame::Task); };
        match step {
            TTaskStep::Run(body) => {
                e.stmts(body);
                next(e, pc as u32 + 1);
            }
            TTaskStep::Guard { condition, on_false } => {
                e.expr(condition);
                e.open(0x04, 0x40, Frame::Other);
                e.i32c(pc as i32 + 1); e.set(r.pc);
                e.op(0x05);
                e.i32c(*on_false as i32); e.set(r.pc);
                e.close();
                e.br_to(Frame::Task);
            }
            TTaskStep::Jump { to, back } => {
                if *back {
                    e.get(r.fuel); e.i32c(1); e.op(0x6B); e.set(r.fuel);
                    e.get(r.fuel); e.op(0x45);
                    e.open(0x04, 0x40, Frame::Other);
                    e.i32c(*to as i32); e.set(r.pc);
                    save(e);
                    e.i32c(6); e.op(0x0F); // COOPERATE
                    e.close();
                }
                next(e, *to);
            }
            TTaskStep::ReadyInt { value, dest } => {
                e.expr(value);
                if let Some(slot) = dest { e.set(*slot); } else { e.op(0x1A); }
                e.i32c(pc as i32 + 1); e.set(r.pc);
                save(e);
                e.i32c(6); e.op(0x0F); // COOPERATE, no host payload
            }
            TTaskStep::Suspend(op) => {
                let status = match op {
                    TSuspend::Call { function, args } | TSuspend::Spawn { function, args, .. } => {
                        let child_type = p.tasks.iter().position(|t| t.function == *function)
                            .expect("planned callee task");
                        // Evaluate all arguments left-to-right before admitting a child.
                        // A throwing/trapping argument must not strand an unpublished
                        // child frame. Keep raw scalar bits in bounded Wasm locals.
                        for (j, a) in args.iter().enumerate() {
                            e.expr(a);
                            match vt(a.ty).expect("typed argument") {
                                I32 => e.op(0xAD), // i64.extend_i32_u
                                I64 => {},
                                _ => e.op(0xBD), // i64.reinterpret_f64
                            }
                            e.set(r.args + j as u32);
                        }
                        e.i32c(child_type as i32);
                        e.call(rt(e.l, RT_NEW));
                        e.set(r.child);
                        for (j, a) in args.iter().enumerate() {
                            e.get(r.child); e.get(r.args + j as u32);
                            match vt(a.ty).expect("typed argument") {
                                I32 => e.op(0xA7), // i32.wrap_i64
                                I64 => {},
                                _ => e.op(0xBF), // f64.reinterpret_i64
                            }
                            slot_store(e, a.ty, slot_offset(j));
                        }
                        e.get(r.fp);
                        e.get(r.child); e.call(rt(e.l, RT_HANDLE));
                        e.store_i64(24);
                        match op {
                            TSuspend::Call { .. } => 1,
                            TSuspend::Spawn { detached: false, .. } => 3,
                            _ => 4,
                        }
                    }
                    TSuspend::Await(v) => { e.get(r.fp); e.expr(v); e.store_i64(24); 2 }
                    TSuspend::Sleep(v) => { e.get(r.fp); e.expr(v); e.store_i64(24); 5 }
                    TSuspend::ReadyInt(_) => unreachable!("ready integer planned as its own step"),
                };
                e.i32c(pc as i32 + 1); e.set(r.pc);
                save(e);
                e.i32c(status); e.op(0x0F);
            }
            TTaskStep::Receive { dest, ty } => {
                e.global_get(wake);
                if vt(*ty) == Some(I32) { e.op(0xA7); } // i32.wrap_i64 (bool)
                e.set(*dest);
                next(e, pc as u32 + 1);
            }
            TTaskStep::Return(value) => {
                if let Some(v) = value {
                    e.get(r.fp);
                    e.expr(v);
                    if vt(v.ty) == Some(I32) { e.op(0xAD); } // i64.extend_i32_u
                    e.store_i64(16);
                }
                if cleanup { task_defers(e, body, r.fp); }
                e.i32c(0); e.op(0x0F); // DONE
            }
            TTaskStep::Unreachable => task_panic(e),
        }
        e.close();
    }
    task_panic(e); // corrupt PC
    e.close();
    task_panic(e);
}

/// Runtime functions appended after every other function (see RT_*).
fn run_turn(e: &mut Emit<'_>, p: &TProgram, ptr: u32, status: u32, frame: u32, wake: u32) {
    e.get(ptr); e.i32c(RUNNING); e.store_i32(8);
    e.get(ptr); e.global_set(frame);
    e.get(1); e.global_set(wake);
    for (ty, task) in p.tasks.iter().enumerate() {
        e.get(ptr); e.load_i32(0); e.i32c(ty as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.call(e.l.func(task.function)); e.set(status);
        e.get(ptr); e.i32c(DONE); e.i32c(LIVE); e.get(status); e.op(0x45); e.op(0x1B); e.store_i32(8);
        e.get(status); e.op(0x0F);
        e.close();
    }
    task_panic(e); // unknown task type
}

pub(super) fn bodies(p: &TProgram, l: &Layout, checked_wakes: bool) -> Vec<(Sig, Vec<u8>)> {
    let (frame, wake, free) = l.task_globals.expect("task globals");
    let mut out = Vec::with_capacity(runtime_names(checked_wakes).len());
    let make = |locals: &[Type]| Emit {
        l,
        code: locals_decl(locals),
        frames: Vec::new(),
        void_main: false,
        active_iterators: Vec::new(),
        state_ticket_slot: None,
        // Runtime ops never shift; the slot index is past every local.
        shift_slot: 2 + locals.len() as u32,
        shift_used: false,
        state_write_depth: 0,
        uw: None,
        in_recover: false,
        calls: Vec::new(),
        landings: Vec::new(),
    };
    let clear = |e: &mut Emit, ptr: u32| {
        e.get(ptr); e.i64c(0); e.store_i64(16);
        e.get(ptr); e.i64c(0); e.store_i64(24);
        if checked_wakes { e.get(ptr); e.i32c(0); e.store_i32(WAKE_EPOCH_OFFSET); }
        for n in 0..MAX_TASK_SLOTS as u32 {
            e.get(ptr); e.i64c(0); e.store_i64(slot_offset(n as usize));
        }
    };

    // RT_NEW(type: i32) -> i32 frame pointer. Locals 1=ptr, 2=generation.
    let mut e = make(&[Type::Bool, Type::Bool]);
    e.global_get(free); e.op(0x45);
    e.open(0x04, 0x40, Frame::Other);
    // 8-byte align the shared bump allocator, then take a fresh frame.
    e.global_get(1); e.i32c(7); e.op(0x6A); e.i32c(-8); e.op(0x71); e.global_set(1);
    e.i32c(TASK_FRAME_BYTES); e.call(l.helper(H_ALLOC)); e.set(1);
    // Mark an actual fresh allocation. The bit survives close/reuse; state
    // and generation remain separate guards. No scan of prior allocations.
    bitmap_addr(&mut e, 1); bitmap_addr(&mut e, 1); bitmap_load(&mut e);
    bitmap_mask(&mut e, 1); e.op(0x72); bitmap_store(&mut e);
    e.i32c(1); e.set(2);
    e.op(0x05);
    e.global_get(free); e.set(1);
    e.get(1); e.load_i32(8); e.i32c(CLOSED); e.op(0x47);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.load_i32(12); e.set(2);
    e.get(2); e.i32c(-1); e.op(0x46);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close(); // no generation wrap
    e.get(2); e.i32c(1); e.op(0x6A); e.set(2);
    // Do not unlink a closed frame before all reuse admission checks pass.
    // Generation exhaustion remains a terminal admission failure.
    e.get(1); e.load_i32(32); e.global_set(free);
    e.close();
    e.get(1); e.get(0); e.store_i32(0);
    e.get(1); e.i32c(0); e.store_i32(4);
    e.get(1); e.i32c(LIVE); e.store_i32(8);
    e.get(1); e.get(2); e.store_i32(12);
    e.get(1); e.i32c(0); e.store_i32(32);
    clear(&mut e, 1);
    e.get(1);
    e.op(0x0B);
    out.push((Sig(vec![I32], vec![I32]), e.code));

    // RT_CHECK(handle: i64) -> i32 validated frame pointer. 1=ptr, 2=gen.
    let mut e = make(&[Type::Bool, Type::Bool]);
    e.get(0); e.op(0xA7); e.set(1);
    e.get(1); e.i32c(8); e.op(0x49);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.i32c(TASK_HEAP_LIMIT - TASK_FRAME_BYTES); e.op(0x4B);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.i32c(7); e.op(0x71);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.i32c(TASK_FRAME_BYTES); e.op(0x6A); e.global_get(1); e.op(0x4B);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    // Exact allocation-start membership, constant number of instructions.
    // Bounds and alignment above ensure the bitmap byte index is in range.
    bitmap_addr(&mut e, 1); bitmap_load(&mut e);
    bitmap_mask(&mut e, 1); e.op(0x71); e.op(0x45);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(0); e.i64c(32); e.op(0x88); e.op(0xA7); e.set(2);
    e.get(2); e.op(0x45);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.load_i32(12); e.get(2); e.op(0x47);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1);
    e.op(0x0B);
    out.push((Sig(vec![I64], vec![I32]), e.code));

    // RT_HANDLE(ptr: i32) -> i64.
    let mut e = make(&[]);
    e.get(0); e.load_i32(12); e.op(0xAD); e.i64c(32); e.op(0x86);
    e.get(0); e.op(0xAD); e.op(0x84);
    e.op(0x0B);
    out.push((Sig(vec![I32], vec![I64]), e.code));

    // RT_MAIN() -> i64: the root task frame of main.
    let mut e = make(&[]);
    let main_type = p.tasks.iter().position(|t| t.function == p.main).expect("main task");
    e.i32c(main_type as i32); e.call(rt(l, RT_NEW)); e.call(rt(l, RT_HANDLE));
    e.op(0x0B);
    out.push((Sig(vec![], vec![I64]), e.code));

    // Both profiles check the generation and LIVE state before dispatch.
    let mut e = make(&[Type::Bool, Type::Bool]);
    let (ptr, status, params) = if checked_wakes {
        load_live_frame(&mut e, 3);
        // Reject before mutating the frame. Spend the ticket before guest code runs.
        e.get(2); e.i32c(0); e.op(0x48); // lt_s
        e.get(2); e.i32c(i32::MAX); e.op(0x46);
        e.op(0x72); // i32.or
        e.get(3); e.load_i32(WAKE_EPOCH_OFFSET); e.get(2); e.op(0x47);
        e.op(0x72);
        e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
        e.get(3); e.get(2); e.i32c(1); e.op(0x6A); e.store_i32(WAKE_EPOCH_OFFSET);
        (3, 4, vec![I64, I64, I32])
    } else {
        load_live_frame(&mut e, 2);
        (2, 3, vec![I64, I64])
    };
    run_turn(&mut e, p, ptr, status, frame, wake);
    e.op(0x0B);
    out.push((Sig(params, vec![I32]), e.code));

    // RT_REQUEST(handle) -> i64: only LIVE frames can expose a request.
    // RT_CHECK validates the generation, but a closed slot retains its
    // generation until reuse. Reject CLOSED (and DONE/RUNNING) before loading.
    let mut e = make(&[Type::Bool]);
    e.get(0); e.call(rt(l, RT_CHECK)); e.set(1);
    e.get(1); e.load_i32(8); e.i32c(LIVE); e.op(0x47);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.load_i64(24);
    e.op(0x0B);
    out.push((Sig(vec![I64], vec![I64]), e.code));

    // RT_RESULT(handle) -> i64: only a DONE task has a result. 1=ptr.
    let mut e = make(&[Type::Bool]);
    e.get(0); e.call(rt(l, RT_CHECK)); e.set(1);
    e.get(1); e.load_i32(8); e.i32c(DONE); e.op(0x47);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.load_i64(16);
    e.op(0x0B);
    out.push((Sig(vec![I64], vec![I64]), e.code));

    // RT_CLOSE(handle): LIVE/DONE -> CLOSED, cleared and recycled. 1=ptr.
    let mut e = make(&[Type::Bool]);
    e.get(0); e.call(rt(l, RT_CHECK)); e.set(1);
    e.get(1); e.load_i32(8); e.i32c(LIVE); e.op(0x46);
    e.get(1); e.load_i32(8); e.i32c(DONE); e.op(0x46);
    e.op(0x72); e.op(0x45);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    // For the admitted persistent scalar slice, closing a LIVE frame is
    // a trusted cancellation turn after the host has quiesced its callbacks.
    // A never-started frame has no active flags; DONE has already drained.
    for (ty, task) in p.tasks.iter().enumerate() {
        if !has_task_defers(&p.funcs[task.function as usize].body) { continue; }
        e.get(1); e.load_i32(8); e.i32c(LIVE); e.op(0x46);
        e.get(1); e.load_i32(0); e.i32c(ty as i32); e.op(0x46); e.op(0x71);
        e.open(0x04, 0x40, Frame::Other);
        e.get(1); e.i32c(RUNNING); e.store_i32(8);
        e.get(1); e.i32c(CLOSE_CLEANUP_PC); e.store_i32(4);
        e.get(1); e.global_set(frame);
        e.call(l.func(task.function)); e.op(0x1A); // close-only branch returns DONE
        e.close();
    }
    clear(&mut e, 1);
    e.get(1); e.i32c(0); e.store_i32(4);
    e.get(1); e.i32c(CLOSED); e.store_i32(8);
    e.get(1); e.global_get(free); e.store_i32(32);
    e.get(1); e.global_set(free);
    e.op(0x0B);
    out.push((Sig(vec![I64], vec![]), e.code));
    if checked_wakes {
        let mut e = make(&[Type::Bool]);
        load_live_frame(&mut e, 1);
        e.get(1); e.load_i32(WAKE_EPOCH_OFFSET);
        e.op(0x0B);
        out.push((Sig(vec![I64], vec![I32]), e.code));
    }
    out
}
