//! Guest-side task runtime for the `atto.task.v1` ABI (docs/TASK_ABI_V1.md).
//!
//! The guest owns task *frames*; the host OresScheduler owns *scheduling*.
//! A frame is a fixed-size, generation-fenced arena block:
//!
//! ```text
//!   0 i32 task type      4 i32 resume PC      8 i32 state
//!  12 i32 generation    16 i64 result        24 i64 request
//!  32 i32 free link     36 unused padding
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
use crate::check::{task_slot_offset, TASK_FRAME_HEADER_BYTES, TASK_SLOT_BYTES};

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
const LIVE: i32 = 1;
const RUNNING: i32 = 2;
const DONE: i32 = 3;
const CLOSED: i32 = 5;
// Internal close-only PC; no normal step graph can reach it.
const CLOSE_CLEANUP_PC: i32 = -1;
/// Back-edge budget per turn before a task cooperates (status 6).
const FUEL_PER_TURN: i32 = 4096;
/// Number of runtime functions appended by [`bodies`].
pub(super) const TASK_RUNTIME_FUNCS: u32 = 8;
pub(super) const RT_NEW: u32 = 0;
pub(super) const RT_CHECK: u32 = 1;
pub(super) const RT_HANDLE: u32 = 2;
pub(super) const RT_MAIN: u32 = 3;
pub(super) const RT_RESUME: u32 = 4;
pub(super) const RT_REQUEST: u32 = 5;
pub(super) const RT_RESULT: u32 = 6;
pub(super) const RT_CLOSE: u32 = 7;
pub(super) const RUNTIME_NAMES: [&str; 8] = [
    "atto.task_new", "atto.task_check", "atto.task_handle", "atto_task_main",
    "atto_task_resume", "atto_task_request", "atto_task_result", "atto_task_close",
];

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

/// Scratch locals of a resume body, after params, locals and ticket.
pub(super) struct ResumeLocals { pub fp: u32, pub pc: u32, pub fuel: u32, pub child: u32, pub args: u32 }

pub(super) fn max_child_args(task: &TTask) -> usize {
    task.steps.iter().filter_map(|s| match s {
        TTaskStep::Suspend(TSuspend::Call { args, .. } | TSuspend::Spawn { args, .. }) => Some(args.len()),
        _ => None,
    }).max().unwrap_or(0)
}

/// Persistent frame slots of a task type: every parameter and declared local
/// has one slot. Slot offsets stay `40 + 8*i` for all types.
fn task_slots(p: &TProgram, task: &TTask) -> u32 {
    let f = &p.funcs[task.function as usize];
    (f.params.len() + f.locals.len()) as u32
}

fn class_frame_bytes(slots: u32) -> i32 {
    (TASK_FRAME_HEADER_BYTES + TASK_SLOT_BYTES * slots) as i32
}

/// Deduplicated task frame size classes, keyed by exact slot count. The first
/// value maps each task type to its class; the second is each class's slots.
pub(super) fn task_classes(p: &TProgram) -> (Vec<u32>, Vec<u32>) {
    let mut classes: Vec<u32> = Vec::new();
    let class_of = p.tasks.iter().map(|task| {
        let slots = task_slots(p, task);
        match classes.iter().position(|&c| c == slots) {
            Some(index) => index as u32,
            None => {
                classes.push(slots);
                (classes.len() - 1) as u32
            }
        }
    }).collect();
    (class_of, classes)
}

