//! Typed IR -> WebAssembly binary (core spec 1.0 plus mutable-global export).
//!
//! Guest contract `atto.browser.guest.v2` (v1 plus classes and actors):
//! * export `main: () -> i64` (a void `main` returns 0)
//! * export `panic_code: mut i32`, set before a language-level panic traps:
//!   1 = integer overflow; 2 = checked quantity division by zero;
//!   3 = object heap exhausted; 4 = invalid generator handle/state;
//!   5 = generator per-pull dispatch budget exhausted;
//!   6 = logical stack exhausted: a recursive call exceeded [`MAX_CALL_DEPTH`]
//! * export `memory` when strings, classes, or actors exist;
//!   actor-only modules receive one private 64 KiB page per instance;
//!   with classes it is a fixed, non-growable [`HEAP_PAGES`]-page memory
//! * imports, only those used, from module `atto`:
//!   `print_i64(i64)`, `print_bool(i32)`, `print_str(i32 offset, i32 len)`,
//!   `print_newline()`, `actor_spawn(i32 type) -> i32 ref`,
//!   `actor_send(i32 ref, i64 value)`, `actor_send_bytes(i32 ref, i64 bytes)`
//!   for mail that is text or a record (docs/BYTE_MAIL_V1.md)
//! * with actors, also export `actor_init(i32 type)` and
//!   `actor_receive(i32 type, i64 value, i64 sequence)`, plus a custom section
//!   `atto.actors` listing actor type names by type index. The host runs each
//!   spawned actor in its own Wasm instance, calls `actor_init` once,
//!   then `actor_receive` per message in
//!   FIFO order. Actor state lives in that instance's globals.
//!   Memory that a receive allocated is zeroed and reused after it returns.
//!
//! * with a `susp fnc main`, the task ABI `atto.task.v1` replaces `main`:
//!   exports `atto_task_main/resume/request/result/close` and a custom
//!   section `atto.task.v1`; panic code 7 = invalid task handle/state
//!   (docs/TASK_ABI_V1.md)
//!
//! Output is a pure function of the source: no hash-map iteration, clocks or
//! randomness, so identical input yields byte-identical modules on every host.

use crate::ast::{ActorKind, BinOp, Type};
use crate::check::{ArithErrors, Builtin, Import, PrintPiece, StrOp, TExpr, TGenArg, TGenStep, TProgram, TStmt, TE};

mod byte_mail;
mod generator_runtime;
mod state_records;
mod task_runtime;
mod mixed_numeric;
pub use task_runtime::PANIC_TASK;

pub const MAX_OUTPUT: usize = 1 << 20;
pub const PANIC_OVERFLOW: i32 = 1;
/// Checked quantity division by zero; ordinary scalar division is still separate.
pub const PANIC_DIV_ZERO: i32 = 2;
pub const PANIC_HEAP: i32 = 3;
pub const PANIC_GENERATOR: i32 = 4;
/// Non-yielding generator exceeded its bounded per-pull dispatch budget.
pub const PANIC_GENERATOR_BUDGET: i32 = 5;
/// Logical stack exhausted (spec chapter 25): a call inside a recursive call
/// cycle would exceed [`MAX_CALL_DEPTH`] live guest frames.
pub const PANIC_STACK: i32 = 6;
/// Checked refinement predicate violation in the verified quantity profile.
pub const PANIC_REFINEMENT: i32 = 7;
/// Checked shift distance outside 0..63; terminal guest panic, not a masked shift.
pub const PANIC_SHIFT_DISTANCE: i32 = 8;
/// Terminal ADT expectation failure; distinct from refinement and shift panics.
pub const PANIC_EXPECT: i32 = 9;
/// An array index outside the array: a contained trap, not a throw.
pub const PANIC_INDEX: i32 = crate::sequence_index_guest::INDEX_PANIC;
/// Live recursive guest frames per receive invocation (or `main`). Same
/// default quota as the Java backend, so a program overflows at the same
/// source depth in every browser instead of at each engine's native limit.
pub const MAX_CALL_DEPTH: i32 = 1024;
/// Fixed memory size, in 64 KiB pages, of a module that allocates objects.
pub const HEAP_PAGES: u32 = 16;
/// The next free byte, in a module that allocates.
const HEAP_GLOBAL: u32 = 1;

const I32: u8 = 0x7F;
const I64: u8 = 0x7E;
const F64: u8 = 0x7C;

pub(crate) fn uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

pub(crate) fn sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
            break;
        }
    }
}

pub(crate) fn name(out: &mut Vec<u8>, s: &str) {
    uleb(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

pub(crate) fn section(out: &mut Vec<u8>, id: u8, body: Vec<u8>) {
    out.push(id);
    uleb(out, body.len() as u64);
    out.extend(body);
}

fn vt(t: Type) -> Option<u8> {
    match t {
        Type::Int | Type::Error => Some(I64),
        Type::Bool => Some(I32),
        Type::Void => None,
        Type::Float => Some(F64),
        Type::Str => Some(I64),
        Type::Class(_) | Type::Array(_) | Type::Enum(_) | Type::Data(_) | Type::ActorRef(_) | Type::OptionInt | Type::OptionStr | Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) | Type::ResultScalar(..) | Type::OptionResultIntStr => Some(I32),
        Type::GeneratorInt | Type::FutureInt => Some(I64),
        Type::Named(_) | Type::NamedRef(_) | Type::Callable(_) | Type::GenericResult(_) | Type::EnumOf(_) => unreachable!("types are resolved or rejected by the checker"),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Sig(pub(crate) Vec<u8>, pub(crate) Vec<u8>);

struct Types(Vec<Sig>);
impl Types {
    fn idx(&mut self, s: Sig) -> u32 {
        if let Some(i) = self.0.iter().position(|x| *x == s) {
            return i as u32;
        }
        self.0.push(s);
        (self.0.len() - 1) as u32
    }
}

// helper function order, placed right after imports
const H_ADD: u32 = 0;
const H_SUB: u32 = 1;
const H_MUL: u32 = 2;
const H_NEG: u32 = 3;
/// present only when the program has classes
const H_ALLOC: u32 = 4;
// string helpers, present only when the program has string values; they
// follow H_ALLOC (or H_NEG) at `Layout::str_base + offset`
const S_BYTES_EQ: u32 = 0;
const S_EQ: u32 = 1;
const S_STARTS: u32 = 2;
const S_ENDS: u32 = 3;
const S_CONTAINS: u32 = 4;
const S_TRIM: u32 = 5;
const S_CONCAT: u32 = 6;
const S_CMP: u32 = 7;
const STRING_HELPERS: u32 = 8;

struct Layout {
    imports: Vec<Import>,
    class_getters: Vec<Option<(Type, Type, u32)>>,
    helpers: u32,
    named_remainder: Option<u32>,
    named_division: Option<u32>,
    quantity_div: Option<u32>,
    refinement_check: Option<u32>,
    // Appended on demand after every existing source/runtime/coverage function.
    mixed_base: u32,
    mixed_used: std::cell::Cell<bool>,
    /// Index of the first function of `state_records`.
    state_records_base: u32,
    /// Index of the first function of `byte_mail`, and its send functions by type.
    byte_mail_base: u32,
    mail_sends: std::collections::BTreeMap<u32, u32>,
    /// Where allocations must end.
    heap_limit: i32,
    /// helper index of `S_BYTES_EQ`
    str_base: u32,
    /// global index of actor-state global 0
    state_base: u32,
    coverage_rank: Option<(u32, Vec<u32>)>,
    /// First per-class free-list global; class `c` uses `base + c`.
    gen_free_base: Option<u32>,
    /// Number of generator frame size classes (0 when there are no generators).
    gen_free_count: u32,
    /// Function index within source funcs+runtime helpers: first appended
    /// generator operation is new(); then checked_ptr, next, close.
    gen_first_func: u32,
    /// Guest-global active-catch counter for two-phase recover dispatch.
    catch_depth: Option<u32>,
    /// Module-private escalated-failure tag (index 1) exists.
    raise_tag: bool,
    /// Module-private panic tag index; present only with panic cleanup.
    panic_tag: Option<u32>,
    /// (current frame i32, wake value i64, first per-class free list i32) globals.
    task_globals: Option<(u32, u32, u32)>,
    /// Number of task frame size classes (0 when there are no tasks).
    task_free_count: u32,
    /// Function index (in source-func space) of the first task runtime op.
    task_first_func: u32,
}
impl Layout {
    fn global_index(&self, g: u32) -> u32 {
        let mapped = self.coverage_rank.as_ref().and_then(|(base, ranks)| {
            g.checked_sub(*base).and_then(|i| ranks.get(i as usize)).map(|rank| *base + *rank)
        }).unwrap_or(g);
        self.state_base + mapped
    }
    fn import(&self, i: Import) -> u32 {
        self.imports.iter().position(|x| *x == i).expect("import registered by checker") as u32
    }
    fn helper(&self, h: u32) -> u32 {
        debug_assert!(h < self.helpers);
        self.imports.len() as u32 + h
    }
    fn func(&self, f: u32) -> u32 {
        self.imports.len() as u32 + self.helpers + f
    }
    fn str_helper(&self, s: u32) -> u32 {
        self.helper(self.str_base + s)
    }
}

/// Load (`store = false`) or store a field slot of type `t` at `offset`.
fn field_op(code: &mut Vec<u8>, t: Type, offset: u32, store: bool) {
    let (op, align) = match (t, store) {
        (Type::Int | Type::Str | Type::Error, false) => (0x29, 3),
        (Type::Int | Type::Str | Type::Error, true) => (0x37, 3),
        (Type::Float, false) => (0x2B, 3),
        (Type::Float, true) => (0x39, 3),
        (_, false) => (0x28, 2),
        (_, true) => (0x36, 2),
    };
    code.push(op);
    code.push(align);
    uleb(code, offset as u64);
}

#[derive(Clone, Copy, PartialEq)]
enum Frame {
    Break,
    Top,
    Continue,
    Other,
    /// Normal function exit that still runs registered defers.
    Ret,
    /// Function exit after defers already ran (recovered result).
    Done,
    /// Landing block before a `finally` body on a pending return.
    FinallyExit,
    /// Terminal `c.next()` target: the next older recovery callback.
    RecoverNext,
    /// Resume-PC dispatch loop of a task state machine.
    Task,
}

struct Emit<'a> {
    l: &'a Layout,
    code: Vec<u8>,
    frames: Vec<Frame>,
    /// `Some(..)` when compiling a void `main` export: plain `return` must
    /// still produce the exported i64 status 0.
    void_main: bool,
    /// Owned generator handles active in nested for-in loops. Function-level
    /// returns close these in reverse order before exiting.
    active_iterators: Vec<u32>,
    /// Scratch i64 local for an opaque host-issued admission ticket.
    state_ticket_slot: Option<u32>,
    // Reserved only when a shift is emitted; no extra locals for unaffected functions.
    shift_slot: u32,
    shift_used: bool,
    state_write_depth: u32,
    /// Unwind slots of a try/defer/recover function: (ret, saved, msg, kind, pending).
    uw: Option<(Option<u32>, u32, u32, u32, u32)>,
    /// Emitting a recovery callback body: `return` exits after defers ran.
    in_recover: bool,
    /// Byte ranges `[start, end)` of user calls and their callee, for the
    /// post-pass that bounds recursive calls with the call-depth quota.
    calls: Vec<(usize, usize, u32)>,
    /// Byte offsets right after each catch / catch_all opcode (landing pads).
    landings: Vec<usize>,
}

impl Emit<'_> {
    fn op(&mut self, b: u8) {
        self.code.push(b);
    }
    fn i64c(&mut self, v: i64) {
        self.op(0x42);
        sleb(&mut self.code, v);
    }
    fn i32c(&mut self, v: i32) {
        self.op(0x41);
        sleb(&mut self.code, v as i64);
    }
    /// Mark an exception landing pad (just after `catch tag` / `catch_all`).
    fn landing(&mut self) {
        self.landings.push(self.code.len());
    }
    fn call(&mut self, idx: u32) {
        self.op(0x10);
        uleb(&mut self.code, idx as u64);
    }
    fn br_to(&mut self, f: Frame) {
        let at = self.frames.iter().rposition(|x| *x == f).expect("loop frame");
        self.op(0x0C);
        uleb(&mut self.code, (self.frames.len() - 1 - at) as u64);
    }
    fn open(&mut self, opcode: u8, blocktype: u8, f: Frame) {
        self.op(opcode);
        self.op(blocktype);
        self.frames.push(f);
    }
    fn close(&mut self) {
        self.op(0x0B);
        self.frames.pop();
    }

    fn get(&mut self, slot: u32) {
        self.op(0x20);
        uleb(&mut self.code, slot as u64);
    }
    fn set(&mut self, slot: u32) {
        self.op(0x21);
        uleb(&mut self.code, slot as u64);
    }
    /// A field of the array in local `array`, as an i32.
    fn array_field(&mut self, array: u32, offset: u32) {
        self.get(array);
        field_op(&mut self.code, Type::Int, offset, false);
        self.op(0xA7); // i32.wrap_i64
    }
    fn global_get(&mut self, slot: u32) {
        self.op(0x23);
        uleb(&mut self.code, slot as u64);
    }
    fn global_set(&mut self, slot: u32) {
        self.op(0x24);
        uleb(&mut self.code, slot as u64);
    }
    fn load_i32(&mut self, offset: u32) {
        self.op(0x28);
        uleb(&mut self.code, 2);
        uleb(&mut self.code, offset as u64);
    }
    fn store_i32(&mut self, offset: u32) {
        self.op(0x36);
        uleb(&mut self.code, 2);
        uleb(&mut self.code, offset as u64);
    }
    fn load_i64(&mut self, offset: u32) {
        self.op(0x29);
        uleb(&mut self.code, 3);
        uleb(&mut self.code, offset as u64);
    }
    fn store_i64(&mut self, offset: u32) {
        self.op(0x37);
        uleb(&mut self.code, 3);
        uleb(&mut self.code, offset as u64);
    }
    fn invalid_gen(&mut self) {
        panic(&mut self.code, PANIC_GENERATOR);
    }

    fn depth_save(&mut self, slot: u32) {
        if let Some(g) = self.l.catch_depth {
            self.global_get(g);
            self.set(slot);
        }
    }
    fn depth_restore(&mut self, slot: u32) {
        if let Some(g) = self.l.catch_depth {
            self.get(slot);
            self.global_set(g);
        }
    }
    fn depth_add(&mut self, delta: i32) {
        if let Some(g) = self.l.catch_depth {
            self.global_get(g);
            self.i32c(delta);
            self.op(0x6A); // i32.add
            self.global_set(g);
        }
    }

    /// Leave the function after the return value was stored: a recovered
    /// result skips defers (they already ran); otherwise run the innermost
    /// pending `finally`, or the function's defers.
    fn return_path(&mut self) {
        if self.in_recover {
            self.br_to(Frame::Done);
        } else if self.frames.contains(&Frame::FinallyExit) {
            self.i32c(1);
            self.set(self.uw.expect("unwind slots").4);
            self.br_to(Frame::FinallyExit);
        } else {
            self.br_to(Frame::Ret);
        }
    }

    /// try / catch (Error) / finally on legacy Wasm EH.
    ///
    /// The catch matches only private tag 0 (ordinary throw). `finally`
    /// runs once on fallthrough, on a pending return (via FinallyExit),
    /// and on any escaping exception (catch_all + rethrow, preserving the
    /// original tag and payload). Engine traps are never Wasm exceptions.
    fn try_stmt(&mut self, saved: u32, body: &[TStmt], catch: Option<&[TStmt]>, finally: Option<&[TStmt]>) {
        self.depth_save(saved);
        if finally.is_some() {
            self.open(0x02, 0x40, Frame::FinallyExit);
            self.open(0x06, 0x40, Frame::Other);
        }
        if let Some(handler) = catch {
            self.depth_add(1); // an active catch outranks every callee recover
            self.open(0x06, 0x40, Frame::Other);
            self.stmts(body);
            self.op(0x07); // catch private ordinary-throw tag 0
            uleb(&mut self.code, 0);
            self.landing();
            // Save tag payload for the handler's lexical snapshot prologue.
            self.set(self.uw.expect("try needs unwind slots").2);
            self.depth_restore(saved);
            self.stmts(handler);
            // Forward-port #275: a non-ordinary guest tag bypasses this
            // handler, but must not leave its caller-catch registration live.
            // A surrounding finally already restores the saved depth.
            if finally.is_none() && self.l.catch_depth.is_some() {
                self.op(0x19); // catch_all
                self.landing();
                self.depth_restore(saved);
                self.op(0x09); // rethrow the original tag/payload
                uleb(&mut self.code, 0);
            }
            self.close();
            self.depth_restore(saved);
        } else {
            self.stmts(body);
        }
        if let Some(cleanup) = finally {
            self.op(0x19); // catch_all: raise, uncaught throw or rethrown failure
            self.landing();
            self.depth_restore(saved);
            if let Some(tag) = self.l.panic_tag {
                // Run the cleanup once. Only a second failure needs to
                // distinguish an existing panic from a throw or raise.
                self.open(0x06, 0x40, Frame::Other);
                self.cleanup_stmts(cleanup);
                self.op(0x07);
                uleb(&mut self.code, tag as u64);
                self.landing();
                self.op(0x1a); // payload remains available to rethrow
                self.open(0x06, 0x40, Frame::Other);
                self.op(0x09);
                uleb(&mut self.code, 2); // original exception in outer catch_all
                self.op(0x07);
                uleb(&mut self.code, tag as u64);
                self.landing();
                self.op(0x09);
                uleb(&mut self.code, 0); // original panic has priority
                self.op(0x19);
                self.landing();
                self.op(0x09);
                uleb(&mut self.code, 1); // cleanup panic outranks throw/raise
                self.close();
                self.close();
            } else {
                self.cleanup_stmts(cleanup);
            }
            self.op(0x09); // rethrow the caught exception unchanged
            uleb(&mut self.code, 0);
            self.close(); // end try
            self.close(); // end FinallyExit
            self.depth_restore(saved);
            self.cleanup_stmts(cleanup);
            let pending = self.uw.expect("unwind slots").4;
            self.get(pending);
            self.open(0x04, 0x40, Frame::Other);
            self.return_path();
            self.close();
        }
    }

    // Consume the frame-local activation before entering guest cleanup code.
    // Both normal/exceptional defer paths and recovery delegation use this gate.
    // Capture slots remain live until the owning synchronous frame exits.
    fn open_active_cleanup(&mut self, flag: u32) {
        self.get(flag);
        self.open(0x04, 0x40, Frame::Other);
        self.i32c(0);
        self.set(flag);
    }

    /// A `defer`, `finally` or `recover` body. Arithmetic that fails in it and
    /// escapes becomes a panic before any enclosing handler is searched
    /// (atto-spec defer-recover-unwind-v1, extended callback target). Explicit
    /// throws and raises cannot escape: admission rejects them.
    fn cleanup_stmts(&mut self, body: &[TStmt]) {
        let can_fail = crate::check::stmt_exists(body, &|s| matches!(s, TStmt::ForIn { .. }))
            || crate::check::any_in_stmts(body, &|e|
                crate::check::may_fail_arithmetic(e) || matches!(e.e, TExpr::Call(..)));
        let Some(fault) = ARITH_FAULT.with(|t| t.get()).filter(|_| can_fail) else {
            return self.stmts(body);
        };
        // Handlers outside the boundary must not suppress a callee's recover.
        let depth = self.l.catch_depth.filter(|_| !self.in_recover);
        if let Some(g) = depth {
            self.global_get(g); // saved on the operand stack
            self.i32c(0);
            self.global_set(g);
        }
        self.open(0x06, 0x40, Frame::Other);
        self.stmts(body);
        self.op(0x07);
        uleb(&mut self.code, 0);
        self.landing();
        fault.code_of_payload(&mut self.code);
        self.op(0xA7);
        self.global_set(0);
        if let Some(tag) = self.l.panic_tag {
            self.global_get(0);
            self.op(0xAD);
            self.op(0x08);
            uleb(&mut self.code, tag as u64);
        } else {
            self.op(0x00);
        }
        self.close();
        if let Some(g) = depth { self.global_set(g); }
    }

    fn run_defers(&mut self, defers: &[(u32, &[TStmt])]) {
        let (_, _, msg, kind, _) = self.uw.expect("unwind slots");
        for (flag, body) in defers.iter().rev() {
            self.open_active_cleanup(*flag);
            if let Some(tag) = self.l.panic_tag {
                // A panicking cleanup must not skip older active defers.
                self.open(0x06, 0x40, Frame::Other);
                self.cleanup_stmts(body);
                self.op(0x07);
                uleb(&mut self.code, tag as u64);
                self.landing();
                // Stack: new payload, previous payload, kind != panic.
                // A panic outranks a throw/raise. Keep the first panic.
                self.get(msg);
                self.get(kind);
                self.i32c(2);
                self.op(0x47);
                self.op(0x1b); // select
                self.set(msg);
                self.i32c(2);
                self.set(kind);
                self.close();
            } else {
                self.cleanup_stmts(body);
            }
            self.close();
        }
        // Covers a pending body panic and a panic during normal return.
        if let Some(tag) = self.l.panic_tag {
            self.get(kind);
            self.i32c(2);
            self.op(0x46);
            self.open(0x04, 0x40, Frame::Other);
            self.get(msg);
            self.op(0x08);
            uleb(&mut self.code, tag as u64);
            self.close();
        }
    }

    /// Function body with compiler-owned unwind metadata
    /// (atto-spec language/defer-recover-unwind-v1.md):
    ///
    /// ```text
    /// block $done
    ///   block $ret
    ///     try                       ;; only with defers or recovers
    ///       body                    ;; return => ret := v; br $ret (or finally)
    ///     catch 0 | catch 1         ;; msg/kind := pending failure
    ///     end
    ///     restore depth; defers LIFO
    ///     throw && active outer catch => rethrow (caller catch has priority)
    ///     recovers LIFO             ;; return => br $done, c.next() => next
    ///     rethrow original failure
    ///   end
    ///   restore depth; defers LIFO
    /// end
    /// ```
    fn unwind_body(&mut self, body: &[TStmt], is_void_main: bool, ret: Type) {
        let (ret_slot, saved, msg, kind, _) = self.uw.expect("unwind slots");
        let defers: Vec<(u32, &[TStmt])> = body.iter().filter_map(|s| match s {
            TStmt::Defer { flag, body, .. } => Some((*flag, body.as_slice())),
            _ => None,
        }).collect();
        let recovers: Vec<(u32, &[TStmt])> = body.iter().filter_map(|s| match s {
            TStmt::Recover { flag, body, .. } => Some((*flag, body.as_slice())),
            _ => None,
        }).collect();
        let boundary = !defers.is_empty() || !recovers.is_empty();
        self.depth_save(saved);
        self.open(0x02, 0x40, Frame::Done);
        self.open(0x02, 0x40, Frame::Ret);
        if boundary {
            self.open(0x06, 0x40, Frame::Other);
        }
        self.stmts(body);
        if ret == Type::Void {
            self.br_to(Frame::Ret);
        } else {
            self.op(0x00); // definite-return analysis proved every path returns
        }
        if boundary {
            self.op(0x07);
            uleb(&mut self.code, 0);
            self.landing();
            self.set(msg);
            self.i32c(0);
            self.set(kind);
            if self.l.raise_tag {
                self.op(0x07);
                uleb(&mut self.code, 1);
                self.landing();
                self.set(msg);
                self.i32c(1);
                self.set(kind);
            }
            if let Some(tag) = self.l.panic_tag {
                // Panic: cleanup runs, recovery never does (spec ch.07).
                self.op(0x07);
                uleb(&mut self.code, tag as u64);
                self.landing();
                self.set(msg);
                self.i32c(2);
                self.set(kind);
            }
            self.close();
            self.depth_restore(saved);
            self.run_defers(&defers);
            if !recovers.is_empty() {
                let g = self.l.catch_depth.expect("recover implies a catch-depth global");
                // Phase one: an ordinary throw with any active outer catch
                // or trap is NOT ours; the caller's handler wins.
                self.get(kind);
                self.op(0x45); // i32.eqz: ordinary throw
                self.global_get(g);
                self.i32c(0);
                self.op(0x4A); // i32.gt_s
                self.op(0x71); // i32.and
                self.open(0x04, 0x40, Frame::Other);
                self.get(msg);
                self.op(0x08);
                uleb(&mut self.code, 0);
                self.close();
                // Phase two: newest registered callback first.
                for (flag, handler) in recovers.iter().rev() {
                    self.open_active_cleanup(*flag);
                    self.open(0x02, 0x40, Frame::RecoverNext);
                    self.in_recover = true;
                    self.cleanup_stmts(handler);
                    self.in_recover = false;
                    self.close();
                    self.close();
                }
            }
            if self.l.raise_tag {
                self.get(kind);
                self.open(0x04, 0x40, Frame::Other);
                self.get(msg);
                self.op(0x08);
                uleb(&mut self.code, 1);
                self.close();
            }
            self.get(msg);
            self.op(0x08);
            uleb(&mut self.code, 0);
        }
        self.close(); // end $ret
        self.depth_restore(saved);
        self.run_defers(&defers);
        self.close(); // end $done
        if is_void_main {
            self.i64c(0);
        } else if let Some(slot) = ret_slot {
            self.get(slot);
        }
    }

    fn stmts(&mut self, s: &[TStmt]) {
        for st in s {
            self.stmt(st);
        }
    }

    fn stmt(&mut self, s: &TStmt) {
        match s {
            TStmt::Suspend { .. } => unreachable!("task planner splits suspensions into steps"),
            TStmt::Set(slot, v) => {
                self.expr(v);
                self.op(0x21);
                uleb(&mut self.code, *slot as u64);
            }
            TStmt::CollectionStore { array, offset, value } => {
                // Checked collection admission supplies a proven 8-byte
                // cell offset. The length header stays i64; elements use
                // their actual verified scalar type (never reinterpret f64).
                assert!(matches!(value.ty, Type::Int | Type::Float));
                self.expr(array);
                self.expr(value);
                field_op(&mut self.code, value.ty, *offset, true);
            }
            TStmt::FieldSet { obj, offset, ty, value } => {
                self.expr(obj);
                self.expr(value);
                field_op(&mut self.code, *ty, *offset, true);
            }
            TStmt::StateFieldWrite { obj, offset, ty, value } => {
                assert!(self.state_write_depth > 0,
                    "state field write missing typed exclusive scope");
                self.expr(obj);
                self.expr(value);
                field_op(&mut self.code, *ty, *offset, true);
            }
            TStmt::StateCriticalWrite(body) => {
                // Synchronous, never-park: the host authenticates this
                // container/continuation and either grants immediately or
                // fails closed. Yield/throw/defer in this lexical scope are
                // rejected by the frontend's restricted state profile.
                let slot = self.state_ticket_slot.expect("protected state uses a ticket local");
                debug_assert_eq!(self.state_write_depth, 0);
                self.get(0); // typed receiver: protected state self
                self.i32c(1); // write mode
                self.call(self.l.import(Import::StateEnter));
                self.set(slot);
                self.state_write_depth += 1;
                if ARITH_FAULT.with(|t| t.get()).is_some() {
                    // Failed arithmetic may be handled outside this scope, so
                    // the guard is released before the error leaves it.
                    self.open(0x06, 0x40, Frame::Other);
                    self.stmts(body);
                    self.op(0x19);
                    self.landing();
                    self.get(slot);
                    self.call(self.l.import(Import::StateLeave));
                    self.op(0x09);
                    uleb(&mut self.code, 0);
                    self.close();
                } else {
                    self.stmts(body);
                }
                self.state_write_depth -= 1;
                self.get(slot);
                self.call(self.l.import(Import::StateLeave));
            }
            TStmt::StateRegister(obj) => {
                self.expr(obj);
                self.call(self.l.import(Import::StateRegister));
            },
            TStmt::GlobalSet(g, v) => {
                self.expr(v);
                self.op(0x24);
                uleb(&mut self.code, self.l.global_index(*g) as u64);
            }
            TStmt::Expr(v) => {
                self.expr(v);
                if v.ty != Type::Void {
                    self.op(0x1A);
                }
            }
            TStmt::Throw(error) => {
                // Ordinary guest exception: private tag carries the immutable
                // Error identity, not its packed message or a panic code.
                self.expr(error.as_expr());
                self.op(0x08); // throw tag 0
                uleb(&mut self.code, 0);
            }
            TStmt::Return(v) if self.uw.is_some() => {
                // Snapshot the value before any finally/defer runs, then
                // leave through the compiler-owned cleanup path.
                if let Some(v) = v {
                    self.expr(v);
                    self.set(self.uw.unwrap().0.expect("non-void unwind function has a ret slot"));
                }
                for handle in self.active_iterators.clone().into_iter().rev() {
                    self.get(handle);
                    self.call(self.l.func(self.l.gen_first_func + 3));
                }
                self.return_path();
            }
            TStmt::Raise(error) => {
                self.expr(error.as_expr());
                self.op(0x08); // throw escalated tag 1: never matched by catch/trap
                uleb(&mut self.code, 1);
            }
            TStmt::UnwindFrame { .. } => {}
            TStmt::Defer { flag, args, .. } => {
                // All factory captures are computed before registering the
                // cleanup; a failed argument cannot register half a defer.
                for (slot, value) in args {
                    self.expr(value);
                    self.set(*slot);
                }
                self.i32c(1);
                self.set(*flag);
            }
            TStmt::Recover { flag, args, .. } => {
                for (slot, value) in args {
                    self.expr(value);
                    self.set(*slot);
                }
                self.i32c(1);
                self.set(*flag);
            }
            TStmt::RecoverNext => self.br_to(Frame::RecoverNext),
            TStmt::Try { saved, body, catch, finally, .. } => self.try_stmt(*saved, body, catch.as_deref(), finally.as_deref()),
            TStmt::Return(v) => {
                if let Some(v) = v {
                    self.expr(v);
                } else if self.void_main {
                    self.i64c(0);
                }
                // Function-level returns cannot bypass iterator closure.
                for handle in self.active_iterators.clone().into_iter().rev() {
                    self.get(handle);
                    self.call(self.l.func(self.l.gen_first_func + 3));
                }
                self.op(0x0F);
            }
            TStmt::ForIn { source, handle_slot, value_slot, body } => {
                self.expr(source);
                self.set(*handle_slot);
                self.open(0x02, 0x40, Frame::Break);
                self.open(0x03, 0x40, Frame::Top);
                self.get(*handle_slot);
                self.call(self.l.func(self.l.gen_first_func + 2)); // next
                self.op(0x45); // i32.eqz => DONE
                self.op(0x0D); // br_if break
                uleb(&mut self.code, 1);
                self.get(*handle_slot);
                self.op(0xA7); // i32.wrap_i64: validated by next
                self.load_i64(16);
                self.set(*value_slot);
                self.open(0x02, 0x40, Frame::Continue);
                self.active_iterators.push(*handle_slot);
                self.stmts(body);
                self.active_iterators.pop();
                self.close();
                self.br_to(Frame::Top);
                self.close();
                self.close();
                self.get(*handle_slot);
                self.call(self.l.func(self.l.gen_first_func + 3)); // close
            }
            TStmt::If(arms, other) => self.if_chain(arms, other.as_deref()),
            TStmt::Loop { cond, body, update } => {
                self.open(0x02, 0x40, Frame::Break);
                self.open(0x03, 0x40, Frame::Top);
                if let Some(c) = cond {
                    self.expr(c);
                    self.op(0x45); // i32.eqz
                    self.op(0x0D); // br_if
                    uleb(&mut self.code, 1);
                }
                self.open(0x02, 0x40, Frame::Continue);
                self.stmts(body);
                self.close();
                self.stmts(update);
                self.br_to(Frame::Top);
                self.close();
                self.close();
            }
            TStmt::Break => self.br_to(Frame::Break),
            TStmt::Continue => self.br_to(Frame::Continue),
            TStmt::Block(b) => self.stmts(b),
            TStmt::Unreachable => self.op(0x00),
            TStmt::Panic(code) => panic(&mut self.code, *code),
        }
    }

    fn if_chain(&mut self, arms: &[(TE, Vec<TStmt>)], other: Option<&[TStmt]>) {
        // Preserve the original nested Wasm if/else layout and label depths,
        // without recursively consuming a host stack frame per elif.
        assert!(!arms.is_empty());
        for (index, (c, body)) in arms.iter().enumerate() {
            if index != 0 { self.op(0x05); }
            self.expr(c);
            self.open(0x04, 0x40, Frame::Other);
            self.stmts(body);
        }
        if let Some(o) = other {
            self.op(0x05);
            self.stmts(o);
        }
        for _ in arms { self.close(); }
    }

    // Stack contains the already-evaluated lhs and rhs. Save only the rhs,
    // reject unsigned rhs >= 64 (including negative signed counts), then
    // restore the exact count. Never evaluate the source operand twice.
    fn checked_shift_opcode(&mut self, opcode: u8) {
        self.shift_used = true;
        self.op(0x22); // local.tee
        uleb(&mut self.code, self.shift_slot as u64);
        self.i64c(64);
        self.op(0x5A); // i64.ge_u
        self.open(0x04, 0x40, Frame::Other);
        arith_fault(&mut self.code, PANIC_SHIFT_DISTANCE);
        self.close();
        self.get(self.shift_slot);
        self.op(opcode);
    }

    // Local declarations precede the emitted body. Install the extra i64
    // only if needed and relocate recorded call/landing offsets.
    fn finish_shift_local(&mut self, locals: &mut Vec<Type>) {
        if !self.shift_used { return; }
        let old_len = locals_decl(locals).len();
        locals.push(Type::Int);
        let prefix = locals_decl(locals);
        let delta = prefix.len() - old_len;
        self.code.splice(..old_len, prefix);
        for (start, end, _) in &mut self.calls {
            *start += delta;
            *end += delta;
        }
        for landing in &mut self.landings { *landing += delta; }
    }

    fn binary_opcode(&mut self, op: &BinOp, ty: Type) {
        let int = ty == Type::Int;
        if ty == Type::Float {
            self.op(match op {
                BinOp::Add => 0xA0,
                BinOp::Sub => 0xA1,
                BinOp::Mul => 0xA2,
                BinOp::Div => 0xA3,
                BinOp::Eq => 0x61,
                BinOp::Ne => 0x62,
                BinOp::Lt => 0x63,
                BinOp::Gt => 0x64,
                BinOp::Le => 0x65,
                BinOp::Ge => 0x66,
                BinOp::And | BinOp::Or | BinOp::Xor |
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                BinOp::Shl | BinOp::LShr | BinOp::AShr =>
                    unreachable!("bitwise operations require int"),
            });
            return;
        }
        match op {
            BinOp::Add => self.call(self.l.helper(H_ADD)),
            BinOp::Sub => self.call(self.l.helper(H_SUB)),
            BinOp::Mul => self.call(self.l.helper(H_MUL)),
            BinOp::BitAnd => self.op(0x83), // i64.and
            BinOp::BitOr => self.op(0x84),  // i64.or
            BinOp::BitXor => self.op(0x85), // i64.xor
            BinOp::Shl => self.checked_shift_opcode(0x86),
            BinOp::AShr => self.checked_shift_opcode(0x87),
            BinOp::LShr => self.checked_shift_opcode(0x88),
            BinOp::And => self.op(0x71), // i32.and
            BinOp::Or => self.op(0x72),  // i32.or
            BinOp::Xor => self.op(0x73), // i32.xor
            BinOp::Lt => self.op(0x53),
            BinOp::Le => self.op(0x57),
            BinOp::Gt => self.op(0x55),
            BinOp::Ge => self.op(0x59),
            BinOp::Eq => self.op(if int { 0x51 } else { 0x46 }),
            BinOp::Ne => self.op(if int { 0x52 } else { 0x47 }),
            BinOp::Div => {
                // Quantity lowering retains its separate checked helper.
                // Normal source i64 division is statically safe by admission.
                if let Some(helper) = self.l.quantity_div {
                    self.call(self.l.helper(helper));
                } else {
                    self.op(0x7f); // i64.div_s
                }
            },
        }

    }

    fn expr(&mut self, v: &TE) {
        match &v.e {
            TExpr::I64(n) => self.i64c(*n),
            TExpr::F64(x) => {
                self.op(0x44);
                self.code.extend_from_slice(&x.to_le_bytes());
            }
            TExpr::StrConst(offset, len) => self.i64c(((*offset as i64) << 32) | *len as i64),
            TExpr::ErrorNew { message, message_tmp, handle_tmp } => {
                // Evaluate before allocating; a failing message expression
                // must not allocate or publish a partly initialized Error.
                self.expr(message);
                self.set(*message_tmp);
                self.i32c(16);
                self.call(self.l.helper(H_ALLOC));
                self.op(0xAD); // i64.extend_i32_u: private EH identity
                self.set(handle_tmp.index());
                // Immutable record: kind 0, reserved 0, packed string +8.
                self.get(handle_tmp.index());
                self.op(0xA7); // i32.wrap_i64
                self.i64c(0);
                field_op(&mut self.code, Type::Int, 0, true);
                self.get(handle_tmp.index());
                self.op(0xA7);
                self.get(*message_tmp);
                field_op(&mut self.code, Type::Str, 8, true);
                self.get(handle_tmp.index());
            }
            TExpr::ErrorHandle(slot) => self.get(slot.index()),
            TExpr::ErrorMessage(slot) => {
                self.get(slot.index());
                self.op(0xA7);
                field_op(&mut self.code, Type::Str, 8, false);
            }
            TExpr::ErrorSameIdentity(a, b) => {
                self.get(a.index());
                self.get(b.index());
                self.op(0x51); // i64.eq on identity, never message equality
            }
            TExpr::TraceSpanBegin { offset, len } => {
                self.i32c(*offset as i32);
                self.i32c(*len as i32);
                self.call(self.l.import(Import::TraceSpanBegin));
            }
            TExpr::TraceSpanEnd { token } => {
                self.get(*token);
                self.call(self.l.import(Import::TraceSpanEnd));
            }
            TExpr::IntToFloat(a) => {
                self.expr(a);
                self.op(0xB9); // f64.convert_i64_s
            }
            TExpr::FNeg(a) => {
                self.expr(a);
                self.op(0x9A);
            }
            TExpr::Str(op, a, arg) => {
                self.expr(a);
                if let Some(b) = arg {
                    self.expr(b);
                }
                self.call(self.l.str_helper(match op {
                    StrOp::Eq => S_EQ,
                    StrOp::StartsWith => S_STARTS,
                    StrOp::EndsWith => S_ENDS,
                    StrOp::Contains => S_CONTAINS,
                    StrOp::Trim => S_TRIM,
                    StrOp::Concat => S_CONCAT,
                    StrOp::Cmp => S_CMP,
                }));
            }
            TExpr::PrintStrVal { value, tmp, newline } => {
                self.expr(value);
                self.op(0x21);
                uleb(&mut self.code, *tmp as u64);
                str_parts(&mut self.code, *tmp);
                self.call(self.l.import(Import::PrintStr));
                if *newline {
                    self.call(self.l.import(Import::PrintNewline));
                }
            }
            TExpr::Bool(b) => self.i32c(*b as i32),
            TExpr::Local(slot) => {
                self.op(0x20);
                uleb(&mut self.code, *slot as u64);
            }
            TExpr::Neg(a) => {
                self.expr(a);
                self.call(self.l.helper(H_NEG));
            }
            TExpr::Not(a) => {
                self.expr(a);
                self.op(0x45);
            }
            TExpr::Bin(op, a, b) => {
                let mut spine = vec![(*op, a.ty, b.as_ref())];
                let mut left = a.as_ref();
                while let TExpr::Bin(op, lhs, rhs) = &left.e {
                    spine.push((*op, lhs.ty, rhs.as_ref()));
                    left = lhs.as_ref();
                }
                self.expr(left);
                for (op, ty, right) in spine.into_iter().rev() {
                    self.expr(right);
                    if matches!((ty, right.ty), (Type::Int, Type::Float) | (Type::Float, Type::Int)) {
                        let reverse = ty == Type::Float;
                        self.l.mixed_used.set(true);
                        self.call(self.l.mixed_base + u32::from(reverse));
                        let bit = match (op, reverse) {
                            (BinOp::Eq, _) => 1, (BinOp::Ne, _) => 2,
                            (BinOp::Lt, false) | (BinOp::Gt, true) => 4,
                            (BinOp::Le, false) | (BinOp::Ge, true) => 8,
                            (BinOp::Gt, false) | (BinOp::Lt, true) => 16,
                            (BinOp::Ge, false) | (BinOp::Le, true) => 32,
                            _ => unreachable!("mixed arithmetic must be promoted by checker"),
                        };
                        self.i32c(bit);
                        self.op(0x71); // i32.and
                        self.op(0x45); self.op(0x45); // canonical bool
                    } else {
                        self.binary_opcode(&op, ty);
                    }
                }
            }
            TExpr::RefinementCheck(value, min, max, failure) => {
                self.expr(value);
                self.op(0x42); sleb(&mut self.code, *min);
                self.op(0x42); sleb(&mut self.code, *max);
                self.op(0x41); sleb(&mut self.code, i64::from(*failure));
                self.call(self.l.helper(self.l.refinement_check.expect("refinement requires verified profile")));
            }
            TExpr::Sequence(steps, tail) => {
                self.stmts(steps);
                self.expr(tail);
            }
            TExpr::Ternary(c, a, b) => {
                self.expr(c);
                self.open(0x04, vt(v.ty).expect("ternary value type"), Frame::Other);
                self.expr(a);
                self.op(0x05);
                self.expr(b);
                self.close();
            }
            TExpr::Call(f, args) => {
                if let Some((owner, result, offset)) = self.l.class_getters
                    .get(*f as usize).copied().flatten()
                    .filter(|(owner, result, _)| args.len() == 1 && args[0].ty == *owner
                        && v.ty == *result && matches!(&args[0].e, TExpr::Local(_))) {
                    debug_assert_eq!(args[0].ty, owner);
                    self.expr(&args[0]);
                    field_op(&mut self.code, result, offset, false);
                } else {
                    for a in args {
                        self.expr(a);
                    }
                    let at = self.code.len();
                    self.call(self.l.func(*f));
                    self.calls.push((at, self.code.len(), *f));
                }
            }
            TExpr::Builtin(b, x, y) => {
                self.expr(x);
                self.expr(y);
                match b {
                    Builtin::And => self.op(0x71),
                    Builtin::Or => self.op(0x72),
                    Builtin::Xor => self.op(0x73),
                    Builtin::IntRem | Builtin::IntMod => {
                        let h = self.l.named_remainder.expect("named remainder helper planned");
                        self.call(self.l.helper(h + u32::from(*b == Builtin::IntMod)));
                    }
                    Builtin::IntDiv => {
                        let h = self.l.named_division.expect("named division helper planned");
                        self.call(self.l.helper(h));
                    }
                }
            }
            TExpr::Print { value, newline } => {
                self.expr(value);
                let imp = match value.ty {
                    Type::Int => Import::PrintI64,
                    Type::Float => Import::PrintF64,
                    _ => Import::PrintBool,
                };
                self.call(self.l.import(imp));
                if *newline {
                    self.call(self.l.import(Import::PrintNewline));
                }
            }
            TExpr::PrintStr { offset, len, newline } => {
                // Static empty records do not call the sink; preserve any LF.
                if *len != 0 {
                    self.i32c(*offset as i32);
                    self.i32c(*len as i32);
                    self.call(self.l.import(Import::PrintStr));
                }
                if *newline {
                    self.call(self.l.import(Import::PrintNewline));
                }
            }
            TExpr::EnumVal(i) => self.i32c(*i as i32),
            TExpr::Trap { value, value_tmp, ok, caught, err } => {
                // The only caught signal is our private ordinary-throw tag.
                // WebAssembly engine traps, panics, cancellation,
                // host exceptions, and any other tag bypass this catch.
                // A trap is an active ordinary-throw handler: a callee recover
                // must defer to it (two-phase dispatch). No-op without recover.
                self.depth_add(1);
                self.open(0x06, I32, Frame::Other); // try (result i32)
                self.expr(value); // evaluate once, before building the outcome
                if let Some(slot) = value_tmp { self.set(*slot); }
                self.depth_add(-1);
                self.expr(ok);

                self.op(0x07); // catch private tag 0
                uleb(&mut self.code, 0);
                self.landing();
                match caught {
                    Some(slot) => self.set(slot.index()),
                    None => self.op(0x1A), // drop the identity (older Option form)
                }
                self.depth_add(-1);
                self.expr(err);
                // Restore this trap's registration on escaping non-ordinary
                // guest tags. Never synthesize None or consume the payload.
                if self.l.catch_depth.is_some() {
                    self.op(0x19); // catch_all
                    self.landing();
                    self.depth_add(-1);
                    self.op(0x09); // rethrow unchanged; polymorphic stack
                    uleb(&mut self.code, 0);
                }
                self.close(); // end try: one i32 Option record on stack
            }
            TExpr::AdtNew { tag, payload, tmp } => {
                self.i32c(16); // 8-aligned, fixed immutable tagged record
                self.call(self.l.helper(H_ALLOC));
                self.op(0x21); // local.set temp: each constructor allocates once
                uleb(&mut self.code, *tmp as u64);
                self.op(0x20);
                uleb(&mut self.code, *tmp as u64);
                self.i32c(*tag as i32);
                field_op(&mut self.code, Type::Bool, 0, true);
                if let Some(payload) = payload {
                    self.op(0x20);
                    uleb(&mut self.code, *tmp as u64);
                    self.expr(payload);
                    field_op(&mut self.code, payload.ty, 8, true);
                }
                self.op(0x20);
                uleb(&mut self.code, *tmp as u64);
            }
            TExpr::DataNew { tag, size, values, tmp } => {
                self.i32c(*size as i32);
                self.call(self.l.helper(H_ALLOC));
                self.set(*tmp);
                self.get(*tmp);
                self.i32c(*tag as i32);
                field_op(&mut self.code, Type::Bool, 0, true);
                for (index, value) in values {
                    self.get(*tmp);
                    self.expr(value);
                    field_op(&mut self.code, value.ty, 8 + 8 * index, true);
                }
                self.get(*tmp);
            }
            TExpr::DataField(obj, index) => {
                self.expr(obj);
                field_op(&mut self.code, v.ty, 8 + 8 * index, false);
            }
            TExpr::AdtIs { obj, tag } => {
                self.expr(obj);
                field_op(&mut self.code, Type::Bool, 0, false);
                self.i32c(*tag as i32);
                self.op(0x46); // i32.eq
            }
            TExpr::AdtPayload(obj) => {
                self.expr(obj);
                field_op(&mut self.code, v.ty, 8, false);
            },
            TExpr::AdtExpect { source, tmp, success_tag } => {
                self.expr(source);
                self.set(*tmp);
                self.get(*tmp);
                field_op(&mut self.code, Type::Bool, 0, false);
                self.i32c(*success_tag as i32);
                self.op(0x47);
                self.open(0x04, 0x40, Frame::Other);
                panic(&mut self.code, PANIC_EXPECT);
                self.close();
                self.get(*tmp);
                field_op(&mut self.code, v.ty, 8, false);
            }
            TExpr::AdtPropagate { source, tmp, success_tag } => {
                // Source (and all of its effects) is evaluated exactly once.
                self.expr(source);
                self.op(0x21); // local.set tagged pointer
                uleb(&mut self.code, *tmp as u64);
                self.op(0x20); // local.get
                uleb(&mut self.code, *tmp as u64);
                field_op(&mut self.code, Type::Bool, 0, false); // i32 tag
                self.i32c(*success_tag as i32);
                self.op(0x47); // i32.ne: failure
                self.open(0x04, 0x40, Frame::Other); // if (void)
                self.get(*tmp); // return the original Err/None tagged pointer
                if let Some((ret, ..)) = self.uw {
                    self.set(ret.expect("ADT propagation has a return slot"));
                    for handle in self.active_iterators.clone().into_iter().rev() {
                        self.get(handle);
                        self.call(self.l.func(self.l.gen_first_func + 3));
                    }
                    self.return_path(); // scoped finally/defer must run before '?'
                } else {
                    self.op(0x0F);
                }
                self.close();
                self.op(0x20);
                uleb(&mut self.code, *tmp as u64);
                field_op(&mut self.code, v.ty, 8, false); // typed Ok/Some payload
            },
            TExpr::CollectionLoad { array, offset } => {
                assert!(matches!(v.ty, Type::Int | Type::Float));
                self.expr(array);
                field_op(&mut self.code, v.ty, *offset, false);
            }
            TExpr::LayoutCell { obj, index, rows, map, store } => {
                self.get(*index);
                self.i64c(i64::from(*rows));
                self.op(0x5A); // i64.ge_u, so a negative index fails too
                self.open(0x04, 0x40, Frame::Other);
                panic(&mut self.code, PANIC_INDEX);
                self.close();
                // Address = obj + 8 * cell. After the check, every step fits
                // in 32 bits. `add` becomes the static offset.
                self.expr(obj);
                self.get(*index);
                self.op(0xA7); // i32.wrap_i64
                if map.shift > 0 {
                    self.i32c(map.shift as i32);
                    self.op(0x76); // i32.shr_u
                }
                self.i32c((map.mul * 8) as i32);
                self.op(0x6C); // i32.mul
                self.op(0x6A); // i32.add
                if map.mask > 0 {
                    self.get(*index);
                    self.op(0xA7);
                    self.i32c(map.mask as i32);
                    self.op(0x71); // i32.and
                    self.i32c(3);
                    self.op(0x74); // i32.shl
                    self.op(0x6A);
                }
                if let Some(value) = store { self.expr(value); }
                field_op(&mut self.code, Type::Int, map.add * 8, store.is_some());
            }
            TExpr::ArrayCell { array, index, store } => {
                use crate::scalar_array::{DATA, SIZE};
                self.get(*index);
                self.get(*array);
                field_op(&mut self.code, Type::Int, SIZE, false);
                self.op(0x5A); // i64.ge_u, so a negative index fails too
                self.open(0x04, 0x40, Frame::Other);
                panic(&mut self.code, PANIC_INDEX);
                self.close();
                // data + 8 * index. Both fit in 32 bits after the check.
                self.get(*array);
                field_op(&mut self.code, Type::Int, DATA, false);
                self.get(*index);
                self.i64c(3);
                self.op(0x86); // i64.shl
                self.op(0x7C); // i64.add
                self.op(0xA7); // i32.wrap_i64
                if let Some(value) = store { self.expr(value); }
                field_op(&mut self.code, store.as_ref().map_or(v.ty, |v| v.ty), 0, store.is_some());
            }
            TExpr::ArrayStorage { from, cells, tmp, grow } => {
                use crate::scalar_array::{CAPACITY, DATA, SIZE};
                if *grow {
                    // data + 8 * capacity == heap pointer: take only the rest.
                    self.array_field(*from, DATA);
                    self.array_field(*from, CAPACITY);
                    self.i32c(3);
                    self.op(0x74);
                    self.op(0x6A);
                    self.global_get(HEAP_GLOBAL);
                    self.op(0x46); // i32.eq
                    self.open(0x04, I64, Frame::Other);
                    self.expr(cells);
                    self.op(0xA7);
                    self.array_field(*from, CAPACITY);
                    self.op(0x6B); // i32.sub
                    self.i32c(3);
                    self.op(0x74);
                    self.call(self.l.helper(H_ALLOC));
                    self.op(0x1A); // drop
                    self.get(*from);
                    field_op(&mut self.code, Type::Int, DATA, false);
                    self.op(0x05); // else
                }
                // At most twice the cells that already fit in this memory, or
                // the length of a literal, so the byte count cannot wrap.
                self.expr(cells);
                self.op(0xA7);
                self.i32c(3);
                self.op(0x74); // i32.shl
                self.call(self.l.helper(H_ALLOC));
                self.set(*tmp);
                self.get(*tmp);
                self.array_field(*from, DATA);
                self.array_field(*from, SIZE);
                self.i32c(3);
                self.op(0x74);
                self.code.extend_from_slice(&[0xFC, 0x0A, 0x00, 0x00]); // memory.copy
                self.get(*tmp);
                self.op(0xAD); // i64.extend_i32_u
                if *grow { self.close(); }
            }
            TExpr::FieldGet { obj, offset } => {
                self.expr(obj);
                field_op(&mut self.code, v.ty, *offset, false);
            }
            TExpr::StateFieldRead { obj, offset } => {
                if self.state_write_depth == 0 {
                    // Read an immutable scalar by value. The host owns the
                    // ticket, never the source code or the Wasm guest.
                    let slot = self.state_ticket_slot.expect("protected read ticket local");
                    self.get(0);
                    self.i32c(0); // read mode
                    self.call(self.l.import(Import::StateEnter));
                    self.set(slot);
                    self.expr(obj);
                    field_op(&mut self.code, v.ty, *offset, false);
                    // Result remains on Wasm stack while leave consumes the
                    // ticket, guaranteeing leave before the value escapes.
                    self.get(slot);
                    self.call(self.l.import(Import::StateLeave));
                } else {
                    self.expr(obj);
                    field_op(&mut self.code, v.ty, *offset, false);
                }
            }
            TExpr::GlobalGet(g) => {
                self.op(0x23);
                uleb(&mut self.code, self.l.global_index(*g) as u64);
            }
            TExpr::CollectionAlloc(n) | TExpr::Alloc(n) => {
                self.i32c(*n as i32);
                self.call(self.l.helper(H_ALLOC));
            }
            TExpr::Spawn(a) => {
                self.i32c(*a as i32);
                self.call(self.l.import(Import::ActorSpawn));
            }
            TExpr::RemoteActor(slot) => {
                // Negative refs are host-owned route slots, never local actors.
                // A missing/revoked binding traps in the browser host.
                self.i32c(-(*slot as i32));
            }
            TExpr::Send { target, value } => {
                self.expr(target);
                self.expr(value);
                if byte_mail::kind(value.ty) != 0 { return byte_mail::send(self, value.ty); }
                if matches!(value.ty, Type::Bool | Type::Enum(_)) {
                    self.op(0xAD); // i64.extend_i32_u
                }
                self.call(self.l.import(Import::ActorSend));
            }
            TExpr::PrintObj { obj, tmp, pieces, newline } => {
                self.expr(obj);
                self.op(0x21);
                uleb(&mut self.code, *tmp as u64);
                for piece in pieces {
                    match piece {
                        PrintPiece::Str(offset, len) => {
                            self.i32c(*offset as i32);
                            self.i32c(*len as i32);
                            self.call(self.l.import(Import::PrintStr));
                        }
                        PrintPiece::Field(offset, Type::Str) => {
                            // (ptr, len) from two loads of the packed field
                            for half in [true, false] {
                                self.op(0x20);
                                uleb(&mut self.code, *tmp as u64);
                                field_op(&mut self.code, Type::Str, *offset, false);
                                if half {
                                    self.code.extend_from_slice(&[0x42, 32, 0x88]);
                                }
                                self.op(0xA7);
                            }
                            self.call(self.l.import(Import::PrintStr));
                        }
                        PrintPiece::Field(offset, ty) => {
                            self.op(0x20);
                            uleb(&mut self.code, *tmp as u64);
                            field_op(&mut self.code, *ty, *offset, false);
                            let imp = match ty {
                                Type::Int => Import::PrintI64,
                                Type::Float => Import::PrintF64,
                                _ => Import::PrintBool,
                            };
                            self.call(self.l.import(imp));
                        }
                    }
                }
                if *newline {
                    self.call(self.l.import(Import::PrintNewline));
                }
            }
        }
    }
}

/// Emitted source function, kept for the recursive-call post-pass.
struct FnMeta {
    /// Index into `bodies`.
    body: usize,
    /// Byte length of the locals declaration prefix of that body.
    decl_len: usize,
    /// Declared locals after the parameters (including runtime scratch).
    locals: Vec<Type>,
    params: u32,
    /// `[start, end)` byte ranges of user `call`s and their callee.
    calls: Vec<(usize, usize, u32)>,
    /// Exception landing pads (just after `catch` / `catch_all`).
    landings: Vec<usize>,
}

/// Bound every call that lies on a recursive cycle of the source call graph
/// with a guest call-depth counter (`global depth`), raising [`PANIC_STACK`]
/// before [`MAX_CALL_DEPTH`] live recursive frames. Non-recursive calls are
/// statically bounded and left untouched. Exception unwinding skips the
/// decrement after a call, so a function with landing pads saves the depth at
/// entry and restores it at each pad (the pad's live frames are exactly that
/// function and its callers). Wasm control flow uses relative label depths,
/// so splicing instructions into a body is position-independent. Returns
/// whether the depth global is needed.
fn bound_recursive_calls(bodies: &mut [Vec<u8>], meta: &[FnMeta], depth: u32) -> bool {
    let n = meta.len();
    let adj: Vec<Vec<usize>> = meta.iter().map(|m| {
        let mut v: Vec<usize> = m.calls.iter().map(|c| c.2 as usize).filter(|&c| c < n).collect();
        v.sort_unstable();
        v.dedup();
        v
    }).collect();
    // reach[s][t]: t is reachable from s by at least one call edge.
    let reach: Vec<Vec<bool>> = (0..n).map(|s| {
        let mut seen = vec![false; n];
        let mut work = adj[s].clone();
        while let Some(v) = work.pop() {
            if !seen[v] {
                seen[v] = true;
                work.extend(adj[v].iter().copied());
            }
        }
        seen
    }).collect();
    // Call u -> v recurses iff v can reach u again.
    let recursive: Vec<Vec<bool>> = meta.iter().enumerate().map(|(u, m)| {
        m.calls.iter().map(|c| (c.2 as usize) < n && reach[c.2 as usize][u]).collect()
    }).collect();
    if !recursive.iter().flatten().any(|&r| r) {
        return false;
    }

    let get = |c: &mut Vec<u8>| { c.push(0x23); uleb(c, depth as u64); };
    let set = |c: &mut Vec<u8>| { c.push(0x24); uleb(c, depth as u64); };
    let mut prelude = Vec::new();
    get(&mut prelude);
    prelude.push(0x41);
    sleb(&mut prelude, MAX_CALL_DEPTH as i64);
    prelude.push(0x4F); // i32.ge_u
    prelude.extend_from_slice(&[0x04, 0x40]);
    panic(&mut prelude, PANIC_STACK);
    prelude.push(0x0B);
    get(&mut prelude);
    prelude.extend_from_slice(&[0x41, 1, 0x6A]); // + 1
    set(&mut prelude);
    let mut postlude = Vec::new();
    get(&mut postlude);
    postlude.extend_from_slice(&[0x41, 1, 0x6B]); // - 1
    set(&mut postlude);

    for (m, rec) in meta.iter().zip(&recursive) {
        let save_slot = m.params + m.locals.len() as u32;
        let save = !m.landings.is_empty();
        // Insertion order for equal offsets is the order below.
        let mut ins: Vec<(usize, Vec<u8>)> = Vec::new();
        if save {
            let mut prologue = Vec::new();
            get(&mut prologue);
            prologue.push(0x21); // local.set
            uleb(&mut prologue, save_slot as u64);
            ins.push((m.decl_len, prologue));
        }
        for (&(start, end, _), &r) in m.calls.iter().zip(rec) {
            if r {
                ins.push((start, prelude.clone()));
                ins.push((end, postlude.clone()));
            }
        }
        if save {
            for &pad in &m.landings {
                let mut restore = vec![0x20]; // local.get
                uleb(&mut restore, save_slot as u64);
                set(&mut restore);
                ins.push((pad, restore));
            }
        }
        if ins.is_empty() {
            continue;
        }
        ins.sort_by_key(|(at, _)| *at); // stable: keeps equal-offset order
        let body = &mut bodies[m.body];
        for (at, bytes) in ins.into_iter().rev() {
            body.splice(at..at, bytes);
        }
        if save {
            let mut locals = m.locals.clone();
            locals.push(Type::Bool); // i32 saved call depth, after every existing local
            body.splice(0..m.decl_len, locals_decl(&locals));
        }
    }
    true
}

thread_local! {
    /// Module-private panic tag index while emitting a module that has
    /// cleanup (`defer` / `finally`). `None` keeps the trap lowering.
    static PANIC_TAG: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Scopes [`PANIC_TAG`] to one `emit_inner` call (restored on drop/unwind).
struct PanicTagScope(Option<u32>);
impl PanicTagScope {
    fn enter(tag: Option<u32>) -> Self { Self(PANIC_TAG.with(|t| t.replace(tag))) }
}
impl Drop for PanicTagScope {
    fn drop(&mut self) { PANIC_TAG.with(|t| t.set(self.0)); }
}

/// panic: `i32.const code; global.set $panic_code; unreachable`.
///
/// In a module with cleanup, panic is instead a throw of the private panic
/// tag (payload = code): spec ch.07/25 require defers and `finally` to run
/// on panic. No `catch` / `trap!` / `recover` matches that tag; unwind
/// boundaries run their cleanup and rethrow it, and export wrappers turn an
/// escaped panic back into the documented trap, so hosts see no change.
fn panic(c: &mut Vec<u8>, code: i32) {
    c.push(0x41);
    sleb(c, code as i64);
    c.extend_from_slice(&[0x24, 0x00]);
    match PANIC_TAG.with(|t| t.get()) {
        Some(tag) => {
            c.push(0x42);
            sleb(c, code as i64);
            c.push(0x08); // throw panic tag
            uleb(c, tag as u64);
        }
        None => c.push(0x00),
    }
}

thread_local! {
    /// Set while emitting a module in which guest code can observe a failed
    /// integer operation. `None` keeps the trap lowering.
    static ARITH_FAULT: std::cell::Cell<Option<ArithFault>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
struct ArithFault {
    errors: ArithErrors,
    /// `atto.arith_error`; exists only for `ArithErrors::Records`.
    func: u32,
}

impl ArithFault {
    /// Thrown payload (i64) on the stack -> its panic code. Zero or negative
    /// for a source `throw Error(..)`, which has none.
    fn code_of_payload(self, c: &mut Vec<u8>) {
        match self.errors {
            ArithErrors::Coded => c.extend_from_slice(&[0x42, 0x7F, 0x7E]), // negate
            ArithErrors::Records(_) => {
                c.push(0xA7);
                field_op(c, Type::Int, 0, false);
            }
        }
    }
}

/// Scopes [`ARITH_FAULT`] to one `emit_inner` call (restored on drop/unwind).
struct ArithFaultScope(Option<ArithFault>);
impl ArithFaultScope {
    fn enter(fault: Option<ArithFault>) -> Self { Self(ARITH_FAULT.with(|t| t.replace(fault))) }
}
impl Drop for ArithFaultScope {
    fn drop(&mut self) { ARITH_FAULT.with(|t| t.set(self.0)); }
}

/// Failed integer arithmetic: an ordinary guest throw, not a panic
/// (atto-spec decisions/2026-12-22-arithmetic.md). The payload carries
/// `code`, in a record as the Error's kind, so an error nobody handles still
/// ends in the documented trap with that `panic_code` (see the export wrappers).
fn arith_fault(c: &mut Vec<u8>, code: i32) {
    let Some(fault) = ARITH_FAULT.with(|t| t.get()) else { return panic(c, code) };
    let ArithErrors::Records(messages) = fault.errors else {
        c.push(0x42);
        sleb(c, -(code as i64));
        c.extend_from_slice(&[0x08, 0]); // throw tag 0
        return;
    };
    let message = messages[match code {
        PANIC_OVERFLOW => 0,
        PANIC_DIV_ZERO => 1,
        PANIC_SHIFT_DISTANCE => 2,
        _ => unreachable!("not an arithmetic failure: {code}"),
    }];
    c.push(0x42);
    sleb(c, code as i64);
    c.push(0x42);
    sleb(c, message);
    c.push(0x10);
    uleb(c, fault.func as u64);
    c.push(0x00); // the helper always throws
}

/// `arith_error(kind: i64, message: string)`: allocate the Error and throw it.
fn arith_error_body(alloc: u32) -> (Sig, Vec<u8>, Vec<u8>) {
    let mut c = vec![0x41, 16, 0x10];
    uleb(&mut c, alloc as u64);
    c.extend_from_slice(&[0x22, 2, 0x20, 0]);
    field_op(&mut c, Type::Int, 0, true);
    c.extend_from_slice(&[0x20, 2, 0x20, 1]);
    field_op(&mut c, Type::Str, 8, true);
    c.extend_from_slice(&[0x20, 2, 0xAD, 0x08, 0, 0x0B]); // throw tag 0
    (Sig(vec![I64, I64], vec![]), vec![1, 1, I32], c)
}

/// Whether any function registers cleanup that must run on panic.
fn has_panic_cleanup(p: &TProgram) -> bool {
    p.guest_eh && p.funcs.iter().any(|f| crate::check::stmt_exists(&f.body, &|s| matches!(s,
        TStmt::Defer { .. } | TStmt::Try { finally: Some(_), .. })))
}

pub(crate) fn helper_bodies() -> Vec<(Sig, Vec<u8>, Vec<u8>)> {
    // (signature, extra locals as (count,type) pairs encoded, code)
    let bin = Sig(vec![I64, I64], vec![I64]);
    let r_local = vec![1u8, 1, I64]; // 1 group: 1 x i64 (local 2)
    let no_locals = vec![0u8];
    let mut v = Vec::new();

    // add: r = a + b; overflow iff ((a ^ r) & (b ^ r)) < 0
    let mut c = vec![
        0x20, 0, 0x20, 1, 0x7C, 0x21, 2, 0x20, 0, 0x20, 2, 0x85, 0x20, 1, 0x20, 2, 0x85, 0x83, 0x42, 0, 0x53, 0x04, 0x40,
    ];
    arith_fault(&mut c, PANIC_OVERFLOW);
    c.extend_from_slice(&[0x0B, 0x20, 2, 0x0B]);
    v.push((bin.clone(), r_local.clone(), c));

    // sub: r = a - b; overflow iff ((a ^ b) & (a ^ r)) < 0
    let mut c = vec![
        0x20, 0, 0x20, 1, 0x7D, 0x21, 2, 0x20, 0, 0x20, 1, 0x85, 0x20, 0, 0x20, 2, 0x85, 0x83, 0x42, 0, 0x53, 0x04, 0x40,
    ];
    arith_fault(&mut c, PANIC_OVERFLOW);
    c.extend_from_slice(&[0x0B, 0x20, 2, 0x0B]);
    v.push((bin.clone(), r_local.clone(), c));

    // mul
    let mut c = vec![0x20, 0, 0x42, 0x7F, 0x51, 0x04, 0x40]; // if a == -1
    c.extend_from_slice(&[0x20, 1]);
    c.push(0x42);
    sleb(&mut c, i64::MIN);
    c.extend_from_slice(&[0x51, 0x04, 0x40]); // if b == MIN
    arith_fault(&mut c, PANIC_OVERFLOW);
    c.extend_from_slice(&[0x0B, 0x42, 0, 0x20, 1, 0x7D, 0x0F, 0x0B]); // return 0 - b
    c.extend_from_slice(&[0x20, 0, 0x50, 0x04, 0x40, 0x42, 0, 0x0F, 0x0B]); // if a == 0 return 0
    c.extend_from_slice(&[0x20, 0, 0x20, 1, 0x7E, 0x21, 2]); // r = a * b
    c.extend_from_slice(&[0x20, 2, 0x20, 0, 0x7F, 0x20, 1, 0x52, 0x04, 0x40]); // if r / a != b
    arith_fault(&mut c, PANIC_OVERFLOW);
    c.extend_from_slice(&[0x0B, 0x20, 2, 0x0B]);
    v.push((bin.clone(), r_local, c));

    // neg
    let mut c = vec![0x20, 0, 0x42];
    sleb(&mut c, i64::MIN);
    c.extend_from_slice(&[0x51, 0x04, 0x40]);
    arith_fault(&mut c, PANIC_OVERFLOW);
    c.extend_from_slice(&[0x0B, 0x42, 0, 0x20, 0, 0x7D, 0x0B]);
    v.push((Sig(vec![I64], vec![I64]), no_locals.clone(), c));

    v
}

/// `alloc(size: i32) -> i32`: bump-allocate from `heap_ptr`; panic 3 when the
/// fixed memory is exhausted. There is no GC and no per-object free: an actor's
/// memory is reclaimed as a whole after each receive (`reclaim_receive`).
///
/// Check size against the *remaining* capacity before computing `p + size`.
/// A wrapped i32 sum could otherwise pass the old upper-bound comparison and
/// rewind the bump pointer. Unsigned checks also reject negative i32 sizes.
fn alloc_body(heap_global: u32, limit: i64) -> (Sig, Vec<u8>, Vec<u8>) {
    let mut c = vec![0x23];
    uleb(&mut c, heap_global as u64);
    c.extend_from_slice(&[0x21, 1, 0x20, 1, 0x41]); // p = heap; p
    sleb(&mut c, limit);
    c.extend_from_slice(&[0x4B, 0x04, 0x40]); // if p >u limit: fail closed
    panic(&mut c, PANIC_HEAP);
    c.extend_from_slice(&[0x0B, 0x20, 0x00, 0x41]); // size
    sleb(&mut c, limit);
    c.extend_from_slice(&[0x20, 0x01, 0x6B, 0x4B, 0x04, 0x40]); // if size >u (limit - p)
    panic(&mut c, PANIC_HEAP);
    c.extend_from_slice(&[0x0B, 0x20, 1, 0x20, 0, 0x6A, 0x24]); // heap = p + size (now safe)
    uleb(&mut c, heap_global as u64);
    c.extend_from_slice(&[0x20, 1, 0x0B]); // return p
    (Sig(vec![I32], vec![I32]), vec![1u8, 1, I32], c)
}

/// Whether everything a receive allocates is dead when it returns.
///
/// Actor state is this instance's globals and mail was copied for the turn, so the
/// only pointers that leave a receive are the texts of String fields, which
/// `keep_state_text` saves, and enums with fields, for which see `state_records`. A receive that suspends keeps its frame across
/// turns, so its memory is reclaimed when the last frame closes instead.
/// One that cannot suspend cannot start a task either.
///
/// The host refuses to see a state container address twice. That is safe here
/// only because actors cannot create containers (`E_ISOLATION`, pinned in
/// tests/actor_receive_memory.rs).
fn reclaims_after_receive(p: &TProgram) -> bool {
    p.heap
        && p.globals.iter().all(|t| matches!(t, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)))
}

/// An actor's field can hold text or a record that a receive made.
fn has_state_text(p: &TProgram) -> bool {
    reclaims_after_receive(p) && p.globals.iter().any(|t| matches!(t, Type::Str | Type::Data(_)))
}

/// An actor's field can hold an enum with fields.
fn keeps_state_records(p: &TProgram) -> bool {
    reclaims_after_receive(p) && !p.records.state.is_empty()
}

/// After a receive: keep what the fields of `actors` refer to, and set `KEPT`.
fn keep_state<'a>(c: &mut Vec<u8>, p: &TProgram, l: &Layout, actors: impl Iterator<Item = &'a crate::check::TActor>, text: StateText) {
    let fields: Vec<u32> = actors.flat_map(|a| &a.inits).map(|(g, _)| *g).collect();
    if keeps_state_records(p) { return state_records::keep(c, p, l, &fields, text); }
    let fields: Vec<u32> = fields.into_iter().filter(|g| p.globals[*g as usize] == Type::Str).map(|g| l.state_base + g).collect();
    keep_state_text(c, &fields, text);
}

/// An emitter for a runtime function, which never shifts: `past` is a slot after
/// its last local.
fn state_emit(l: &Layout, past: u32) -> Emit<'_> {
    Emit {
        l, code: Vec::new(), frames: Vec::new(), void_main: false, active_iterators: Vec::new(),
        state_ticket_slot: None, shift_slot: past, shift_used: false, state_write_depth: 0,
        uw: None, in_recover: false, calls: Vec::new(), landings: Vec::new(),
    }
}