pub(super) fn task_class_count(p: &TProgram) -> u32 {
    task_classes(p).1.len() as u32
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
pub(super) fn bodies(p: &TProgram, l: &Layout) -> Vec<(Sig, Vec<u8>)> {
    let (frame, wake, free_base) = l.task_globals.expect("task globals");
    let (class_of, class_slots) = task_classes(p);
    let classes = class_slots.len();
    assert_eq!(l.task_free_count as usize, classes);
    let class_bytes: Vec<i32> = class_slots.iter()
        .map(|&slots| class_frame_bytes(slots))
        .collect();
    let mut out = Vec::with_capacity(TASK_RUNTIME_FUNCS as usize);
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
    // RT_NEW(type: i32) -> i32 frame pointer.
    // Locals 1=ptr, 2=generation, 3=class, 4=head/size.
    let mut e = make(&[Type::Bool, Type::Bool, Type::Bool, Type::Bool]);
    // class = class_of[type]
    e.i32c(-1); e.set(3);
    for (ty, &class) in class_of.iter().enumerate() {
        e.get(0); e.i32c(ty as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.i32c(class as i32); e.set(3);
        e.close();
    }
    e.get(3); e.i32c(0); e.op(0x48); // unknown class
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    // head = free[class]
    e.i32c(0); e.set(4);
    for class in 0..classes {
        e.get(3); e.i32c(class as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.global_get(free_base + class as u32); e.set(4);
        e.close();
    }
    e.get(4); e.op(0x45);
    e.open(0x04, 0x40, Frame::Other);
    // 8-byte align the shared bump allocator, then take a fresh frame.
    e.global_get(1); e.i32c(7); e.op(0x6A); e.i32c(-8); e.op(0x71); e.global_set(1);
    // Allocate exactly this class's byte size.
    e.i32c(class_bytes[0]); e.set(4);
    for class in 0..classes {
        e.get(3); e.i32c(class as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.i32c(class_bytes[class]); e.set(4);
        e.close();
    }
    e.get(4); e.call(l.helper(H_ALLOC)); e.set(1);
    // Mark an actual fresh allocation. The bit survives close/reuse; state
    // and generation remain separate guards. No scan of prior allocations.
    bitmap_addr(&mut e, 1); bitmap_addr(&mut e, 1); bitmap_load(&mut e);
    bitmap_mask(&mut e, 1); e.op(0x72); bitmap_store(&mut e);
    e.i32c(1); e.set(2);
    e.op(0x05); // reuse a CLOSED frame from this class's free list
    e.get(4); e.set(1);
    e.get(1); e.load_i32(8); e.i32c(CLOSED); e.op(0x47);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.load_i32(12); e.set(2);
    e.get(2); e.i32c(-1); e.op(0x46);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close(); // no generation wrap
    e.get(2); e.i32c(1); e.op(0x6A); e.set(2);
    // Do not unlink a closed frame before all reuse admission checks pass.
    // Generation exhaustion remains a terminal admission failure.
    e.get(1); e.load_i32(32); e.set(4);
    for class in 0..classes {
        e.get(3); e.i32c(class as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.get(4); e.global_set(free_base + class as u32);
        e.close();
    }
    e.close();
    e.get(1); e.get(0); e.store_i32(0);
    e.get(1); e.i32c(0); e.store_i32(4);
    e.get(1); e.i32c(LIVE); e.store_i32(8);
    e.get(1); e.get(2); e.store_i32(12);
    e.get(1); e.i32c(0); e.store_i32(32);
    e.get(1); e.i64c(0); e.store_i64(16);
    e.get(1); e.i64c(0); e.store_i64(24);
    // Clear exactly this class's persistent slots on create and reuse.
    for class in 0..classes {
        e.get(3); e.i32c(class as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        for n in 0..class_slots[class] {
            e.get(1); e.i64c(0); e.store_i64(slot_offset(n as usize));
        }
        e.close();
    }
    e.get(1);
    e.op(0x0B);
    out.push((Sig(vec![I32], vec![I32]), e.code));

    // RT_CHECK(handle: i64) -> i32 validated frame pointer.
    // Locals 1=ptr, 2=generation, 3=this frame's class byte size.
    let mut e = make(&[Type::Bool, Type::Bool, Type::Bool]);
    e.get(0); e.op(0xA7); e.set(1);
    e.get(1); e.i32c(8); e.op(0x49);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.i32c(7); e.op(0x71);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    // The fixed header must lie in a completed allocation before the type
    // word can be read to derive the class size.
    e.get(1); e.i32c(TASK_FRAME_HEADER_BYTES as i32); e.op(0x6A);
    e.global_get(1); e.op(0x4B);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    // size = class_bytes[class_of[type]]; 0 means an unknown type.
    e.i32c(0); e.set(3);
    for (ty, &class) in class_of.iter().enumerate() {
        e.get(1); e.load_i32(0); e.i32c(ty as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.i32c(class_bytes[class as usize]); e.set(3);
        e.close();
    }
    e.get(3); e.op(0x45);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    // The whole frame of its own class must be a completed allocation.
    e.get(1); e.get(3); e.op(0x6A); e.global_get(1); e.op(0x4B);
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

    // RT_RESUME(handle: i64, wake: i64) -> i32 status. 2=ptr, 3=status.
    let mut e = make(&[Type::Bool, Type::Bool]);
    e.get(0); e.call(rt(l, RT_CHECK)); e.set(2);
    e.get(2); e.load_i32(8); e.i32c(LIVE); e.op(0x47);
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(2); e.i32c(RUNNING); e.store_i32(8);
    e.get(2); e.global_set(frame);
    e.get(1); e.global_set(wake);
    for (ty, task) in p.tasks.iter().enumerate() {
        e.get(2); e.load_i32(0); e.i32c(ty as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.call(l.func(task.function)); e.set(3);
        e.get(2); e.i32c(DONE); e.i32c(LIVE); e.get(3); e.op(0x45); e.op(0x1B); e.store_i32(8);
        e.get(3); e.op(0x0F);
        e.close();
    }
    task_panic(&mut e); // unknown task type
    e.op(0x0B);
    out.push((Sig(vec![I64, I64], vec![I32]), e.code));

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

    // RT_CLOSE(handle): LIVE/DONE -> CLOSED, cleared and recycled.
    // Local 1=ptr, 2=class.
    let mut e = make(&[Type::Bool, Type::Bool]);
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
    // Derive this frame's class from its type word, scrub exactly that
    // class's slots, then push onto the matching per-class free list.
    e.i32c(-1); e.set(2);
    for (ty, &class) in class_of.iter().enumerate() {
        e.get(1); e.load_i32(0); e.i32c(ty as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        e.i32c(class as i32); e.set(2);
        e.close();
    }
    e.get(2); e.i32c(0); e.op(0x48); // unknown class
    e.open(0x04, 0x40, Frame::Other); task_panic(&mut e); e.close();
    e.get(1); e.i64c(0); e.store_i64(16);
    e.get(1); e.i64c(0); e.store_i64(24);
    for class in 0..classes {
        e.get(2); e.i32c(class as i32); e.op(0x46);
        e.open(0x04, 0x40, Frame::Other);
        for n in 0..class_slots[class] {
            e.get(1); e.i64c(0); e.store_i64(slot_offset(n as usize));
        }
        e.get(1); e.i32c(0); e.store_i32(4);
        e.get(1); e.i32c(CLOSED); e.store_i32(8);
        e.get(1); e.global_get(free_base + class as u32); e.store_i32(32);
        e.get(1); e.global_set(free_base + class as u32);
        e.close();
    }
    e.op(0x0B);
    out.push((Sig(vec![I64], vec![]), e.code));
    out
}