// Locals of actor_receive after its three parameters.
const MARK: u8 = 3;
const CURSOR: u8 = 4;
/// Where the kept text ends; the scrub starts here. Only with String fields.
const KEPT: u8 = 5;

/// Two globals: where the text of this actor's String fields starts, and the
/// heap pointer after the last receive.
#[derive(Clone, Copy)]
struct StateText { start: u32, top: u32 }

/// Before a receive: `mark` = where the kept text starts, so the receive's
/// memory and the old text are compacted together. If anything else has used
/// the heap since the last receive, `mark` = heap_ptr and that stays.
fn mark_before_state_text(c: &mut Vec<u8>, heap_global: u32, text: StateText) {
    let global = |c: &mut Vec<u8>, g: u32| { c.push(0x23); uleb(c, g as u64); };
    global(c, heap_global);
    global(c, text.top);
    c.extend_from_slice(&[0x46, 0x04, I32]); // heap_ptr == top ?
    global(c, text.start);
    c.push(0x05);
    global(c, heap_global);
    c.extend_from_slice(&[0x0B, 0x21, MARK]);
}

/// After a receive: move the text of the String fields (globals `fields`) down
/// to `mark`, in address order, and set `KEPT` to its end. Fields may share
/// bytes, as a slice does with its whole; shared bytes are kept once. Literals
/// lie below `mark` and do not move. Nothing is allocated, so this cannot fail.
fn keep_state_text(c: &mut Vec<u8>, fields: &[u32], text: StateText) {
    // (from, to): the run of bytes being kept and its new place; run_end: its old end.
    const LAST: u8 = 6;
    const LAST_FIELD: u8 = 7;
    const NEXT: u8 = 8;
    const NEXT_FIELD: u8 = 9;
    const FROM: u8 = 10;
    const RUN_END: u8 = 11;
    const TO: u8 = 12;
    const LEN: u8 = 13;
    let get = |c: &mut Vec<u8>, l: u8| c.extend_from_slice(&[0x20, l]);
    let set = |c: &mut Vec<u8>, l: u8| c.extend_from_slice(&[0x21, l]);
    let pointer = |c: &mut Vec<u8>, g: u32| { c.push(0x23); uleb(c, g as u64); c.extend_from_slice(&[0x42, 32, 0x88, 0xA7]); };
    let length = |c: &mut Vec<u8>, g: u32| { c.push(0x23); uleb(c, g as u64); c.push(0xA7); };
    let number = |c: &mut Vec<u8>, n: usize| { c.push(0x41); sleb(c, n as i64); };
    for l in [KEPT, LAST, RUN_END] { get(c, MARK); set(c, l); }
    c.extend_from_slice(&[0x41, 0x7F, 0x21, LAST_FIELD]);
    c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40]); // block, loop
    // The field with the lowest (pointer, number) after the last one. A moved
    // text only gets a lower pointer, so no field is taken twice.
    c.extend_from_slice(&[0x41, 0x7F, 0x21, NEXT, 0x41, 0x7F, 0x21, NEXT_FIELD]);
    for (k, &g) in fields.iter().enumerate() {
        length(c, g);
        c.extend_from_slice(&[0x45, 0x45]); // length != 0
        pointer(c, g); get(c, LAST); c.push(0x4B); // pointer >u last
        pointer(c, g); get(c, LAST); c.push(0x46);
        number(c, k); get(c, LAST_FIELD); c.extend_from_slice(&[0x4A, 0x71, 0x72, 0x71]); // or equal and k > last
        pointer(c, g); get(c, NEXT); c.extend_from_slice(&[0x49, 0x71, 0x04, 0x40]); // and pointer <u next
        pointer(c, g); set(c, NEXT); number(c, k); set(c, NEXT_FIELD);
        c.push(0x0B);
    }
    get(c, NEXT_FIELD);
    c.extend_from_slice(&[0x41, 0x7F, 0x46, 0x0D, 1]); // none left: done
    get(c, NEXT); set(c, LAST);
    get(c, NEXT_FIELD); set(c, LAST_FIELD);
    for (k, &g) in fields.iter().enumerate() {
        get(c, NEXT_FIELD); number(c, k); c.extend_from_slice(&[0x46, 0x04, 0x40]);
        length(c, g); set(c, LEN);
        c.push(0x0B);
    }
    // next >=u run_end: a new run starts here.
    get(c, NEXT); get(c, RUN_END); c.extend_from_slice(&[0x4F, 0x04, 0x40]);
    get(c, NEXT); set(c, FROM); get(c, NEXT); set(c, RUN_END); get(c, KEPT); set(c, TO);
    c.push(0x0B);
    // next + len >u run_end: keep the bytes that are not kept yet.
    get(c, NEXT); get(c, LEN); c.push(0x6A); get(c, RUN_END); c.extend_from_slice(&[0x4B, 0x04, 0x40]);
    get(c, KEPT); get(c, RUN_END);
    get(c, NEXT); get(c, LEN); c.push(0x6A); get(c, RUN_END); c.push(0x6B);
    c.extend_from_slice(&[0xFC, 0x0A, 0x00, 0x00]); // memory.copy, which allows overlap
    get(c, KEPT); get(c, NEXT); get(c, LEN); c.push(0x6A); get(c, RUN_END); c.extend_from_slice(&[0x6B, 0x6A]); set(c, KEPT);
    get(c, NEXT); get(c, LEN); c.push(0x6A); set(c, RUN_END);
    c.push(0x0B);
    for (k, &g) in fields.iter().enumerate() {
        get(c, NEXT_FIELD); number(c, k); c.extend_from_slice(&[0x46, 0x04, 0x40]);
        get(c, TO); get(c, NEXT); get(c, FROM); c.extend_from_slice(&[0x6B, 0x6A, 0xAD, 0x42, 32, 0x86]); // new pointer << 32
        get(c, LEN); c.extend_from_slice(&[0xAD, 0x84, 0x24]);
        uleb(c, g as u64);
        c.push(0x0B);
    }
    c.extend_from_slice(&[0x0C, 0, 0x0B, 0x0B]);
    get(c, MARK); c.push(0x24); uleb(c, text.start as u64);
}

/// After a receive: zero `[end, heap_ptr)`, then `heap_ptr = end`, where `end`
/// is `mark`, or `KEPT` rounded up to 8 if the actor has String fields.
///
/// `mark` is read before the receive, so a host that nests one
/// receive in another reclaims only the inner one. A receive that traps skips
/// this; its instance has failed and the host replaces it.
fn reclaim_receive(c: &mut Vec<u8>, heap_global: u32, gen_free: std::ops::Range<u32>, text: Option<StateText>) {
    let end = if text.is_some() { KEPT } else { MARK };
    // p = end; while (heap_ptr - p >=u 8) { i64[p] = 0; p += 8 }
    // while (p != heap_ptr) { i8[p] = 0; p += 1 }
    c.extend_from_slice(&[0x20, end, 0x21, CURSOR]);
    for (step, store) in [(8u8, &[0x42, 0, 0x37, 0, 0][..]), (1, &[0x41, 0, 0x3A, 0, 0][..])] {
        c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40, 0x23]);
        uleb(c, heap_global as u64);
        c.extend_from_slice(&[0x20, 4, 0x6B, 0x41, step, 0x49, 0x0D, 1, 0x20, 4]);
        c.extend_from_slice(store);
        c.extend_from_slice(&[0x20, 4, 0x41, step, 0x6A, 0x21, 4, 0x0C, 0, 0x0B, 0x0B]);
    }
    c.extend_from_slice(&[0x20, end]);
    if let Some(text) = text {
        c.extend_from_slice(&[0x41, 7, 0x6A, 0x41, 0x78, 0x71, 0x22, end, 0x24]); // (end + 7) & -8
        uleb(c, text.top as u64);
        c.extend_from_slice(&[0x20, end]);
    }
    c.push(0x24);
    uleb(c, heap_global as u64);
    for free in gen_free {
        // Closed generator frames in the free lists were just reclaimed.
        c.extend_from_slice(&[0x41, 0, 0x24]);
        uleb(c, free as u64);
    }
}

/// Push `(ptr: i32, len: i32)` of the packed string in local `l`.
fn str_parts(c: &mut Vec<u8>, l: u32) {
    c.push(0x20);
    uleb(c, l as u64);
    c.extend_from_slice(&[0x42, 32, 0x88, 0xA7]); // (v >> 32) as i32
    c.push(0x20);
    uleb(c, l as u64);
    c.push(0xA7); // v as i32
}

fn ptr_of(c: &mut Vec<u8>, l: u8) {
    c.extend_from_slice(&[0x20, l, 0x42, 32, 0x88, 0xA7]);
}
fn len_of(c: &mut Vec<u8>, l: u8) {
    c.extend_from_slice(&[0x20, l, 0xA7]);
}
/// `if (len t > len s) return 0`
fn guard_longer(c: &mut Vec<u8>, s: u8, t: u8) {
    len_of(c, t);
    len_of(c, s);
    c.extend_from_slice(&[0x4B, 0x04, 0x40, 0x41, 0, 0x0F, 0x0B]);
}

/// Byte-exact string helpers over `offset << 32 | len` values. `base` is
/// the function index of `S_BYTES_EQ`, which the others call.
fn string_helpers(base: u32, alloc: Option<u32>) -> Vec<(Sig, Vec<u8>, Vec<u8>)> {
    let call_eq = |c: &mut Vec<u8>| {
        c.push(0x10);
        uleb(c, base as u64);
    };
    let pred = Sig(vec![I64, I64], vec![I32]);
    let mut v = Vec::new();

    // bytes_eq(p: i32, q: i32, n: i32) -> i32; local 3 = i
    let c = vec![
        0x02, 0x40, 0x03, 0x40, // block loop
        0x20, 3, 0x20, 2, 0x4F, 0x0D, 1, // i >= n -> exit
        0x20, 0, 0x20, 3, 0x6A, 0x2D, 0, 0, // p[i]
        0x20, 1, 0x20, 3, 0x6A, 0x2D, 0, 0, // q[i]
        0x47, 0x04, 0x40, 0x41, 0, 0x0F, 0x0B, // differ -> return 0
        0x20, 3, 0x41, 1, 0x6A, 0x21, 3, 0x0C, 0, // i++; continue
        0x0B, 0x0B, 0x41, 1, 0x0B,
    ];
    v.push((Sig(vec![I32, I32, I32], vec![I32]), vec![1, 1, I32], c));

    // str_eq(a, b)
    let mut c = Vec::new();
    len_of(&mut c, 0);
    len_of(&mut c, 1);
    c.extend_from_slice(&[0x47, 0x04, 0x40, 0x41, 0, 0x0F, 0x0B]);
    ptr_of(&mut c, 0);
    ptr_of(&mut c, 1);
    len_of(&mut c, 0);
    call_eq(&mut c);
    c.push(0x0B);
    v.push((pred.clone(), vec![0], c));

    // starts_with(s, t)
    let mut c = Vec::new();
    guard_longer(&mut c, 0, 1);
    ptr_of(&mut c, 0);
    ptr_of(&mut c, 1);
    len_of(&mut c, 1);
    call_eq(&mut c);
    c.push(0x0B);
    v.push((pred.clone(), vec![0], c));

    // ends_with(s, t): compare at ptr s + len s - len t
    let mut c = Vec::new();
    guard_longer(&mut c, 0, 1);
    ptr_of(&mut c, 0);
    len_of(&mut c, 0);
    c.push(0x6A);
    len_of(&mut c, 1);
    c.push(0x6B);
    ptr_of(&mut c, 1);
    len_of(&mut c, 1);
    call_eq(&mut c);
    c.push(0x0B);
    v.push((pred.clone(), vec![0], c));

    // contains_literal(s, t); local 2 = i, tries i = 0 ..= len s - len t
    let mut c = Vec::new();
    guard_longer(&mut c, 0, 1);
    c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40, 0x20, 2]);
    len_of(&mut c, 0);
    len_of(&mut c, 1);
    c.extend_from_slice(&[0x6B, 0x4B, 0x0D, 1]); // i > len s - len t -> exit
    ptr_of(&mut c, 0);
    c.extend_from_slice(&[0x20, 2, 0x6A]);
    ptr_of(&mut c, 1);
    len_of(&mut c, 1);
    call_eq(&mut c);
    c.extend_from_slice(&[0x04, 0x40, 0x41, 1, 0x0F, 0x0B]);
    c.extend_from_slice(&[0x20, 2, 0x41, 1, 0x6A, 0x21, 2, 0x0C, 0, 0x0B, 0x0B, 0x41, 0, 0x0B]);
    v.push((pred, vec![1, 1, I32], c));

    // trim(s) -> string: Java String.trim drops chars <= U+0020 at both
    // ends; in UTF-8 those are exactly the bytes <= 0x20. locals 1 = start, 2 = end
    let mut c = Vec::new();
    ptr_of(&mut c, 0);
    c.extend_from_slice(&[0x22, 1]);
    len_of(&mut c, 0);
    c.extend_from_slice(&[0x6A, 0x21, 2]);
    c.extend_from_slice(&[
        0x02, 0x40, 0x03, 0x40, 0x20, 1, 0x20, 2, 0x4F, 0x0D, 1, // start >= end
        0x20, 1, 0x2D, 0, 0, 0x41, 0x20, 0x4B, 0x0D, 1, // byte > ' ' -> stop
        0x20, 1, 0x41, 1, 0x6A, 0x21, 1, 0x0C, 0, 0x0B, 0x0B,
    ]);
    c.extend_from_slice(&[
        0x02, 0x40, 0x03, 0x40, 0x20, 2, 0x20, 1, 0x4D, 0x0D, 1, // end <= start
        0x20, 2, 0x41, 1, 0x6B, 0x2D, 0, 0, 0x41, 0x20, 0x4B, 0x0D, 1, // byte before end > ' '
        0x20, 2, 0x41, 1, 0x6B, 0x21, 2, 0x0C, 0, 0x0B, 0x0B,
    ]);
    c.extend_from_slice(&[
        0x20, 1, 0xAD, 0x42, 32, 0x86, // (start as i64) << 32
        0x20, 2, 0x20, 1, 0x6B, 0xAD, 0x84, // | (end - start)
        0x0B,
    ]);
    v.push((Sig(vec![I64], vec![I64]), vec![1, 2, I32], c));

    // concat(a, b) -> string; locals 2 = p, 3 = i, 4 = len a, 5 = len b.
    // Without a heap (no concatenation in the program) the body only traps.
    let mut c = Vec::new();
    if let Some(alloc) = alloc {
        len_of(&mut c, 0);
        c.extend_from_slice(&[0x21, 4]);
        len_of(&mut c, 1);
        c.extend_from_slice(&[0x21, 5]);
        // p = alloc((la + lb + 7) & -8): keep the bump pointer 8-aligned for objects
        c.extend_from_slice(&[0x20, 4, 0x20, 5, 0x6A, 0x41, 7, 0x6A, 0x41, 0x78, 0x71, 0x10]);
        uleb(&mut c, alloc as u64);
        c.extend_from_slice(&[0x21, 2]);
        for (src, dst_extra) in [(0u8, false), (1u8, true)] {
            let lim = if src == 0 { 4 } else { 5 };
            c.extend_from_slice(&[0x41, 0, 0x21, 3, 0x02, 0x40, 0x03, 0x40, 0x20, 3, 0x20, lim, 0x4F, 0x0D, 1]);
            c.extend_from_slice(&[0x20, 2]);
            if dst_extra {
                c.extend_from_slice(&[0x20, 4, 0x6A]);
            }
            c.extend_from_slice(&[0x20, 3, 0x6A]);
            ptr_of(&mut c, src);
            c.extend_from_slice(&[0x20, 3, 0x6A, 0x2D, 0, 0, 0x3A, 0, 0]); // dst[i] = src[i]
            c.extend_from_slice(&[0x20, 3, 0x41, 1, 0x6A, 0x21, 3, 0x0C, 0, 0x0B, 0x0B]);
        }
        c.extend_from_slice(&[0x20, 2, 0xAD, 0x42, 32, 0x86, 0x20, 4, 0x20, 5, 0x6A, 0xAD, 0x84, 0x0B]);
    } else {
        c.extend_from_slice(&[0x00, 0x0B]);
    }
    v.push((Sig(vec![I64, I64], vec![I64]), vec![1, 4, I32], c));

    // cmp(a, b) -> int: sign of Java String.compareTo. UTF-8 byte order is
    // code point order; UTF-16 order differs only between a supplementary
    // character (UTF-8 lead >= 0xF0) and U+E000..U+FFFF (lead 0xEE/0xEF),
    // so that case flips. locals 2 = n, 3 = i, 4 = lead a, 5 = lead b, 6 = k
    let byte_at = |c: &mut Vec<u8>, s: u8, l: u8| {
        ptr_of(c, s);
        c.extend_from_slice(&[0x20, l, 0x6A, 0x2D, 0, 0]);
    };
    let k32 = |c: &mut Vec<u8>, v: i64| {
        c.push(0x41);
        sleb(c, v);
    };
    let mut c = Vec::new();
    len_of(&mut c, 0);
    len_of(&mut c, 1);
    len_of(&mut c, 0);
    len_of(&mut c, 1);
    c.extend_from_slice(&[0x49, 0x1B, 0x21, 2]); // n = min(la, lb)
    c.extend_from_slice(&[0x02, 0x40, 0x03, 0x40, 0x20, 3, 0x20, 2, 0x4F, 0x0D, 1]);
    byte_at(&mut c, 0, 3);
    byte_at(&mut c, 1, 3);
    c.extend_from_slice(&[0x47, 0x0D, 1, 0x20, 3, 0x41, 1, 0x6A, 0x21, 3, 0x0C, 0, 0x0B, 0x0B]);
    // equal prefix of length n: the shorter string is smaller
    c.extend_from_slice(&[0x20, 3, 0x20, 2, 0x46, 0x04, 0x40]);
    len_of(&mut c, 0);
    len_of(&mut c, 1);
    c.extend_from_slice(&[0x49, 0x04, 0x40, 0x42, 0x7F, 0x0F, 0x0B]);
    len_of(&mut c, 0);
    len_of(&mut c, 1);
    c.extend_from_slice(&[0x4B, 0x04, 0x40, 0x42, 1, 0x0F, 0x0B, 0x42, 0, 0x0F, 0x0B]);
    // k = start of the character holding byte i (shared prefix, so the same in both)
    c.extend_from_slice(&[0x20, 3, 0x21, 6, 0x02, 0x40, 0x03, 0x40, 0x20, 6, 0x45, 0x0D, 1]);
    byte_at(&mut c, 0, 6);
    k32(&mut c, 0xC0);
    c.push(0x71);
    k32(&mut c, 0x80);
    c.extend_from_slice(&[0x47, 0x0D, 1, 0x20, 6, 0x41, 1, 0x6B, 0x21, 6, 0x0C, 0, 0x0B, 0x0B]);
    byte_at(&mut c, 0, 6);
    c.extend_from_slice(&[0x21, 4]);
    byte_at(&mut c, 1, 6);
    c.extend_from_slice(&[0x21, 5]);
    for (x, y) in [(4u8, 5u8), (5, 4)] {
        c.extend_from_slice(&[0x20, x]);
        k32(&mut c, 0xF0);
        c.extend_from_slice(&[0x4F, 0x20, y]);
        k32(&mut c, 0xEE);
        c.extend_from_slice(&[0x4F, 0x71, 0x20, y]);
        k32(&mut c, 0xF0);
        c.extend_from_slice(&[0x49, 0x71]);
    }
    c.push(0x72); // flip?
    c.extend_from_slice(&[0x04, I64, 0x42, 1, 0x42, 0x7F]);
    byte_at(&mut c, 0, 3);
    byte_at(&mut c, 1, 3);
    c.extend_from_slice(&[0x49, 0x1B, 0x05, 0x42, 0x7F, 0x42, 1]);
    byte_at(&mut c, 0, 3);
    byte_at(&mut c, 1, 3);
    c.extend_from_slice(&[0x49, 0x1B, 0x0B, 0x0B]);
    v.push((Sig(vec![I64, I64], vec![I64]), vec![1, 5, I32], c));
    debug_assert_eq!(v.len() as u32, STRING_HELPERS);
    v
}

fn locals_decl(types: &[Type]) -> Vec<u8> {
    let mut groups: Vec<(u32, u8)> = Vec::new();
    for t in types {
        let b = vt(*t).expect("value local");
        match groups.last_mut() {
            Some((n, ty)) if *ty == b => *n += 1,
            _ => groups.push((1, b)),
        }
    }
    let mut out = Vec::new();
    uleb(&mut out, groups.len() as u64);
    for (n, t) in groups {
        uleb(&mut out, n as u64);
        out.push(t);
    }
    out
}

pub(crate) fn emit_durable_scalar(p: &TProgram, index: u32) -> Vec<u8> {
    emit_inner(p, EmitProfile { scalar_export: Some(("atto_durable_transition_v1", index)), ..Default::default() })
}

pub fn emit(p: &TProgram) -> Vec<u8> {
    emit_inner(p, EmitProfile::default())
}

/// Only called after the compiler's narrow checked mobile admission (#1199).
pub(crate) fn emit_mobile_counter(p: &TProgram, index: u32) -> Vec<u8> {
    emit_inner(p, EmitProfile { scalar_export: Some(("atto_mobile_counter_step_v1", index)), ..Default::default() })
}

/// Called only after the closed scalar mobile profile admission (#1185).
pub(crate) fn emit_mobile_step(p: &TProgram, index: u32) -> Vec<u8> {
    emit_inner(p, EmitProfile { scalar_export: Some(("atto_mobile_step_v1", index)), ..Default::default() })
}

pub(crate) fn emit_checked_task_wakes(p: &TProgram) -> Vec<u8> {
    emit_inner(p, EmitProfile { checked_wakes: true, ..Default::default() })
}

/// Closed synchronous scalar ABI with an explicitly provisioned, fixed 64 KiB
/// private memory. No allocator, imports, actor/task ABI or source rewriting.
pub(crate) fn emit_private_scalar_memory_v1(p: &TProgram) -> Result<Vec<u8>, &'static str> {
    if p.funcs.is_empty() || p.main as usize >= p.funcs.len()
        || p.heap || p.strings || !p.data.is_empty() || !p.globals.is_empty()
        || !p.actors.is_empty() || !p.generators.is_empty() || !p.tasks.is_empty()
        || p.task_main || p.guest_eh || p.raise_tag || p.catch_depth
        || !p.imports.is_empty() {
        return Err("closed synchronous scalar program required");
    }
    let entry = &p.funcs[p.main as usize];
    if !entry.params.is_empty() || entry.ret != Type::Int {
        return Err("entry must be () -> int");
    }
    let bytes = emit_inner(p, EmitProfile { private_scalar_memory: true, ..Default::default() });
    if bytes.len() > MAX_OUTPUT { return Err("artifact exceeds output limit"); }
    Ok(bytes)
}

/// Closed sequence profile uses the existing signed refinement helper.
/// The typed source lane admits no division, heap, or unchecked addressing.
pub(crate) fn emit_checked_range_program(p: &TProgram) -> Vec<u8> {
    assert_eq!(p.funcs.len(),3);
    assert_eq!(p.funcs[2].params,vec![Type::Int]);
    assert_eq!(p.funcs[2].ret,Type::Void);
    emit_inner(p, EmitProfile { quantity_division: true, sequence_runner: Some(2), ..Default::default() })
}

/// Only the checked immutable quantity profile enables integer division.
pub(crate) fn emit_quantity_program(p: &TProgram) -> Vec<u8> {
    emit_inner(p, EmitProfile { quantity_division: true, ..Default::default() })
}

/// Experimental function-entry instrumentation for the checked synchronous
/// scalar Wasm profile. This API works on the same typed IR as ordinary
/// emission, not on re-written source or JIT patches. No semantic/full
/// coverage claim; the compiler driver must bind slots to the exact artifact
/// and compiler facts before importing qualification evidence.
pub fn emit_function_coverage(p: &TProgram) -> Result<Vec<u8>, &'static str> {
    if p.funcs.is_empty() || p.funcs.len() > 4096 || p.main as usize >= p.funcs.len()
        || p.heap || p.strings || !p.data.is_empty() || !p.globals.is_empty()
        || !p.actors.is_empty() || !p.generators.is_empty() || !p.tasks.is_empty()
        || p.task_main || p.guest_eh || p.raise_tag || p.catch_depth
        || !p.imports.is_empty() {
        return Err("function coverage pilot supports checked synchronous scalar modules only");
    }
    let bytes = emit_inner(p, EmitProfile { function_coverage: true, ..Default::default() });
    if bytes.len() > MAX_OUTPUT { return Err("coverage artifact exceeds output limit"); }
    Ok(bytes)
}

/// Stack-neutral saturating i32 hit. MAX is an explicit loss sentinel.
/// Single Wasm instance executes synchronously; no atomics or GC needed.
fn coverage_hit(code: &mut Vec<u8>, slot: u32) {
    code.push(0x23); uleb(code, slot as u64); // global.get
    code.extend_from_slice(&[0x41, 0x7f, 0x47, 0x04, 0x40]); // const -1; ne; if void
    code.push(0x23); uleb(code, slot as u64);
    code.extend_from_slice(&[0x41, 1, 0x6a, 0x24]); // const 1; add; global.set
    uleb(code, slot as u64);
    code.push(0x0b);
}

fn checked_div_body() -> (Sig, Vec<u8>, Vec<u8>) {
    // Test zero before the signed MIN/-1 overflow case, then perform actual div_s.
    let mut c = vec![0x20, 1, 0x50, 0x04, 0x40];
    arith_fault(&mut c, PANIC_DIV_ZERO);
    c.extend_from_slice(&[0x0B, 0x20, 0, 0x42]);
    sleb(&mut c, i64::MIN);
    c.extend_from_slice(&[0x51, 0x20, 1, 0x42, 0x7f, 0x51, 0x71, 0x04, 0x40]);
    arith_fault(&mut c, PANIC_OVERFLOW);
    c.extend_from_slice(&[0x0B, 0x20, 0, 0x20, 1, 0x7f, 0x0B]);
    (Sig(vec![I64, I64], vec![I64]), vec![0], c)
}

// Wasm rem_s is defined for MIN/-1; only zero is a fault.
// Euclidean correction uses r+b or r-b, never abs(MIN).
fn named_remainder_body(modulo: bool) -> (Sig, Vec<u8>, Vec<u8>) {
    let mut c = vec![0x20, 1, 0x50, 0x04, 0x40]; // if divisor == 0
    arith_fault(&mut c, PANIC_DIV_ZERO);
    c.extend_from_slice(&[0x0b, 0x20, 0, 0x20, 1, 0x81]); // i64.rem_s
    if modulo {
        c.extend_from_slice(&[0x21, 2, 0x20, 2, 0x42, 0, 0x53, 0x04, I64]); // r < 0
        c.extend_from_slice(&[0x20, 1, 0x42, 0, 0x53, 0x04, I64]); // b < 0
        c.extend_from_slice(&[0x20, 2, 0x20, 1, 0x7d, 0x05, 0x20, 2, 0x20, 1, 0x7c, 0x0b]);
        c.extend_from_slice(&[0x05, 0x20, 2, 0x0b]);
    }
    c.push(0x0b);
    (Sig(vec![I64, I64], vec![I64]), if modulo { vec![1, 1, I64] } else { vec![0] }, c)
}

fn refinement_check_body() -> (Sig, Vec<u8>, Vec<u8>) {
    // local 0: value; 1: minimum; 2: maximum. Signed comparisons.
    let mut c = vec![0x20,0,0x20,1,0x53,0x20,0,0x20,2,0x55,0x72,0x04,0x40];
    c.extend_from_slice(&[0x20,3,0x24,0,0x00]);
    c.extend_from_slice(&[0x0b,0x20,0,0x0b]);
    (Sig(vec![I64,I64,I64,I32],vec![I64]),vec![0],c)
}
// First current-main forward-port slice: no checker or ownership semantic
// changes. A completed typed ordinary class getter is a nonrecursive leaf;
// it cannot allocate, write, escape, throw, park or issue a host call.
// A legacy consuming formal is still consumed by the checker, even though
// its machine-level transfer is elided. Existing checked method receivers
// are also eligible. Do not infer borrowed/default ownership from this proof.
fn verified_class_getter(f: &crate::check::TFunc) -> Option<(Type, Type, u32)> {
    let [owner @ Type::Class(_)] = f.params.as_slice() else { return None };
    if !f.locals.is_empty() || !matches!(f.ret, Type::Int | Type::Bool | Type::Float) {
        return None;
    }
    let [TStmt::Return(Some(TE { e: TExpr::FieldGet { obj, offset }, ty }))] =
        f.body.as_slice() else { return None };
    if *ty != f.ret || obj.ty != *owner || !matches!(&obj.e, TExpr::Local(0)) {
        return None;
    }
    Some((*owner, *ty, *offset))
}

pub(crate) fn emit_host_backed_task(p:&TProgram)->Vec<u8>{
    emit_inner(p, EmitProfile { host_task: true, ..Default::default() })
}
/// Opt-in emission profile; the default is the ordinary browser artifact.
#[derive(Default)]
struct EmitProfile {
    startup: Option<(crate::actor_init::Plan,u32)>,
    quantity_division: bool,
    function_coverage: bool,
    sequence_runner: Option<u32>,
    /// Single admitted scalar step callable, exported under a versioned name.
    scalar_export: Option<(&'static str, u32)>,
    host_task: bool,
    checked_wakes: bool,
    private_scalar_memory: bool,
}

/// Whether the program uses any of `kinds` and so needs their helpers.
fn uses_builtin(p: &TProgram, kinds: &[Builtin]) -> bool {
    let named = |e: &TE| matches!(&e.e, TExpr::Builtin(kind, _, _) if kinds.contains(kind));
    let in_expr = |e: &TE| crate::check::any_in(e, &named);
    let in_stmts = |body: &[TStmt]| crate::check::any_in_stmts(body, &named);
    p.funcs.iter().any(|f| in_stmts(&f.body))
        || p.actors.iter().any(|a| a.inits.iter().any(|(_, e)| in_expr(e)))
        || p.generators.iter().any(|g| g.steps.iter().any(|s| match s {
            TGenStep::Yield(e) | TGenStep::Set { value: e, .. } | TGenStep::Guard { condition: e, .. } => in_expr(e),
            TGenStep::Delegate { .. } | TGenStep::CountTo { .. } | TGenStep::Jump { .. } | TGenStep::Done => false,
        }))
        || p.tasks.iter().any(|t| t.steps.iter().any(|s| match s {
            crate::check::TTaskStep::Run(body) => in_stmts(body),
            crate::check::TTaskStep::Guard { condition, .. } => in_expr(condition),
            crate::check::TTaskStep::Return(Some(e)) => in_expr(e),
            crate::check::TTaskStep::Suspend(op) => crate::check::suspend_operands(op).into_iter().any(in_expr),
            crate::check::TTaskStep::Jump { .. } | crate::check::TTaskStep::Receive { .. } |
            crate::check::TTaskStep::Return(None) | crate::check::TTaskStep::Unreachable => false,
        }))
}

pub(crate) fn emit_actor_startup(p:&TProgram,plan:crate::actor_init::Plan,start:u32)->Vec<u8>{
    emit_inner(p,EmitProfile {startup:Some((plan,start)),..Default::default()})
}

fn emit_inner(p: &TProgram, profile: EmitProfile) -> Vec<u8> {
    let mut init_params=vec![I32];
    if let Some((plan,_))=&profile.startup {init_params.resize(1+plan.slots,I64);}
    let EmitProfile { startup, quantity_division, function_coverage, sequence_runner, scalar_export, host_task, checked_wakes, private_scalar_memory } = profile;
    // Private panic tag after throw (0) and raise (1); see `panic`.
    let panic_tag = has_panic_cleanup(p).then(|| 1 + u32::from(p.raise_tag));
    let _panic_scope = PanicTagScope::enter(panic_tag);
    let coverage_count = if function_coverage { p.funcs.len() as u32 } else { 0 };
    // Pilot admission excludes all other optional globals except panic and
    // recursion depth; counters precede the latter.
    let coverage_base = 1u32;
    let heap_global = HEAP_GLOBAL;
    let str_base = if p.heap { H_ALLOC + 1 } else { H_ALLOC };
    let base_helpers = str_base + if p.strings { STRING_HELPERS } else { 0 };
    // Preserve the exact old helper/function indices when neither operation is used.
    let uses_named = uses_builtin(p, &[Builtin::IntRem, Builtin::IntMod]);
    let uses_division = uses_builtin(p, &[Builtin::IntDiv]);
    let after_quantity = base_helpers + 2 * u32::from(quantity_division);
    let after_remainder = after_quantity + 2 * u32::from(uses_named);
    let after_named = after_remainder + u32::from(uses_division);
    let arith = p.arith_errors.map(|errors|
        ArithFault { errors, func: p.imports.len() as u32 + after_named });
    let _arith_scope = ArithFaultScope::enter(arith);
    let arith_records = matches!(p.arith_errors, Some(ArithErrors::Records(_)));
    let helper_count = after_named + u32::from(arith_records);
    let gen_free_count = if p.generators.is_empty() {
        0
    } else {
        generator_runtime::frame_class_count(p)
    };
    let task_free_count = if p.tasks.is_empty() {
        0
    } else {
        task_runtime::task_class_count(p)
    };
    let layout = Layout {
        imports: p.imports.clone(),
        class_getters: if p.actors.is_empty() && p.generators.is_empty() && !p.guest_eh {
            p.funcs.iter().map(verified_class_getter).collect()
        } else {
            vec![None; p.funcs.len()]
        },
        helpers: helper_count,
        named_remainder: uses_named.then_some(after_quantity),
        named_division: uses_division.then_some(after_remainder),
        quantity_div: quantity_division.then_some(base_helpers),
        refinement_check: quantity_division.then_some(base_helpers + 1),
        // Same order as the function name section: imports, helpers, source
        // functions, generator/actor/task runtimes, coverage probes.
        mixed_base: p.imports.len() as u32 + helper_count
            + p.funcs.len() as u32 + 4 * u32::from(!p.generators.is_empty())
            + 2 * u32::from(!p.actors.is_empty())
            + (if p.tasks.is_empty() { 0 } else { task_runtime::runtime_names(p, checked_wakes).len() as u32 })
            + (state_records::names(p).len() + byte_mail::names(p).len()) as u32 + coverage_count,
        state_records_base: p.imports.len() as u32 + helper_count
            + p.funcs.len() as u32 + 4 * u32::from(!p.generators.is_empty())
            + 2 * u32::from(!p.actors.is_empty())
            + (if p.tasks.is_empty() { 0 } else { task_runtime::runtime_names(p, checked_wakes).len() as u32 }),
        byte_mail_base: p.imports.len() as u32 + helper_count
            + p.funcs.len() as u32 + 4 * u32::from(!p.generators.is_empty())
            + 2 * u32::from(!p.actors.is_empty())
            + (if p.tasks.is_empty() { 0 } else { task_runtime::runtime_names(p, checked_wakes).len() as u32 })
            + state_records::names(p).len() as u32,
        mail_sends: byte_mail::sends(p),
        heap_limit: byte_mail::heap_end(p) - if p.tasks.is_empty() { 0 } else { task_runtime::TASK_BITMAP_BYTES },
        mixed_used: std::cell::Cell::new(false),
        str_base,
        state_base: 1 + u32::from(p.heap),
        coverage_rank: crate::coverage_export::emission_plan(p.globals.len()),
        gen_free_base: (gen_free_count > 0).then_some(
            1 + u32::from(p.heap) + p.globals.len() as u32
        ),
        gen_free_count,
        gen_first_func: p.funcs.len() as u32,
        catch_depth: p.catch_depth.then_some(
            1 + u32::from(p.heap) + p.globals.len() as u32 + gen_free_count
        ),
        raise_tag: p.raise_tag,
        panic_tag,
        task_globals: (!p.tasks.is_empty()).then(|| {
            let base = 1 + u32::from(p.heap) + p.globals.len() as u32
                + gen_free_count + u32::from(p.catch_depth);
            (base, base + 1, base + 2)
        }),
        task_free_count,
        task_first_func: p.funcs.len() as u32
            + if p.generators.is_empty() { 0 } else { 4 }
            + if p.actors.is_empty() { 0 } else { 2 },
    };
    let has_tasks = !p.tasks.is_empty();
    let mut types = Types(Vec::new());

    let mut import_sec = Vec::new();
    uleb(&mut import_sec, p.imports.len() as u64 + u64::from(host_task));
    for imp in &p.imports {
        let sig = match imp {
            Import::PrintI64 => Sig(vec![I64], vec![]),
            Import::PrintBool => Sig(vec![I32], vec![]),
            Import::PrintStr => Sig(vec![I32, I32], vec![]),
            Import::PrintNewline => Sig(vec![], vec![]),
            Import::PrintF64 => Sig(vec![F64], vec![]),
            Import::ActorSpawn => Sig(init_params.clone(), vec![I32]),
            Import::ActorSend | Import::ActorSendBytes => Sig(vec![I32, I64], vec![]),
            Import::StateRegister => Sig(vec![I32], vec![]),
            Import::StateEnter => Sig(vec![I32, I32], vec![I64]),
            Import::StateLeave => Sig(vec![I64], vec![]),
            Import::TraceSpanBegin => Sig(vec![I32, I32], vec![I64]),
            Import::TraceSpanEnd => Sig(vec![I64], vec![]),
        };
        name(&mut import_sec, "atto");
        name(&mut import_sec, if startup.is_some() && matches!(imp,Import::ActorSpawn) {"actor_spawn_init"} else {imp.name()});
        import_sec.push(0x00);
        uleb(&mut import_sec, types.idx(sig) as u64);
    }

    if host_task {
        name(&mut import_sec,"atto");
        name(&mut import_sec,"task_backing_memory");
        import_sec.extend([0x02,0x01]); // memory, fixed min/max, unshared
        uleb(&mut import_sec,HEAP_PAGES as u64);
        uleb(&mut import_sec,HEAP_PAGES as u64);
    }
    let mut func_types = Vec::new();
    let mut bodies = Vec::new();
    let mut helpers = helper_bodies();
    if p.heap {
        helpers.push(alloc_body(heap_global, i64::from(layout.heap_limit)));
    }
    if p.strings {
        let alloc = p.heap.then(|| layout.helper(H_ALLOC));
        helpers.extend(string_helpers(layout.str_helper(S_BYTES_EQ), alloc));
    }
    if quantity_division { helpers.push(checked_div_body()); helpers.push(refinement_check_body()); }
    if uses_named { helpers.push(named_remainder_body(false)); helpers.push(named_remainder_body(true)); }
    if uses_division { helpers.push(checked_div_body()); }
    if arith_records { helpers.push(arith_error_body(layout.helper(H_ALLOC))); }
    debug_assert_eq!(helpers.len() as u32, helper_count);
    for (sig, locals, code) in helpers {
        func_types.push(types.idx(sig));
        let mut b = locals;
        b.extend(code);
        bodies.push(b);
    }
    let main_void = p.funcs[p.main as usize].ret == Type::Void;
    let mut fn_meta: Vec<FnMeta> = Vec::with_capacity(p.funcs.len());
    for (i, f) in p.funcs.iter().enumerate() {
        let task = p.tasks.iter().find(|t| t.function == i as u32);
        let is_void_main = i as u32 == p.main && main_void && !p.task_main;
        let state_hooks = p.imports.contains(&Import::StateEnter);
        if let Some(task) = task {
            // resume_k() -> i32: params and locals all live in frame slots.
            func_types.push(types.idx(Sig(vec![], vec![I32])));
            let mut slots = f.params.clone();
            slots.extend(f.locals.iter().copied());
            let mut locals = slots.clone();
            if state_hooks { locals.push(Type::Int); }
            let base = locals.len() as u32;
            locals.extend([Type::Bool, Type::Bool, Type::Bool, Type::Bool]);
            // Reusable per-turn scalar staging, never part of the persisted frame.
            locals.extend(std::iter::repeat(Type::Int).take(task_runtime::max_child_args(task)));
            let mut e = Emit {
                l: &layout,
                code: locals_decl(&locals),
                frames: Vec::new(),
                void_main: false,
                active_iterators: Vec::new(),
                state_ticket_slot: state_hooks.then_some(slots.len() as u32),
                shift_slot: locals.len() as u32,
                shift_used: false,
                state_write_depth: 0,
                uw: None,
                in_recover: false,
                calls: Vec::new(),
                landings: Vec::new(),
            };
            task_runtime::resume_body(&mut e, p, task, &slots,
                task_runtime::ResumeLocals { fp: base, pc: base + 1, fuel: base + 2, child: base + 3, args: base + 4 });
            e.op(0x0B);
            e.finish_shift_local(&mut locals);
            fn_meta.push(FnMeta {
                body: bodies.len(),
                decl_len: locals_decl(&locals).len(),
                locals: locals.clone(),
                params: 0,
                calls: std::mem::take(&mut e.calls),
                landings: std::mem::take(&mut e.landings),
            });
            bodies.push(e.code);
            continue;
        }
        let params: Vec<u8> = f.params.iter().map(|t| vt(*t).unwrap()).collect();
        let results: Vec<u8> = if is_void_main { vec![I64] } else { vt(f.ret).into_iter().collect() };
        func_types.push(types.idx(Sig(params, results)));
        // Reserve one host-ticket local only in state-enabled modules.
        // The ticket never reaches user source or escapes into other methods.
        let mut locals = f.locals.clone();
        if state_hooks { locals.push(Type::Int); }
        let mut e = Emit {
            l: &layout,
            code: locals_decl(&locals),
            frames: Vec::new(),
            void_main: is_void_main,
            active_iterators: Vec::new(),
            state_ticket_slot: state_hooks.then_some((f.params.len()+f.locals.len()) as u32),
            shift_slot: (f.params.len() + locals.len()) as u32,
            shift_used: false,
            state_write_depth: 0,
            uw: None,
            in_recover: false,
            calls: Vec::new(),
            landings: Vec::new(),
        };
        if function_coverage { coverage_hit(&mut e.code, coverage_base + i as u32); }
        if let Some(order)=startup.as_ref().and_then(|(plan,_)|plan.site(&f.name)) {
            e.i32c(0);
            for slot in 0..order.len() {
                e.get(order.iter().position(|k|*k==slot).unwrap() as u32);
            }
            e.call(layout.import(Import::ActorSpawn));
            e.op(0x0f);
        } else if let Some(gen_id) = p.generators.iter().position(|g| g.function == i as u32) {
            // Creator is lazy: allocate a 56-byte checked continuation frame
            // and return its generation-fenced handle. No body runs here.
            e.i32c(gen_id as i32);
            if f.params.len() == 1 { e.get(0); }
            else { e.i64c(0); }
            e.call(layout.func(layout.gen_first_func));
            e.op(0x0F); // return the generation-fenced handle; never hit unreachable
        } else if let Some(TStmt::UnwindFrame { ret, saved, msg, kind, pending }) = f.body.first() {
            e.uw = Some((*ret, *saved, *msg, *kind, *pending));
            e.unwind_body(&f.body, is_void_main, f.ret);
        } else {
            e.stmts(&f.body);
        }
        if e.uw.is_some() {
            // unwind_body left the snapshotted result on the stack
        } else if is_void_main {
            e.i64c(0);
        } else if f.ret != Type::Void {
            e.op(0x00); // unreachable: definite-return analysis proved every path returns
        }
        e.op(0x0B);
        e.finish_shift_local(&mut locals);
        fn_meta.push(FnMeta {
            body: bodies.len(),
            decl_len: locals_decl(&locals).len(),
            locals: locals.clone(),
            params: f.params.len() as u32,
            calls: std::mem::take(&mut e.calls),
            landings: std::mem::take(&mut e.landings),
        });
        bodies.push(e.code);
    }

    // Logical stack quota (spec chapter 25): only calls on a recursive cycle
    // can grow the stack without a static bound, so only those are counted.
    // Programs without recursion keep byte-identical output.
    let depth_global = 1 + u32::from(p.heap) + p.globals.len() as u32
        + layout.gen_free_count + u32::from(p.catch_depth)
        + 2 * u32::from(has_tasks) + layout.task_free_count + coverage_count;
    let depth_used = bound_recursive_calls(&mut bodies, &fn_meta, depth_global);

    // Runtime ops after source functions preserve every existing index.
    if !p.generators.is_empty() {
        for (sig, code) in generator_runtime::bodies(p, &layout) {
            func_types.push(types.idx(sig));
            bodies.push(code);
        }
    }

    let after_depth = depth_global + u32::from(depth_used);
    let state_text = has_state_text(p).then(|| StateText { start: after_depth, top: after_depth + 1 });
    let suspending_receive = task_runtime::has_suspending_receive(p);
    let receive_cells = suspending_receive.then(|| {
        let first = after_depth + if state_text.is_some() { 2 } else { 0 };
        task_runtime::ReceiveCells { generation: first, live: first + 1, mark: first + 2 }
    });

    // actor_init(type) / actor_receive(type, value, sequence) dispatchers
    let has_actors = !p.actors.is_empty();
    let actor_init_idx = layout.func(p.funcs.len() as u32
        + if p.generators.is_empty() { 0 } else { 4 });
    if has_actors {
        func_types.push(types.idx(Sig(init_params.clone(), vec![])));
        // A first value that is a record needs a local.
        let mut init_locals: Vec<Type> = p.actors.iter().flat_map(|a| a.init_locals.iter().copied()).collect();
        assert!(startup.is_none() || init_locals.is_empty(), "start values fill int fields only");
        let mut e = Emit {
            l: &layout,
            code: locals_decl(&init_locals),
            frames: Vec::new(),
            void_main: false,
            active_iterators: Vec::new(),
            state_ticket_slot: None,
            shift_slot: (init_params.len() + init_locals.len()) as u32,
            shift_used: false,
            state_write_depth: 0,
            uw: None,
            in_recover: false,
            calls: Vec::new(),
            landings: Vec::new(),
        };
        for (ai, a) in p.actors.iter().enumerate() {
            e.code.extend_from_slice(&[0x20, 0]);
            e.i32c(ai as i32);
            e.op(0x46);
            e.open(0x04, 0x40, Frame::Other);
            for (g, init) in &a.inits {
                if let Some((plan,start))=&startup {
                    for i in 1..=plan.slots { e.get(i as u32); }
                    e.call(layout.func(*start));
                    e.global_set(layout.state_base+g);
                } else {
                    e.stmt(&TStmt::GlobalSet(*g, init.clone()));
                }
            }
            e.op(0x0F);
            e.close();
        }
        e.op(0x00); // unknown actor type
        e.op(0x0B);
        e.finish_shift_local(&mut init_locals);
        bodies.push(e.code);

        func_types.push(types.idx(Sig(vec![I32, I64, I64], vec![])));
        let reclaim = reclaims_after_receive(p);
        let mut c = if state_text.is_some() { vec![1, 11, I32] } else if reclaim { vec![1, 2, I32] } else { vec![0] };
        if let Some(text) = state_text {
            mark_before_state_text(&mut c, heap_global, text);
        } else if reclaim {
            c.push(0x23);
            uleb(&mut c, heap_global as u64);
            c.extend_from_slice(&[0x21, 3]); // mark = heap_ptr
        }
        if depth_used {
            // Each receive invocation starts its own logical stack at depth 0.
            c.extend_from_slice(&[0x41, 0, 0x24]);
            uleb(&mut c, depth_global as u64);
        }
        for (ai, a) in p.actors.iter().enumerate() {
            // A receive that can suspend starts with atto_actor_receive.
            if let Some(r) = a.receive.filter(|_| task_runtime::receive_task(p, a).is_none()) {
                c.extend_from_slice(&[0x20, 0, 0x41]);
                sleb(&mut c, ai as i64);
                c.extend_from_slice(&[0x46, 0x04, 0x40]); // actor type match

                // ActorMail.sequence is a nonnegative FIFO admission index.
                // Even a foreign host must not forge a negative sequence.
                // local.get 2; i64.const 0; i64.lt_s; if; unreachable; end.
                c.extend_from_slice(&[0x20, 2, 0x42, 0, 0x53, 0x04, 0x40, 0x00, 0x0B]);

                // The i64 mail transport is untagged. Only 0 and 1 are bools
                // and only the numbers of its variants are an enum; anything
                // else is a forged, ill-typed host message.
                if let Some(values) = a.payload_values {
                    c.extend_from_slice(&[0x20, 1, 0x42]);
                    sleb(&mut c, i64::from(values));
                    c.extend_from_slice(&[0x5A, 0x04, 0x40, 0x00, 0x0B]); // value >=u values: unreachable
                }

                let mut e = state_emit(&layout, 0);
                byte_mail::receive(&mut e, p, a, 1);
                c.extend(e.code);
                c.extend_from_slice(if matches!(a.payload, Type::Data(_)) { &[0x20, 1, 0xA7] } else { &[0x20, 1] });
                c.extend_from_slice(&[0x20, 2, 0x10]);
                uleb(&mut c, layout.func(r) as u64);
                if reclaim {
                    if let Some(text) = state_text {
                        keep_state(&mut c, p, &layout, std::iter::once(a), text);
                    }
                    let free = layout.gen_free_base.unwrap_or(0);
                    reclaim_receive(&mut c, heap_global, free..free + layout.gen_free_count, state_text);
                }
                c.extend_from_slice(&[0x0F, 0x0B]);
            }
        }
        c.extend_from_slice(&[0x00, 0x0B]); // unknown actor type
        bodies.push(c);
    }
    // Task runtime ops come last, so every pre-existing index is unchanged.
    if has_tasks {
        for (sig, code) in task_runtime::bodies(p, &layout, checked_wakes, receive_cells, state_text) {
            func_types.push(types.idx(sig));
            bodies.push(code);
        }
    }

    if keeps_state_records(p) {
        assert_eq!(layout.state_records_base, p.imports.len() as u32 + func_types.len() as u32);
        for (sig, code) in state_records::bodies(p, &layout) {
            func_types.push(types.idx(sig));
            bodies.push(code);
        }
    }

    if byte_mail::used(p) {
        assert_eq!(layout.byte_mail_base, p.imports.len() as u32 + func_types.len() as u32);
        for (sig, code) in byte_mail::bodies(p, &layout) {
            func_types.push(types.idx(sig));
            bodies.push(code);
        }
    }

    // Export getters, never writable coverage globals. All original function
    // indices remain unchanged; the added getters cannot call source code.
    let coverage_getter_base = p.imports.len() as u32 + func_types.len() as u32;
    for i in 0..coverage_count {
        func_types.push(types.idx(Sig(vec![], vec![I32])));
        let mut code=vec![0,0x23]; // no locals; global.get
        uleb(&mut code,(coverage_base+i) as u64);
        code.push(0x0b);
        bodies.push(code);
    }

    if layout.mixed_used.get() {
        assert_eq!(layout.mixed_base, p.imports.len() as u32 + func_types.len() as u32);
        for (sig, mut locals, code) in mixed_numeric::bodies(layout.mixed_base) {
            func_types.push(types.idx(sig));
            locals.extend(code);
            bodies.push(locals);
        }
    }
    // Append getter functions after all original functions and runtime helpers.
    // The canonical counter cells already exist in p.globals; no new cells.
    let cov = layout.coverage_rank.as_ref().map(|(base, ranks)| (*base, ranks.len() as u32));
    let site_getters = crate::coverage_export::site_getters();
    let site_getter_base = p.imports.len() as u32 + func_types.len() as u32;
    if site_getters {
        if let Some((base, n)) = cov {
            let sig = types.idx(Sig(vec![], vec![I64]));
            for i in 0..n {
                func_types.push(sig);
                let mut code = vec![0, 0x23]; // no locals; global.get
                uleb(&mut code, (layout.state_base + base + i) as u64);
                code.push(0x0b);
                bodies.push(code);
            }
        }
    }

    // Export wrappers: a panic that escaped every guest cleanup, and an
    // arithmetic error that no guest handler took, become the documented
    // `unreachable` trap with `panic_code` set, so hosts see exactly the
    // pre-tag contract. Appended last; no index moves.
    let mut exported: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    if panic_tag.is_some() || arith.is_some() {
        let mut targets = Vec::new();
        if p.task_main {
            for which in task_runtime::exports(p, checked_wakes) {
                targets.push(layout.func(layout.task_first_func + which));
            }
        } else {
            targets.push(layout.func(p.main));
        }
        targets.extend(sequence_runner.map(|i| layout.func(i)));
        targets.extend(scalar_export.map(|(_, i)| layout.func(i)));
        if has_actors {
            targets.extend([actor_init_idx, actor_init_idx + 1]);
        }
        let imports = p.imports.len() as u32;
        for target in targets {
            if exported.contains_key(&target) || target < imports { continue; }
            let Sig(params, results) = types.0[func_types[(target - imports) as usize] as usize].clone();
            let mut code = if arith.is_some() { vec![1, 1, I64] } else { vec![0u8] };
            code.push(0x06); // try (result-only block: operands pushed inside)
            match results.as_slice() {
                [] => code.push(0x40),
                [one] => code.push(*one),
                _ => sleb(&mut code, types.idx(Sig(vec![], results.clone())) as i64),
            }
            for i in 0..params.len() {
                code.push(0x20);
                uleb(&mut code, i as u64);
            }
            code.push(0x10);
            uleb(&mut code, target as u64);
            if let Some(tag) = panic_tag {
                code.push(0x07); // catch panic tag
                uleb(&mut code, tag as u64);
                // Restore the winning payload even if a later cleanup changed
                // the diagnostic global before control reached this wrapper.
                code.extend_from_slice(&[0xa7, 0x24, 0x00, 0x00]);
            }
            if let Some(fault) = arith {
                let load_code = |code: &mut Vec<u8>| {
                    code.push(0x20);
                    uleb(code, params.len() as u64);
                    fault.code_of_payload(code);
                };
                code.extend_from_slice(&[0x07, 0x00, 0x21]); // catch throw; local.set
                uleb(&mut code, params.len() as u64);
                load_code(&mut code);
                // A source `throw Error(..)` (code <= 0) escapes unchanged.
                code.extend_from_slice(&[0x42, 0, 0x57, 0x04, 0x40, 0x09, 0x01, 0x0b]);
                load_code(&mut code);
                code.extend_from_slice(&[0xa7, 0x24, 0x00, 0x00]);
            }
            code.extend_from_slice(&[0x0b, 0x0b]);
            exported.insert(target, imports + func_types.len() as u32);
            func_types.push(types.idx(Sig(params, results)));
            bodies.push(code);
        }
    }
    let export_fn = |f: u32| exported.get(&f).copied().unwrap_or(f);

    // The tag has no JS import/export. Each instance gets its own identity,
    // so no host exception or foreign guest tag can be forged as an ordinary
    // Atto throw. Unaffected modules retain their original section layout.
    let guest_error_tag_type = p.guest_eh.then(|| types.idx(Sig(vec![I64], vec![])));
    let mut out = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];

    let mut type_sec = Vec::new();
    uleb(&mut type_sec, types.0.len() as u64);
    for Sig(ps, rs) in &types.0 {
        type_sec.push(0x60);
        uleb(&mut type_sec, ps.len() as u64);
        type_sec.extend(ps);
        uleb(&mut type_sec, rs.len() as u64);
        type_sec.extend(rs);
    }
    section(&mut out, 1, type_sec);
    if host_task || !p.imports.is_empty() {
        section(&mut out, 2, import_sec);
    }

    let mut fsec = Vec::new();
    uleb(&mut fsec, func_types.len() as u64);
    for t in &func_types {
        uleb(&mut fsec, *t as u64);
    }
    section(&mut out, 3, fsec);

    // Opt-in isolated core ABI for pure scalar entry modules only. Keep the
    // internal trap global and ordinary browser export surface otherwise.
    let core_scalar = cfg!(feature = "isolated-scalar-abi")
        && !function_coverage && sequence_runner.is_none() && scalar_export.is_none()
        && !has_tasks && !p.task_main && !host_task && !has_actors
        && p.imports.is_empty() && p.data.is_empty() && !p.heap && !p.strings
        && p.generators.is_empty() && !p.catch_depth && guest_error_tag_type.is_none()
        && p.funcs[p.main as usize].ret == Type::Int
        && p.funcs[p.main as usize].params.is_empty();
    let scalar_abi = private_scalar_memory || core_scalar;
    let has_memory = scalar_abi || !p.data.is_empty() || p.heap || p.strings || has_actors;
    if has_memory && !host_task {
        // Fixed and non-growable: strings, the object heap, or a private
        // 64 KiB actor memory even for scalar-only actors.
        let pages = if p.heap { HEAP_PAGES } else { 1 };
        let mut m = vec![1, 0x01];
        uleb(&mut m, pages as u64);
        uleb(&mut m, pages as u64);
        section(&mut out, 5, m);
    }

    if let Some(tag_ty) = guest_error_tag_type {
        // Legacy WebAssembly EH: section 13 is ordered between memory (5)
        // and globals (6). One private tag: (i64 error_message) -> ().
        // Tag 1 (same signature) is the escalated `raise` failure.
        let count = 1 + u8::from(p.raise_tag) + u8::from(panic_tag.is_some());
        let mut tags = vec![count];
        for _ in 0..count {
            tags.push(0); // attribute=exception
            uleb(&mut tags, tag_ty as u64);
        }
        section(&mut out, 13, tags);
    }

    // global 0: mut i32 panic_code = 0; then heap_ptr; then actor state
    let mut gsec = Vec::new();
    uleb(&mut gsec, 1 + u64::from(p.heap) + p.globals.len() as u64
        + u64::from(layout.gen_free_count)
        + u64::from(p.catch_depth)
        + 2 * u64::from(has_tasks) + u64::from(layout.task_free_count)
        + u64::from(depth_used) + u64::from(coverage_count)
        + if has_state_text(p) { 2 } else { 0 }
        + if suspending_receive { 3 } else { 0 });
    gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]);
    if p.heap {
        let heap_start = ((p.data.len() as i64 + 7) & !7)
            .max(if p.generators.is_empty() && !has_tasks { 0 } else { 8 });
        gsec.extend_from_slice(&[I32, 0x01, 0x41]);
        sleb(&mut gsec, heap_start);
        gsec.push(0x0B);
    }
    for t in &p.globals {
        let ty = vt(*t).expect("value global");
        if ty == F64 {
            gsec.extend_from_slice(&[ty, 0x01, 0x44, 0, 0, 0, 0, 0, 0, 0, 0, 0x0B]);
        } else {
            gsec.extend_from_slice(&[ty, 0x01, if ty == I64 { 0x42 } else { 0x41 }, 0, 0x0B]);
        }
    }
    for _ in 0..layout.gen_free_count {
        gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]); // per-class frame freelist head
    }
    if p.catch_depth {
        gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]); // active catch/trap depth
    }
    if has_tasks {
        gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]); // current task frame
        gsec.extend_from_slice(&[I64, 0x01, 0x42, 0, 0x0B]); // host wake value
        for _ in 0..layout.task_free_count {
            gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]); // per-class frame freelist
        }
    }
    for _ in 0..coverage_count {
        gsec.extend_from_slice(&[I32,0x01,0x41,0,0x0b]);
    }
    if depth_used {
        gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]); // live recursive call depth
    }
    if has_state_text(p) {
        gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B, I32, 0x01, 0x41, 0, 0x0B]); // StateText
    }
    for _ in 0..if suspending_receive { 3 } else { 0 } {
        gsec.extend_from_slice(&[I32, 0x01, 0x41, 0, 0x0B]); // ReceiveCells
    }
    section(&mut out, 6, gsec);

    let mut exp = Vec::new();
    uleb(&mut exp, (if p.task_main { task_runtime::exports(p, checked_wakes).len() as u64 + 1 } else if scalar_abi { 1 } else { 2 }) + u64::from(has_memory && !host_task) + (if has_actors { 2 } else { 0 }) + u64::from(coverage_count) + u64::from(sequence_runner.is_some()) + u64::from(scalar_export.is_some()) + cov.map_or(0, |(_, n)| n as u64));
    if let Some((base, n)) = cov {
        for i in 0..n {
            if site_getters {
                name(&mut exp, &format!("__atto_cov_site_{i}"));
                exp.push(0x00);
                uleb(&mut exp, (site_getter_base + i) as u64);
            } else {
                name(&mut exp, &format!("__atto_cov_{i}"));
                exp.push(0x03);
                uleb(&mut exp, 1 + u64::from(p.heap) + (base + i) as u64);
            }
        }
    }
    if p.task_main {
        for which in task_runtime::exports(p, checked_wakes) {
            name(&mut exp, task_runtime::runtime_names(p, checked_wakes)[which as usize]);
            exp.push(0x00);
            uleb(&mut exp, export_fn(layout.func(layout.task_first_func + which)) as u64);
        }
    } else {
        name(&mut exp, "main");
        exp.push(0x00);
        uleb(&mut exp, export_fn(layout.func(p.main)) as u64);
    }
    if let Some(index)=sequence_runner {
        name(&mut exp,"__atto_sequence_run");
        exp.push(0x00);
        uleb(&mut exp,export_fn(layout.func(index)) as u64);
    }
    if let Some((export, index)) = scalar_export {
        name(&mut exp, export);
        exp.push(0x00);
        uleb(&mut exp, export_fn(layout.func(index)) as u64);
    }
    // Core i64 host permits only entry and memory exports. Panic still writes
    // the internal global and traps; this profile deliberately omits its
    // diagnostic export (#1597). Ordinary compilation retains it.
    if !scalar_abi {
        name(&mut exp, "panic_code");
        exp.push(0x03);
        uleb(&mut exp, 0);
    }
    if has_memory && !host_task {
        name(&mut exp, "memory");
        exp.push(0x02);
        uleb(&mut exp, 0);
    }
    if has_actors {
        name(&mut exp, "actor_init");
        exp.push(0x00);
        uleb(&mut exp, export_fn(actor_init_idx) as u64);
        name(&mut exp, "actor_receive");
        exp.push(0x00);
        uleb(&mut exp, export_fn(actor_init_idx + 1) as u64);
    }
    for i in 0..coverage_count {
        name(&mut exp,&format!("__atto_cov_fn_{i}"));
        exp.push(0x00);
        uleb(&mut exp,(coverage_getter_base+i) as u64);
    }
    section(&mut out, 7, exp);

    let mut code_sec = Vec::new();
    uleb(&mut code_sec, bodies.len() as u64);
    for b in bodies {
        uleb(&mut code_sec, b.len() as u64);
        code_sec.extend(b);
    }
    section(&mut out, 10, code_sec);

    if !p.data.is_empty() {
        let mut d = vec![1, 0x00, 0x41, 0x00, 0x0B];
        uleb(&mut d, p.data.len() as u64);
        d.extend_from_slice(&p.data);
        section(&mut out, 11, d);
    }

    // custom "name" section: function names for readable traps and stack traces
    let mut names = Vec::new();
    let mut helper_names = vec!["atto.checked_add", "atto.checked_sub", "atto.checked_mul", "atto.checked_neg"];
    if p.heap {
        helper_names.push("atto.alloc");
    }
    if p.strings {
        helper_names.extend([
            "atto.bytes_eq",
            "atto.str_eq",
            "atto.str_starts_with",
            "atto.str_ends_with",
            "atto.str_contains",
            "atto.str_trim",
            "atto.str_concat",
            "atto.str_cmp",
        ]);
    }
    // Every helper needs a name here, or all later names shift.
    if quantity_division { helper_names.extend(["atto.quantity_div", "atto.refinement_check"]); }
    if uses_named { helper_names.extend(["atto.int_rem", "atto.int_mod"]); }
    if uses_division { helper_names.push("atto.int_div"); }
    if arith_records { helper_names.push("atto.arith_error"); }
    debug_assert_eq!(helper_names.len() as u32, helper_count);
    let mut all: Vec<String> = p
        .imports
        .iter()
        .map(|i| format!("atto.{}", i.name()))
        .chain(helper_names.into_iter().map(String::from))
        .chain(p.funcs.iter().map(|f| f.name.clone()))
        .collect();
    if !p.generators.is_empty() {
        all.extend([
            "atto.generator_new", "atto.generator_check_ptr",
            "atto.generator_next", "atto.generator_close",
        ].into_iter().map(String::from));
    }
    if has_actors {
        all.push("atto.actor_init".into());
        all.push("atto.actor_receive".into());
    }
    if has_tasks {
        all.extend(task_runtime::runtime_names(p, checked_wakes).iter().map(|n| n.to_string()));
    }
    all.extend(state_records::names(p));
    all.extend(byte_mail::names(p));
    for i in 0..coverage_count { all.push(format!("atto.coverage.fn.{i}")); }
    if layout.mixed_used.get() {
        all.extend(["atto.cmp_i64_f64".into(), "atto.cmp_f64_i64".into()]);
    }
    if site_getters {
        if let Some((_, n)) = cov {
            all.extend((0..n).map(|i| format!("atto.coverage.site.{i}")));
        }
    }
    let mut sub = Vec::new();
    uleb(&mut sub, all.len() as u64);
    for (i, n) in all.iter().enumerate() {
        uleb(&mut sub, i as u64);
        name(&mut sub, n);
    }
    name(&mut names, "name");
    names.push(1);
    uleb(&mut names, sub.len() as u64);
    names.extend(sub);
    section(&mut out, 0, names);

    if site_getters {
        if let Some((_, n)) = cov {
            let mut metadata = Vec::new();
            name(&mut metadata, "atto.coverage.sites.v1");
            uleb(&mut metadata, n as u64);
            section(&mut out, 0, metadata);
        }
    }

    if has_actors {
        // custom "atto.actors": vec(name) indexed by actor type
        let mut a = Vec::new();
        name(&mut a, "atto.actors");
        uleb(&mut a, p.actors.len() as u64);
        for actor in &p.actors {
            name(&mut a, &actor.name);
        }
        section(&mut out, 0, a);

        // Runtime-visible actor kind table, one byte per actor in atto.actors
        // order. 0 = default, 1 = serial. Unimplemented isolation modes were
        // rejected by the checker rather than silently downgraded.
        let mut modes = Vec::new();
        name(&mut modes, "atto.actor_modes");
        uleb(&mut modes, p.actors.len() as u64);
        for actor in &p.actors {
            modes.push(match actor.kind {
                ActorKind::Default => 0,
                ActorKind::Serial => 1,
                _ => unreachable!("unsupported actor kind rejected by checker"),
            });
        }
        section(&mut out, 0, modes);
    }
    if let Some(s) = byte_mail::section(p) { section(&mut out, 0, s); }
    if function_coverage {
        let mut map=Vec::new();
        name(&mut map,"atto.coverage.functions.v1");
        uleb(&mut map,coverage_count as u64);
        for f in &p.funcs { name(&mut map,&f.name); }
        section(&mut out,0,map);
    }
    if suspending_receive {
        // One byte per actor in atto.actors order: 1 = its messages start with
        // atto_actor_receive and run as tasks, 0 = they use actor_receive.
        let mut s = Vec::new();
        name(&mut s, "atto.actor_suspends.v1");
        uleb(&mut s, p.actors.len() as u64);
        s.extend(p.actors.iter().map(|a| u8::from(task_runtime::receive_task(p, a).is_some())));
        section(&mut out, 0, s);
    }
    if p.task_main {
        // custom "atto.task.v1": one version byte; opts into the task ABI.
        let mut t = Vec::new();
        name(&mut t, "atto.task.v1");
        t.push(1);
        section(&mut out, 0, t);
    }
    if checked_wakes {
        let mut t = Vec::new();
        name(&mut t, "atto.task.checked_wake.v1");
        t.push(1);
        section(&mut out, 0, t);
    }
    if host_task {
        let mut t=Vec::new();
        name(&mut t,"atto.task.host_backing.v1");
        t.push(1);
        section(&mut out,0,t);
    }
    out
}



#[cfg(test)]
mod generated_copy_wasm_tests {
    use super::*;
    use crate::check::{TFunc, FIELD_BYTES};

    #[test]
    fn exact_memory_opcodes_for_admitted_field_types() {
        for (ty,load,store,align) in [
            (Type::Int,0x29,0x37,3),(Type::Str,0x29,0x37,3),
            (Type::Float,0x2b,0x39,3),(Type::Bool,0x28,0x36,2),
            (Type::Enum(0),0x28,0x36,2),(Type::Class(1),0x28,0x36,2),
        ] {
            for (offset,encoded) in [
                (0,&[0][..]),(8,&[8][..]),(120,&[120][..]),
                (128,&[0x80,1][..]),(16384,&[0x80,0x80,1][..]),
                (524280,&[0xf8,0xff,0x1f][..]),
            ] {
                for (write,opcode) in [(false,load),(true,store)] {
                    let mut actual=vec![];
                    field_op(&mut actual,ty,offset,write);
                    let mut expected=vec![opcode,align];
                    expected.extend_from_slice(encoded);
                    assert_eq!(actual,expected);
                }
            }
        }
    }

    fn u32_at(bytes:&[u8], at:&mut usize)->usize {
        let mut result=0usize;
        for shift in [0,7,14,21,28] {
            let b=bytes[*at]; *at+=1;
            result|=usize::from(b&0x7f)<<shift;
            if b&0x80==0 { return result; }
        }
        panic!("invalid fixture section length");
    }
    fn body_at(bytes:&[u8], target:usize)->&[u8] {
        assert_eq!(&bytes[..8],b"\0asm\x01\0\0\0");
        let mut at=8;
        while at<bytes.len() {
            let kind=bytes[at]; at+=1;
            let length=u32_at(bytes,&mut at);
            let end=at+length;
            assert!(end<=bytes.len());
            if kind==10 {
                let count=u32_at(bytes,&mut at);
                assert!(target<count);
                for i in 0..count {
                    let n=u32_at(bytes,&mut at);
                    assert!(at+n<=end);
                    if i==target { return &bytes[at..at+n]; }
                    at+=n;
                }
            }
            at=end;
        }
        panic!("missing code body");
    }

    #[test]
    fn mixed_copy_emitted_body_and_executable_fixture() {
        // Deliberately constructed typed IR, not an Atto source compile.
        // Exercise the real emitter rather than a second Wasm implementation.
        let root=Type::Class(0);
        let leaf=Type::Class(1);
        let local=|slot,ty| TE { e:TExpr::Local(slot),ty };
        let int=|v| TE { e:TExpr::I64(v),ty:Type::Int };
        let alloc=|bytes,ty| TE { e:TExpr::Alloc(bytes),ty };
        let get=|slot,offset,ty| TE {
            e:TExpr::FieldGet {obj:Box::new(local(slot,root)),offset},ty
        };
        let vals=[
            int(0x1234_5678_9abc_def0),
            TE {e:TExpr::F64(-12.5),ty:Type::Float},
            TE {e:TExpr::Bool(true),ty:Type::Bool},
            TE {e:TExpr::EnumVal(7),ty:Type::Enum(0)},
            local(2,leaf),
        ];
        let size=5*FIELD_BYTES;
        let mut copy_body=vec![TStmt::Set(1,alloc(size,root))];
        let mut main_body=vec![TStmt::Set(0,alloc(size,root)),TStmt::Set(2,alloc(FIELD_BYTES,leaf))];
        for (i,value) in vals.iter().enumerate() {
            let offset=i as u32*FIELD_BYTES;
            main_body.push(TStmt::FieldSet {obj:local(0,root),offset,ty:value.ty,value:value.clone()});
            copy_body.push(TStmt::FieldSet {obj:local(1,root),offset,ty:value.ty,value:get(0,offset,value.ty)});
        }
        copy_body.push(TStmt::Return(Some(local(1,root))));
        main_body.push(TStmt::Set(1,TE {e:TExpr::Call(1,vec![local(0,root)]),ty:root}));
        let reject_if=|op,a,b,code| TStmt::If(vec![(TE {
            e:TExpr::Bin(op,Box::new(a),Box::new(b)),ty:Type::Bool
        },vec![TStmt::Return(Some(int(code)))])],None);
        main_body.push(reject_if(BinOp::Eq,local(0,root),local(1,root),-1));
        // A write to the source must not alter the fresh destination root.
        main_body.push(TStmt::FieldSet {obj:local(0,root),offset:0,ty:Type::Int,value:int(0)});
        for (i,value) in vals.iter().enumerate() {
            main_body.push(reject_if(BinOp::Ne,get(1,i as u32*FIELD_BYTES,value.ty),value.clone(),-2-i as i64));
        }
        main_body.push(TStmt::Return(Some(int(42))));
        let p=TProgram {
            funcs:vec![
                TFunc {name:"main".into(),params:vec![],ret:Type::Int,locals:vec![root,root,leaf],body:main_body},
                TFunc {name:"fixture.copy$generated".into(),params:vec![root],ret:root,locals:vec![root],body:copy_body},
            ],
            generators:vec![],tasks:vec![],task_main:false,main:0,imports:vec![],data:vec![],
            heap:true,globals:vec![], records: Default::default(),actors:vec![],strings:false,guest_eh:false,raise_tag:false,catch_depth:false, arith_errors:None,
        };
        let wasm=emit(&p);
        // Five runtime helpers, main, then the copy function. No imports,
        // recursive calls, instrumentation or task/generator dispatch.
        let copy=body_at(&wasm,6);
        let mut expected=vec![1,1,0x7f,0x41,40,0x10,4,0x21,1];
        for (offset,load,store,align) in [
            (0,0x29,0x37,3),(8,0x2b,0x39,3),
            (16,0x28,0x36,2),(24,0x28,0x36,2),(32,0x28,0x36,2),
        ] {
            expected.extend([0x20,1,0x20,0,load,align,offset,store,align,offset]);
        }
        expected.extend([0x20,1,0x0f,0x00,0x0b]);
        assert_eq!(copy,expected.as_slice());
        if let Some(path)=std::env::var_os("ATTO_COPY_WASM_FIXTURE") {
            std::fs::write(path,wasm).expect("write exact actual emitter fixture");
        }
    }
}

#[cfg(test)]
mod allocator_safety_tests {
    use super::{alloc_body, HEAP_PAGES};

    #[test]
    fn allocation_uses_unsigned_remaining_capacity_before_pointer_addition() {
        let (_, _, body) = alloc_body(1, (HEAP_PAGES * 65536) as i64);
        // The first comparison validates p <= heap limit. The second is
        // size >u (heap limit - p); only after both may addition occur.
        let comparisons = body.iter().filter(|&&b| b == 0x4B).count();
        assert_eq!(comparisons, 2, "allocator must check pointer and size separately");
        let subtract_then_compare = body.windows(3)
            .position(|bytes| bytes == [0x6B, 0x4B, 0x04])
            .expect("remaining-capacity subtraction precedes unsigned check");
        let pointer_add = body.windows(3)
            .position(|bytes| bytes == [0x20, 0x00, 0x6A])
            .expect("allocator must update bump pointer");
        assert!(subtract_then_compare < pointer_add, "no unchecked wrapped addition");
    }

    #[test]
    fn capacity_boundary_rejects_wrapping_negative_and_excessive_sizes() {
        let limit = HEAP_PAGES * 65_536;
        let admitted = |heap: u32, size: u32| heap <= limit && size <= limit - heap;
        assert!(admitted(0, limit));
        assert!(admitted(limit - 8, 8));
        assert!(admitted(limit, 0));
        assert!(!admitted(limit, 1));
        assert!(!admitted(limit + 1, 0));
        assert!(!admitted(256, u32::MAX)); // i32(-1) interpreted unsigned
        assert!(!admitted(256, u32::MAX - 255)); // wrapped p + size
    }
}

#[cfg(test)]
mod frame_class_global_tests {
    /// A receive gives back every frame, so no free list may keep one. Actors
    /// cannot call generators yet; this holds the rule for when they can.
    #[test]
    fn reclaiming_after_a_receive_empties_every_generator_free_list() {
        let code = |lists| { let mut c = Vec::new(); super::reclaim_receive(&mut c, 1, lists, None); c };
        let none = code(0..0);
        assert_eq!(code(5..8)[none.len()..], [0x41, 0, 0x24, 5, 0x41, 0, 0x24, 6, 0x41, 0, 0x24, 7]);
    }

    /// Read the declared count from the module's global section.
    fn global_count(bytes: &[u8]) -> u32 {
        assert!(bytes.starts_with(b"\0asm\x01\0\0\0"), "wasm header");
        let mut i = 8usize;
        while i < bytes.len() {
            let id = bytes[i];
            i += 1;
            let (size, used) = read_uleb(&bytes[i..]);
            i += used;
            let end = i + size as usize;
            if id == 6 {
                return read_uleb(&bytes[i..]).0;
            }
            i = end;
        }
        panic!("module has no global section");
    }

    fn read_uleb(bytes: &[u8]) -> (u32, usize) {
        let mut value = 0u32;
        let mut shift = 0;
        for (n, &b) in bytes.iter().enumerate() {
            value |= u32::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return (value, n + 1);
            }
            shift += 7;
        }
        panic!("truncated uleb");
    }

    /// Compile one module containing a generator per requested live-slot count
    /// and return its declared global count.
    fn module_globals(slot_counts: &[usize]) -> u32 {
        let mut source = String::new();
        for (g, &slots) in slot_counts.iter().enumerate() {
            source.push_str(&format!("fnc *gen g{g}(): Generator<int> {{\n"));
            for s in 0..slots {
                source.push_str(&format!("  let v{s} = 1;\n"));
            }
            source.push_str("  yield 1;\n");
            for s in 0..slots {
                source.push_str(&format!("  yield v{s};\n"));
            }
            source.push_str("}\n");
        }
        source.push_str("pub fnc main(): int { let t = 0; ");
        for g in 0..slot_counts.len() {
            source.push_str(&format!("for v in g{g}() do t += v; done "));
        }
        source.push_str("return t; }");
        global_count(&crate::compile(&source).expect("generator guest module"))
    }

    #[test]
    fn distinct_slot_counts_add_one_free_list_global_and_equal_counts_share_it() {
        let baseline = module_globals(&[1]);
        assert_eq!(module_globals(&[0]), baseline, "one generator is one class");
        assert_eq!(
            module_globals(&[0, 1]),
            baseline + 1,
            "a second distinct slot count adds exactly one free-list global"
        );
        assert_eq!(
            module_globals(&[1, 1]),
            baseline,
            "equal slot counts must share one free-list global"
        );
        assert_eq!(
            module_globals(&[0, 1, 2, 16]),
            baseline + 3,
            "four distinct slot counts reserve four free-list globals"
        );
    }

    /// Compile one module with eight task types whose bodies declare the
    /// requested visible locals. main always has eight result locals, so its
    /// own class is 8 slots; helper classes are the requested values.
    fn task_module(slot_counts: &[usize; 8]) -> u32 {
        let mut source = String::new();
        for (h, &slots) in slot_counts.iter().enumerate() {
            source.push_str(&format!("susp fnc h{h}(): int {{\n"));
            for s in 0..slots {
                source.push_str(&format!("  let v{s} = {};\n", s + 1));
            }
            source.push_str(&format!("  return {slots};\n}}\n"));
        }
        source.push_str("pub susp fnc main(): int { ");
        for h in 0..slot_counts.len() {
            source.push_str(&format!("let r{h} = await h{h}(); "));
        }
        source.push_str("return r7; }");
        global_count(&crate::compile(&source).expect("task guest module"))
    }

    #[test]
    fn task_frame_classes_reserve_one_global_per_distinct_slot_count() {
        // main is class 8; with eight 0-slot helpers the module has classes
        // {8, 0} and therefore two free-list globals beyond the fixed pair.
        let zero = task_module(&[0; 8]);
        assert_eq!(
            task_module(&[8; 8]),
            zero - 1,
            "helpers matching main's 8-slot class add no global"
        );
        assert_eq!(
            task_module(&[0, 1, 2, 3, 4, 5, 6, 7]),
            zero + 7,
            "seven new helper classes add one global each"
        );
        assert_eq!(
            task_module(&[0, 0, 1, 1, 2, 2, 3, 3]),
            zero + 3,
            "repeated slot counts share their class global"
        );
        assert_eq!(
            task_module(&[0, 1, 2, 3, 0, 1, 2, 3]),
            task_module(&[0, 0, 1, 1, 2, 2, 3, 3]),
            "class identity depends only on the slot count"
        );
    }
}

#[cfg(test)]
mod cleanup_activation_tests {
    use super::uleb;

    #[test]
    fn compiled_cleanup_gates_consume_the_same_local_before_dispatch() {
        // The two defer paths (exceptional/normal) and the recovery path
        // must each emit local.get flag; if; i32.const 0; local.set flag.
        let source = r#"pub fnc main(): int {
            defer (|int n| -> || -> { stdio.println(n); })(7);
            recover |err, cursor| -> { return 42; };
            raise Error("failure");
        }"#;
        let bytes = crate::compile(source).expect("synchronous cleanup guest");
        let mut gates = 0;
        // MAX_LOCALS bounds the compiler's typed local space. Require the
        // identical local index on both sides of the activation gate.
        for slot in 0..crate::check::MAX_LOCALS {
            let mut gate = vec![0x20];
            uleb(&mut gate, slot as u64);
            gate.extend([0x04, 0x40, 0x41, 0x00, 0x21]);
            uleb(&mut gate, slot as u64);
            gates += bytes.windows(gate.len()).filter(|w| *w == gate.as_slice()).count();
        }
        assert_eq!(gates, 3, "expected two defer gates and one recover gate");
    }
}

// Explicit isolated continuation ABI; ordinary emission remains unchanged.
pub(crate) mod owned_unwind_v1;

#[cfg(test)]
mod class_getter_current_main_tests {
    const S: &str = "define class Parcel as pub let int pad = 99; pub let int value = 42; pub get(): int { return self.value; } end\npub fnc main(): int { let p = new Parcel(); return p.get(); }";
    #[test]
    fn checked_method_receiver_matches_direct_field_bytes() {
        let direct = S.replace("return p.get();", "return p.value;");
        assert_eq!(crate::compile(S).expect("getter"), crate::compile(&direct).expect("field"));
    }
    #[test]
    fn checked_getter_effectful_or_computed_receiver_is_not_elided() {
        let effect = S.replace("return self.value;", "stdio.print(1); return self.value;");
        assert_ne!(crate::compile(&effect).expect("effect"), crate::compile(&effect.replace("return p.get();", "return p.value;")).expect("direct"));
        let computed = S.replace("return p.get();", "return new Parcel().get();");
        let local = S.replace("return p.get();", "let q = new Parcel(); return q.value;");
        assert_ne!(crate::compile(&computed).expect("computed"), crate::compile(&local).expect("local"));
    }
    #[test]
    fn checked_projection_preserves_owner_without_eliding_the_call() {
        let s = "define class Parcel as pub let int value = 42; end\nfnc get(Parcel p): int { return p.value; }\npub fnc main(): int { let p = new Parcel(); return get(p) + p.value; }";
        assert!(crate::compile(s).is_ok());
        assert!(crate::compile(&s.replace("get(p)", "get(take! p)")).is_err());
    }
    #[test]
    fn legacy_consumption_is_not_relaxed_by_physical_elision() {
        let s = "define class Parcel as pub let int value = 42; end\nfnc get(rebind Parcel p): int { return p.value; }\npub fnc main(): int { let p = new Parcel(); return get(take! p) + p.value; }";
        assert_eq!(crate::compile(s).unwrap_err().code, "E_MOVED");
    }
}


#[cfg(test)]
mod tooling_counter_boundary_tests {
    use super::{coverage_hit, name, section, sleb, uleb};
    use std::io::Write;
    use std::process::{Command, Stdio};

    // Exercise the actual emitted hit instruction sequence at the unsigned
    // i32 boundary. Synthetic initial state is test-only: no production
    // setter or mutable export is introduced.
    #[test]
    fn emitted_hit_saturates_and_instances_are_isolated() {
        let mut module = b"\0asm\x01\0\0\0".to_vec();
        section(&mut module, 1, vec![2, 0x60, 0, 0, 0x60, 0, 1, 0x7f]);
        section(&mut module, 3, vec![2, 0, 1]);
        let mut globals = vec![1, 0x7f, 1, 0x41];
        sleb(&mut globals, -3);
        globals.push(0x0b);
        section(&mut module, 6, globals);
        let mut exports = vec![2];
        name(&mut exports, "hit");
        exports.extend([0, 0]);
        name(&mut exports, "get");
        exports.extend([0, 1]);
        section(&mut module, 7, exports);
        let mut hit = vec![0];
        coverage_hit(&mut hit, 0);
        hit.push(0x0b);
        let getter = [0, 0x23, 0, 0x0b];
        let mut bodies = vec![2];
        uleb(&mut bodies, hit.len() as u64);
        bodies.extend(hit);
        uleb(&mut bodies, getter.len() as u64);
        bodies.extend(getter);
        section(&mut module, 10, bodies);
        let script = r#"
const assert = require('node:assert/strict');
const fs = require('node:fs');
const m = new WebAssembly.Module(fs.readFileSync(0));
assert.deepEqual(WebAssembly.Module.exports(m), [
  {name:'hit',kind:'function'}, {name:'get',kind:'function'}
]);
const a = new WebAssembly.Instance(m).exports;
const b = new WebAssembly.Instance(m).exports;
const read = e => e.get() >>> 0;
assert.equal(read(a), 0xfffffffd);
assert.equal(read(b), 0xfffffffd);
for (const expected of [0xfffffffe,0xffffffff,0xffffffff,0xffffffff]) {
  a.hit();
  assert.equal(read(a), expected);
  assert.equal(read(b), 0xfffffffd);
}
b.hit();
assert.equal(read(b), 0xfffffffe);
assert.equal(read(a), 0xffffffff);
"#;
        let mut child = Command::new("node").arg("-e").arg(script)
            .stdin(Stdio::piped()).stdout(Stdio::piped())
            .stderr(Stdio::piped()).spawn().expect("Node required");
        child.stdin.take().unwrap().write_all(&module).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    }
}
// Dedicated bounded guest profile. Reuse the production checked i64 helper
// bodies; no imports, fixed private memory, no scheduler or worker ABI.
pub(crate) fn emit_counted_ready(locals: u32, mut guest: Vec<u8>) -> Vec<u8> {
    let mut out = vec![0,97,115,109,1,0,0,0];
    section(&mut out,1,vec![3,0x60,2,I64,I64,1,I64,0x60,1,I64,1,I64,0x60,0,1,I64]);
    section(&mut out,3,vec![5,0,0,0,1,2]);
    section(&mut out,5,vec![1,1,1,1]); // fixed private 64KiB
    section(&mut out,6,vec![1,I32,1,0x41,0,0x0b]);
    let mut exports=vec![2];name(&mut exports,"main");exports.extend([0,4]);name(&mut exports,"panic_code");exports.extend([3,0]);
    section(&mut out,7,exports);
    let mut bodies=vec![5];
    for (_,mut locals,code) in helper_bodies(){locals.extend(code);uleb(&mut bodies,locals.len() as u64);bodies.extend(locals);}
    let mut body=vec![1];uleb(&mut body,locals as u64);body.push(I64);
    body.extend([0x41,0,0x24,0]); // reset diagnostic per call
    body.append(&mut guest);body.extend([0,0x0b]);
    uleb(&mut bodies,body.len() as u64);bodies.extend(body);section(&mut out,10,bodies);out
}
