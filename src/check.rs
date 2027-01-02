//! Name resolution and type checking: AST -> typed IR.
//!
//! Rules follow the reference compilers and the spec:
//! * `int` is a signed 64-bit integer (spec 17, LLVM `i64`), arithmetic is
//!   checked and overflow panics (spec 17 TARGET (decided); LLVM traps).
//! * conditions must be `bool`; there is no truthiness (spec 17).
//! * `val`/`const` bindings and parameters are immutable; `let` and
//!   `type mut name` parameters are reassignable (grammar.ebnf, Java).
//! * top-level overload identity is name + arity (Java reference).
//! * a non-void function must return on every path (Java reference).
//! * `int / int` is a double (spec S-25): both operands widen first. Whole-number
//!   division is `Integer.div_trunc`.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::*;
use crate::actor_send_effect_graph::{audit_effect, EffectNode};
use crate::diag::{Diagnostic, Pos};
use crate::checked_const_i64::{self, Scalar as ConstScalar};

mod generator_lower;
mod actor_loan_escape;
mod borrow_projections;
mod binding_permissions;
use binding_permissions::BindingPermissions;

pub(crate) fn local_owner_writable(kind: BindKind) -> bool {
    BindingPermissions::local(kind, true).can_write_referent()
}
mod loan_liveness;
mod loop_loans;
mod paths;
mod fresh_returns;
mod receives;
mod pairs;
mod scalar_arrays;
pub mod typed_cfg_census;
pub mod error_exit_plan_v1;
pub mod scalar_frame_events;
pub mod lambda_types;
mod data_enums;
use data_enums::EnumTable;
mod direct_lambda;
mod function_values;
pub(crate) use direct_lambda::lower_forwarded_scalar_callback;
mod inline_factory;
mod static_callback;
pub mod inline_factory_certificate;
mod task_desugar;
mod task_plan;
pub use task_plan::MAX_TASK_SLOTS;
pub(crate) use task_plan::{task_slot_offset, TASK_FRAME_HEADER_BYTES, TASK_SLOT_BYTES};
pub mod callable_ir;
mod inheritance;
mod receiver_effects;

/// Conservative proof over a closed typed tree; no calls, locals, casts,
/// refinement checks, state reads or other potentially effectful nodes.
/// Every intermediate result must fit in i64. Unknown/exhausted => no proof.
/// Shared fuel bounds work even for a balanced tree; recursion is <= 64.
fn proven_closed_i64(value: &TE, fuel: &mut u32) -> Option<i64> {
    if *fuel == 0 || value.ty != Type::Int {
        return None;
    }
    *fuel -= 1;
    match &value.e {
        TExpr::I64(n) => Some(*n),
        TExpr::Neg(inner) => proven_closed_i64(inner, fuel)?.checked_neg(),
        TExpr::Bin(op, a, b) => {
            let a = proven_closed_i64(a, fuel)?;
            let b = proven_closed_i64(b, fuel)?;
            match op {
                BinOp::Add => a.checked_add(b),
                BinOp::Sub => a.checked_sub(b),
                BinOp::Mul => a.checked_mul(b),
                BinOp::Div => a.checked_div(b),
                _ => None,
            }
        }
        _ => None,
    }
}

pub const MAX_LOCALS: usize = 1024;
const NLL_WORK_BUDGET: usize = 32_768;
/// Fixed-size i64 continuation slots; all guest generator frames use one size.
pub const GENERATOR_MAX_LIVE_I64_LOCALS: usize = 16;
pub const MAX_STRING_DATA: usize = 32 * 1024;

// Reuse the compiler-owned prelude identity catalog for spoof prevention.
// This does not grant unsupported generic storage or import resolution.
fn is_reserved_collection_or_loan_name(name: &str) -> bool {
    crate::prelude::protected_identity(name)
}

/// Canonical declaration-name admission shared with bounded typed guest profiles.
/// An early specialized lowerer must not bypass builtin identity reservation.
pub(crate) fn reserved_top_level_function_name(name: &str) -> bool {
    matches!(name, "And" | "Or" | "Xor" | "stdio" | "Ok" | "Err" | "Some" | "None")
        || is_reserved_collection_or_loan_name(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    And,
    Or,
    Xor,
    IntRem,
    IntMod,
    /// `Integer.div_trunc` when the operands are not proven safe.
    IntDiv,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Import {
    PrintI64,
    PrintBool,
    PrintStr,
    PrintNewline,
    /// `print_f64(f64)`: the host renders it like Java `Double.toString`
    PrintF64,
    /// `actor_spawn(type: i32) -> i32`: start one actor, return its reference
    ActorSpawn,
    /// `actor_send(ref: i32, value: i64)`: enqueue one message
    ActorSend,
    /// Private Worker-owned state-container creation/lexical admission hooks.
    StateRegister,
    StateEnter,
    StateLeave,
    TraceSpanBegin,
    TraceSpanEnd,
}

impl Import {
    pub const ALL: [Import; 12] = [
        Import::PrintI64,
        Import::PrintBool,
        Import::PrintStr,
        Import::PrintNewline,
        Import::PrintF64,
        Import::ActorSpawn,
        Import::ActorSend,
        Import::StateRegister,
        Import::StateEnter,
        Import::StateLeave,
        Import::TraceSpanBegin,
        Import::TraceSpanEnd,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Import::PrintI64 => "print_i64",
            Import::PrintBool => "print_bool",
            Import::PrintStr => "print_str",
            Import::PrintNewline => "print_newline",
            Import::PrintF64 => "print_f64",
            Import::ActorSpawn => "actor_spawn",
            Import::ActorSend => "actor_send",
            Import::StateRegister => "state_register",
            Import::StateEnter => "state_enter",
            Import::StateLeave => "state_leave",
            Import::TraceSpanBegin => "trace_span_begin",
            Import::TraceSpanEnd => "trace_span_end",
        }
    }
}

/// One step of printing an object as `Name{a=1, b=true}` (Java format).
#[derive(Clone, Debug)]
pub enum PrintPiece {
    /// string data at `(offset, len)`
    Str(u32, u32),
    /// field at byte offset, printed as int or bool
    Field(u32, Type),
}

/// String operations lowered to module helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrOp {
    Eq,
    StartsWith,
    EndsWith,
    Contains,
    Trim,
    /// `a + b`: allocates the result on the bump heap
    Concat,
    /// Java `String.compareTo` sign (-1, 0, 1) as an int
    Cmp,
}

/// Compiler-issued lexical or scratch local containing a private i64 Error
/// identity. Not a source integer, and never admitted as a general value.
/// The physical i64 representation deliberately retains the existing EH tag ABI.
#[derive(Clone, Copy, Debug)]
pub struct ErrorHandleSlot(u32);

impl ErrorHandleSlot {
    pub(crate) fn index(self) -> u32 { self.0 }
}

/// Checked nominal exception operand. Only the checker can wrap an
/// ErrorNew or a lexically witnessed ErrorHandle. The Wasm i64 carrier is
/// not a source-language integer and is not an arbitrary typed expression
/// accepted by Throw/Raise.
#[derive(Clone, Debug)]
pub struct CheckedErrorOperand(TE);

impl CheckedErrorOperand {
    pub(crate) fn as_expr(&self) -> &TE { &self.0 }
    fn into_expr(self) -> TE { self.0 }

    /// A new Error with a fixed message. The caller reserves the two scratch
    /// locals, one Str and one Error, in its own frame.
    pub(crate) fn literal_message(offset: u32, len: u32, message_tmp: u32, handle_tmp: u32) -> Self {
        Self(TE {
            e: TExpr::ErrorNew {
                message: Box::new(TE { e: TExpr::StrConst(offset, len), ty: Type::Str }),
                message_tmp,
                handle_tmp: ErrorHandleSlot(handle_tmp),
            },
            ty: Type::Error,
        })
    }
}

#[derive(Clone, Debug)]
pub enum TExpr {
    I64(i64),
    /// Checked inclusive signed-i64 refinement; evaluate the child exactly once.
    RefinementCheck(Box<TE>, i64, i64, i32),
    F64(f64),
    Bool(bool),
    /// string value `offset << 32 | len` into the module's string data
    StrConst(u32, u32),
    /// Evaluate the message once, then allocate an immutable Error record.
    ErrorNew { message: Box<TE>, message_tmp: u32, handle_tmp: ErrorHandleSlot },
    /// Internal handle transfer, used only by catch snapshots and rethrow.
    ErrorHandle(ErrorHandleSlot),
    /// Read-only projection of the original Error message.
    ErrorMessage(ErrorHandleSlot),
    /// Compare identities of two active, lexically caught Errors.
    ErrorSameIdentity(ErrorHandleSlot, ErrorHandleSlot),
    /// `int` widened to `float` (Java numeric promotion)
    IntToFloat(Box<TE>),
    FNeg(Box<TE>),
    /// string helper call; `Eq` and the predicates take `arg`, `Trim` does not
    Str(StrOp, Box<TE>, Option<Box<TE>>),
    /// print a string value; `tmp` is an i64 scratch local holding it
    PrintStrVal {
        value: Box<TE>,
        tmp: u32,
        newline: bool,
    },
    Local(u32),
    Neg(Box<TE>),
    Not(Box<TE>),
    /// Same-type binary operation, or exact mixed int/float comparison.
    Bin(BinOp, Box<TE>, Box<TE>),
    Sequence(Vec<TStmt>, Box<TE>),
    Ternary(Box<TE>, Box<TE>, Box<TE>),
    Call(u32, Vec<TE>),
    Builtin(Builtin, Box<TE>, Box<TE>),
    /// Compiler-owned telemetry span imports. Source cannot refer to the token.
    TraceSpanBegin { offset: u32, len: u32 },
    TraceSpanEnd { token: u32 },
    /// `stdio.print` / `stdio.println` of an int or bool value
    Print {
        value: Box<TE>,
        newline: bool,
    },
    /// `stdio.print` / `stdio.println` of a string literal at data offset
    PrintStr {
        offset: u32,
        len: u32,
        newline: bool,
    },
    /// enum variant ordinal (i32)
    EnumVal(u32),
    /// Immutable tagged ADT value: 16-byte allocation, i32 tag at 0,
    /// i64 payload at 8; no payload for None. tmp is a fresh i32 local.
    AdtNew { tag: u32, payload: Option<Box<TE>>, tmp: u32 },
    /// A new value of an enum with fields: i32 tag at 0, field `i` at `8 + 8 * i`.
    /// The values are evaluated in this order, which is the order as written.
    DataNew { tag: u32, size: u32, values: Vec<(u32, TE)>, tmp: u32 },
    /// Field `i` of the variant that the arm around it has matched.
    DataField(Box<TE>, u32),
    /// Typed prefix trap. The operand is evaluated exactly once into
    /// `value_tmp` (none for void), then `ok` builds the outcome. Only the
    /// private ordinary-throw tag reaches `err`, which finds the original
    /// Error in `caught`. All temporaries are function-local.
    Trap {
        value: Box<TE>,
        value_tmp: Option<u32>,
        ok: Box<TE>,
        caught: Option<ErrorHandleSlot>,
        err: Box<TE>,
    },
    /// Compare the discriminant with a known variant tag.
    AdtIs { obj: Box<TE>, tag: u32 },
    /// Payload read, admissible only inside the tag-matched arm.
    AdtPayload(Box<TE>),
    /// Terminal expectation failure, not an ordinary guest throw.
    AdtExpect { source: Box<TE>, tmp: u32, success_tag: u32 },
    /// Evaluate a tagged ADT once. On failure return its original handle from
    /// the enclosing function; on success leave the i64 payload on the stack.
    AdtPropagate { source: Box<TE>, tmp: u32, success_tag: u32 },
    /// Checked physical-array cell load at a compiler-planned in-bounds
    /// byte offset. Never represented as a class field or untrusted pointer.
    CollectionLoad { array: Box<TE>, offset: u32 },
    /// Integer cell of a layout array at a computed address, for an index the
    /// generated accessor already checked. With `store`, writes it instead.
    LayoutCell { obj: Box<TE>, index: u32, rows: u32, map: crate::layout_array_lower::CellMap, store: Option<Box<TE>> },
    /// Bounded source-compiled Array allocation in guest linear memory.
    CollectionAlloc(u32),
    /// Element of a `scalar_array` object, both in locals. Traps when the index
    /// is outside the array. With `store`, writes the element instead.
    ArrayCell { array: u32, index: u32, store: Option<Box<TE>> },
    /// Address of `cells` new cells that start with the elements of `from`, a
    /// `scalar_array` object in a local. `tmp` is an i32 scratch local. With
    /// `grow`, `from` gives up its own cells, which stay in place when nothing
    /// was allocated after them.
    ArrayStorage { from: u32, cells: Box<TE>, tmp: u32, grow: bool },
    /// ordinary class field read
    FieldGet {
        obj: Box<TE>,
        offset: u32,
    },
    /// A compiler-authorized state field read; never fold into FieldGet
    /// without checking the protected receiver and lexical lease authority.
    StateFieldRead {
        obj: Box<TE>,
        offset: u32,
    },
    /// read an actor-state global
    GlobalGet(u32),
    /// bump-allocate a zeroed object of `n` bytes; panics when the heap is full
    Alloc(u32),
    /// start an actor of the given type
    Spawn(u32),
    /// Authenticated browser host slot, lowered to a negative i32 actor ref.
    /// The Wasm guest never receives the actual route capability.
    RemoteActor(u32),
    /// enqueue `value` (int, or bool widened to i64) on an actor's mailbox
    Send {
        target: Box<TE>,
        value: Box<TE>,
    },
    /// print an object; `tmp` is an i32 scratch local holding it
    PrintObj {
        obj: Box<TE>,
        tmp: u32,
        pieces: Vec<PrintPiece>,
        newline: bool,
    },
}

#[derive(Clone, Debug)]
pub struct TE {
    pub e: TExpr,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub enum TStmt {
    Set(u32, TE),
    /// Compiler-planned scalar i64 cell store inside an owned Array allocation.
    /// Its offset is checked against the resolved nominal layout/length.
    CollectionStore { array: TE, offset: u32, value: TE },
    /// ordinary class field initialization / assignment
    FieldSet {
        obj: TE,
        offset: u32,
        ty: Type,
        value: TE,
    },
    /// Protected state write: verified lexical exclusive access to `obj`.
    StateFieldWrite {
        obj: TE,
        offset: u32,
        ty: Type,
        value: TE,
    },
    /// Retain lexical protected authority through typed IR.
    /// Single-Worker Wasm emits the body inline pending scheduler integration.
    StateCriticalWrite(Vec<TStmt>),
    /// Register a freshly allocated protected state object with the trusted
    /// Worker host BEFORE returning it. Constructors cannot forge a lease.
    StateRegister(TE),
    /// assign an actor-state global
    GlobalSet(u32, TE),
    Expr(TE),
    /// A checked guest Error identity carried by a private Wasm tag.
    Throw(CheckedErrorOperand),
    /// Escalated failure on the separate module-private raise tag. It is
    /// never matched by `catch`/`trap`; only `recover` or the root sees it.
    Raise(CheckedErrorOperand),
    /// First statement of a top-level body that uses try/defer/recover:
    /// compiler-owned unwind slots (defer-recover-unwind-v1). `ret` holds
    /// the snapshotted return value, `msg`/`kind` the pending failure.
    UnwindFrame { ret: Option<u32>, saved: u32, msg: u32, kind: u32, pending: u32 },
    /// `try`/`catch (Error)`/`finally`; `saved` snapshots the catch depth.
    Try {
        saved: u32,
        body: Vec<TStmt>,
        catch: Option<Vec<TStmt>>,
        finally: Option<Vec<TStmt>>,
        pos: Pos,
    },
    /// Registration point of a top-level `defer`: sets `flag`. The body
    /// runs LIFO at every function exit after registration.
    Defer { flag: u32, args: Vec<(u32, TE)>, body: Vec<TStmt>, pos: Pos },
    /// Registration of a recovery callback: evaluates factory arguments into
    /// `args` slots once, sets `flag`. The body runs only while unwinding.
    Recover { flag: u32, args: Vec<(u32, TE)>, body: Vec<TStmt>, pos: Pos },
    /// Terminal `c.next()`: delegate the unchanged failure to the next
    /// older recovery callback or the outer boundary.
    RecoverNext,
    Return(Option<TE>),
    /// Pull-driven iterator loop; handle is owned by this loop, and closed
    /// at DONE, early break, or before a function-level return.
    ForIn {
        source: TE,
        handle_slot: u32,
        value_slot: u32,
        body: Vec<TStmt>,
    },
    If(Vec<(TE, Vec<TStmt>)>, Option<Vec<TStmt>>),
    /// `while`, `loop` and C-style `for`: `cond` absent means unconditional;
    /// `update` runs after the body and after `continue`.
    Loop {
        cond: Option<TE>,
        body: Vec<TStmt>,
        update: Vec<TStmt>,
    },
    Break,
    Continue,
    Block(Vec<TStmt>),
    /// a path the checker proved impossible (after an exhaustive match)
    /// Stops the program with this panic code. Cleanup runs, `catch` does not.
    Panic(i32),
    Unreachable,
    /// Suspension point inside a `susp` callable (atto.task.v1). Only the
    /// task planner consumes it; `dest` receives the resumed value.
    Suspend { op: TSuspend, dest: Option<u32> },
}

/// What a suspension asks the host OresScheduler to do.
#[derive(Clone, Debug)]
pub enum TSuspend {
    /// `await f(args)` of a suspending callable: run it, resume with its result.
    Call { function: u32, args: Vec<TE> },
    /// `await future`: park until the Future<int> token settles.
    Await(TE),
    /// `task { }` / `do task { }`: start a synthetic suspending callable.
    Spawn { function: u32, args: Vec<TE>, detached: bool },
    /// `await sleeper(ms)`: park on a host reactor timer.
    Sleep(TE),
}

// A typed immediately-ready scalar await is an ordinary value evaluation,
// not a host request. Keep this internal to checking; no new task ABI status.
enum CheckedSuspension {
    Ready(TE),
    Pending(TSuspend),
}
impl CheckedSuspension {
    fn into_stmt(self, dest: Option<u32>) -> TStmt {
        match self {
            Self::Ready(value) => match dest {
                Some(slot) => TStmt::Set(slot, value),
                None => TStmt::Expr(value),
            },
            Self::Pending(op) => TStmt::Suspend { op, dest },
        }
    }
}

/// One step of a planned task state machine; addressed by its resume PC.
#[derive(Clone, Debug)]
pub enum TTaskStep {
    /// Straight-line typed statements with no suspension, return or escaping
    /// branch: emitted by the ordinary statement emitter, then PC+1.
    Run(Vec<TStmt>),
    Guard { condition: TE, on_false: u32 },
    /// `back` edges spend the per-turn fuel and may cooperate.
    Jump { to: u32, back: bool },
    /// Persist locals, publish the request, return the step status.
    Suspend(TSuspend),
    /// First step after a suspension: store the host-delivered wake value.
    Receive { dest: u32, ty: Type },
    Return(Option<TE>),
    Unreachable,
}

/// A suspending callable lowered to a resumable state machine.
#[derive(Clone, Debug)]
pub struct TTask {
    pub function: u32,
    pub steps: Vec<TTaskStep>,
}

#[derive(Clone, Debug)]
pub struct TFunc {
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Type,
    /// declared locals after the parameters
    pub locals: Vec<Type>,
    pub body: Vec<TStmt>,
}

/// Typed, bounded suspension instructions for the admitted guest-Wasm profile.
/// Each instruction is addressed by a stable generator resume PC.
#[derive(Clone, Debug)]
pub enum TGenStep {
    Yield(TE),
    Delegate { function: u32, arg: TGenArg },
    CountTo { start: i64 },
    Set { local: u32, value: TE },
    Guard { condition: TE, on_false: u32 },
    Jump { to: u32 },
    Done,
}

#[derive(Clone, Copy, Debug)]
pub enum TGenArg {
    None,
    Literal(i64),
    Parameter,
}

#[derive(Clone, Debug)]
pub struct TGenerator {
    pub function: u32,
    pub steps: Vec<TGenStep>,
    /// Number of arena-resident i64 locals retained across next() calls.
    pub locals: u32,
    /// Bitset of locals live after each resume PC for typed CFG plans.
    /// An empty vector is the legacy CountTo/yield* specialization.
    pub live_after: Vec<u16>,
}

/// One actor type: its state initializers and receive handler.
#[derive(Clone, Debug)]
pub struct TActor {
    pub name: String,
    pub kind: ActorKind,
    /// Verified ingress wire type, never inferred from host-supplied payload.
    pub payload: Type,
    /// How many values the payload can have when it is a bool or an enum.
    pub payload_values: Option<u32>,
    /// `(state global, initializer)` in declaration order.
    pub inits: Vec<(u32, TE)>,
    /// What the initializers need, in the slots after the actor type and the
    /// locals of earlier actors.
    pub init_locals: Vec<Type>,
    /// The same fields by name, for the hot-upgrade state manifest.
    pub state: Vec<crate::actor_state_manifest_v1::StateField>,
    /// Function index of `receive(value: i64, sequence: i64)`.
    pub receive: Option<u32>,
}

/// Payload of the ordinary throw that failed integer arithmetic raises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArithErrors {
    /// Only cleanup can run and nothing can read the error: the payload is
    /// the negated panic code, so the module needs no memory.
    Coded,
    /// A handler can read the error: allocate an Error record carrying one of
    /// these packed messages (overflow, zero divisor, shift count).
    Records([i64; 3]),
}

#[derive(Clone, Debug)]
pub struct TProgram {
    pub funcs: Vec<TFunc>,
    pub generators: Vec<TGenerator>,
    /// Planned suspending callables (atto.task.v1); task type = index.
    pub tasks: Vec<TTask>,
    /// main is suspending: export the task ABI instead of `main`.
    pub task_main: bool,
    pub main: u32,
    pub imports: Vec<Import>,
    pub data: Vec<u8>,
    /// Classes exist: the module owns a bounded bump heap.
    pub heap: bool,
    /// Types of the actor-state globals, indexed by `TExpr::GlobalGet`.
    pub globals: Vec<Type>,
    /// The fields of every variant, for each `Type::Data` that actor state can reach.
    pub state_records: BTreeMap<u32, Vec<Vec<Type>>>,
    pub actors: Vec<TActor>,
    /// String values exist: the module carries memory and the string helpers.
    pub strings: bool,
    /// Emit one module-private Wasm EH tag only when ordinary throw/trap exists.
    pub guest_eh: bool,
    /// A second private tag for `raise` (escalated failure).
    pub raise_tag: bool,
    /// A guest-global active-catch counter exists because some `recover`
    /// must defer to an outer caller's catch or trap (two-phase dispatch).
    pub catch_depth: bool,
    /// How failed integer arithmetic throws its ordinary Error. `Some` only
    /// when a guest handler or cleanup could run; see `wasm::arith_fault`.
    pub arith_errors: Option<ArithErrors>,
}

/// Size in bytes of every field slot in a class instance.
pub const FIELD_BYTES: u32 = 8;

struct FieldInfo {
    name: String,
    ty: Type,
    visibility: FieldVisibility,
    mode: FieldMode,
    /// Do not conflate Val, Final and Const with the browser storage mode.
    binding: FieldBinding,
    /// Declared without an initializer, so the constructor must assign it
    /// before any read; the CFG gate proves assignment.
    deferred: bool,
    /// Future referent-write authorization is independent of rebinding.
    #[allow(dead_code)]
    referent_mutable: bool,
    /// Declared without a binding word; methods may not write it.
    implicit_binding: bool,
    /// byte offset (classes) or state global (actors)
    slot: u32,
}

impl FieldInfo {
    /// Without an initializer, the constructor assigns this field exactly
    /// once. A field with no binding word is 'val' here (atto-spec
    /// class-field-binding-defaults-v2).
    fn assign_once(&self) -> bool {
        !self.binding.rebindable() || self.implicit_binding
    }
}

#[derive(Clone)]
struct MethodInfo {
    name: String,
    public: bool,
    is_static: bool,
    mutable_receiver: bool,
    idx: u32,
    params: Vec<Type>,
    ret: Type,
    /// Every `return` gives an object made in the body, see `fresh_returns`.
    returns_new: bool,
}

/// The v2 guest mailbox carries one i64. A nominal envelope may expose a
/// single public integer projection, never the sender's object address.
/// Keep the nominal type through admission and compare it before lowering.
fn integer_mail_field(classes: &[ClassInfo], ty: Type) -> Option<&FieldInfo> {
    let Type::Class(id) = ty else { return None };
    let class = classes.get(id as usize)?;
    let [field] = class.fields.as_slice() else { return None };
    (!class.state_container && class.methods.is_empty() && class.ctor_idx.is_none()
        && field.visibility == FieldVisibility::Public && field.ty == Type::Int)
        .then_some(field)
}

struct ClassInfo {
    name: String,
    /// Distinct protected-state nominal declaration (single Worker-local profile).
    state_container: bool,
    // Constructor-free, permanently immutable scalar storage only.
    immutable_copy_leaf: bool,
    fields: Vec<FieldInfo>,
    methods: Vec<MethodInfo>,
    new_idx: u32,
    /// AOT-generated, private per-concrete-class copier, present only after
    /// proving every slot is scalar or a permanently immutable leaf.
    deep_copy_idx: Option<u32>,
    shallow_copy_idx: Option<u32>,
    ctor_idx: Option<u32>,
    ctor_params: Vec<Type>,
}

struct ActorInfo {
    name: String,
    fields: Vec<FieldInfo>,
    methods: Vec<MethodInfo>,
    receive_idx: Option<u32>,
    receive_suspends: bool,
    payload: Type,
}

fn store_string(data: &mut Vec<u8>, text: &str, pos: Pos) -> R<(u32, u32)> {
    if data.len() + text.len() > MAX_STRING_DATA {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too much string literal data"));
    }
    let offset = data.len() as u32;
    data.extend_from_slice(text.as_bytes());
    Ok((offset, text.len() as u32))
}

fn constant_default(value: &DefaultLiteral, ty: Type, tmp: u32, pos: Pos, data: &mut Vec<u8>) -> R<TE> {
    match (value, ty) {
        (DefaultLiteral::Int(n), Type::Int) => Ok(TE { ty, e: TExpr::I64(*n) }),
        (DefaultLiteral::Int(n), Type::OptionInt) => Ok(TE { ty, e: TExpr::AdtNew {
            tag: 1, payload: Some(Box::new(TE { ty: Type::Int, e: TExpr::I64(*n) })), tmp,
        }}),
        (DefaultLiteral::Str(text), Type::OptionStr) => {
            let (offset, len) = store_string(data, text, pos)?;
            let payload = TE { ty: Type::Str, e: TExpr::StrConst(offset, len) };
            Ok(TE { ty, e: TExpr::AdtNew { tag: 1, payload: Some(Box::new(payload)), tmp } })
        }
        (DefaultLiteral::None, Type::OptionInt | Type::OptionStr) => Ok(TE { ty, e: TExpr::AdtNew {
            tag: 0, payload: None, tmp,
        }}),
        _ => Err(type_err(pos, "default literal does not match formal type")),
    }
}

type OverloadTable = BTreeMap<(String, usize), Vec<(u32, Vec<Type>, Type)>>;

struct Globals<'a> {
    /// How calls pass `mut` and `rebind` class parameters.
    receives: receives::PassingTable,
    /// Functions and methods whose result has no other owner, by index.
    gives_owner: BTreeSet<u32>,
    /// Checking a body only to see whether it passes: export nothing.
    probing: bool,
    /// How the probed body receives its own parameters; calls use `receives`.
    trial: Vec<Option<receives::Passing>>,
    pure_indices: PureCalls,
    sigs: BTreeMap<(String, usize), (u32, Vec<Type>, Type)>,
    /// (name, arity) of top-level `susp`/`suspends` callables.
    suspending: BTreeSet<(String, usize)>,
    /// Those of them that are ordinary callables which start a task.
    starters: &'a task_desugar::Starters,
    overloads: OverloadTable,
    presence_families: BTreeMap<String, Vec<(u32, Vec<crate::call_presence_v2::Formal>, Type)>>,
    omission_defaults: Vec<Vec<Option<DefaultLiteral>>>,
    names: BTreeMap<String, Vec<usize>>,
    classes: Vec<ClassInfo>,
    enums: &'a [EnumDecl],
    /// The enums that need a record, with their type arguments.
    data: &'a EnumTable<'a>,
    consts: crate::file_constants::Table,
    actors: Vec<ActorInfo>,
    type_names: &'a [(String, Pos)],
    extension_imports: &'a [crate::extension_methods::Activation],
    /// The declared functions. Methods have the indexes after them.
    funcs: &'a [Func],
    /// Calls from an actor to a function: actor, function, place.
    actor_calls: std::cell::RefCell<Vec<(u32, u32, Pos)>>,
}

/// Where the code being checked lives.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    TopLevel,
    /// class `c`: `ctor` for the constructor body; static methods have no self
    Class {
        c: u32,
        ctor: bool,
        is_static: bool,
    },
    /// actor `a`; state is reached through `self`
    Actor {
        a: u32,
    },
    /// a field initializer: constant expressions only
    FieldInit {
        actor: bool,
    },
}

struct Local {
    name: String,
    slot: u32,
    ty: Type,
    permissions: BindingPermissions,
    /// `Some(payload)` for the `ActorMail<T>` parameter of receive
    mail: Option<Type>,
}

/// None identifies a whole owner; Some is an authenticated scalar field slot.
#[derive(Clone, Copy, PartialEq)]
struct ScopedLoan { owner: u32, field: Option<u32>, mutable: bool }

// None accumulator means no fall-through predecessor has contributed yet;
// an empty map means a real predecessor with every slot live. Never confuse them.
fn join_moved_predecessor(
    after: &mut Option<BTreeMap<u32, Option<Pos>>>,
    predecessor: &BTreeMap<u32, Option<Pos>>,
) {
    let Some(out) = after.as_mut() else {
        *after = Some(predecessor.clone());
        return;
    };
    for (slot, origin) in out.iter_mut() {
        if predecessor.get(slot) != Some(origin) {
            *origin = None;
        }
    }
    for &slot in predecessor.keys() {
        out.entry(slot).or_insert(None);
    }
}

#[cfg(test)]
mod move_origin_join_tests {
    use super::*;

    #[test]
    fn actual_join_matches_membership_union_and_unanimous_origin() {
        let a = Pos { line: 1, col: 1 };
        let b = Pos { line: 2, col: 1 };
        let states = [None, Some(None), Some(Some(a)), Some(Some(b))];
        let maps: Vec<_> = states.iter().flat_map(|x| states.iter().map(move |y| {
            [*x, *y].into_iter().enumerate().filter_map(|(i, s)| s.map(|p| (i as u32, p))).collect::<BTreeMap<_, _>>()
        })).collect();
        for first in &maps {
            let mut empty = None;
            join_moved_predecessor(&mut empty, first);
            assert_eq!(empty.as_ref(), Some(first));
            for second in &maps {
                for third in &maps {
                    let mut acc = None;
                    for m in [first, second, third] { join_moved_predecessor(&mut acc, m); }
                    let actual = acc.unwrap();
                    for slot in 0..2 {
                        let inputs = [first.get(&slot), second.get(&slot), third.get(&slot)];
                        let deny = inputs.iter().any(|s| s.is_some());
                        assert_eq!(actual.contains_key(&slot), deny);
                        let expected = if inputs.iter().all(|s| *s == inputs[0]) {
                            inputs[0].copied().flatten()
                        } else { None };
                        assert_eq!(actual.get(&slot).copied().flatten(), expected);
                    }
                }
            }
        }
    }
}
// Test-only observation of the actual checker state at a copy expression.
// These are lexical slot facts, not a complete alias/descendant inventory.
// No production decision may consume this diagnostic record.
#[cfg(test)]
#[derive(Debug, PartialEq, Eq)]
struct CopyLocalObservation {
    slot: u32,
    concrete_class: u32,
    fresh_root_marker: bool,
    moved: bool,
    borrowed_binder: bool,
    shared_loans: usize,
    exclusive_loans: usize,
}
#[cfg(test)]
std::thread_local! {
    static COPY_LOCAL_OBSERVATIONS: std::cell::RefCell<Option<Vec<CopyLocalObservation>>> =
        const { std::cell::RefCell::new(None) };
}

// Restricted straight-line test replay. Object IDs are abstract creation
// events, not runtime addresses. Never use this test ledger for admission.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootEvent {
    New { dest:u32, class:u32 },
    Move { source:u32, dest:u32, class:u32 },
    Copy { source:u32, dest:u32, class:u32 },
    Unknown,
}
#[cfg(test)]
std::thread_local! {
    static ROOT_EVENTS: std::cell::RefCell<Option<Vec<RootEvent>>> =
        const { std::cell::RefCell::new(None) };
}

struct FnCx<'a> {
    g: &'a Globals<'a>,
    owner: Owner,
    /// Linked file whose extensions are active here; empty for the entry file.
    /// `None` for a lifted lambda, whose source file is not recorded.
    extension_scope: Option<String>,
    /// Which constants this code can name.
    const_scope: crate::file_constants::Scope,
    ret: Type,
    scopes: Vec<Vec<Local>>,
    locals: Vec<Type>,
    nparams: u32,
    loops: u32,
    /// First slot declared inside each enclosing loop body.
    loop_floors: Vec<u32>,
    /// Per open loop: the ownership state on its `break` and `continue` edges.
    loop_edges: Vec<paths::LoopEdges>,
    /// Per open `try`: the ownership state wherever an error can leave it.
    throwing: Vec<paths::Throwing>,
    /// Loans that nothing uses after the `if` being checked. Each arm ends
    /// them after its own last use.
    arm_loans: Vec<(u32, String)>,
    /// Loans that nothing uses after the loop being checked. A `break` ends them.
    loop_loans: Vec<(u32, String)>,
    /// Loans from around the innermost `try` that no code uses which can run
    /// after an error here. `None` outside every `try`, where an error leaves
    /// the function.
    throw_loans: Option<Vec<(u32, String)>>,
    /// Scopes around the innermost `try`. Its handlers can still use their loans
    /// after a `return`.
    handler_scopes: usize,
    /// Immutable integer parameters proved strictly positive on this path.
    positive_divisor_params: BTreeSet<u32>,
    /// Existing may-moved membership, with optional checked-input origin.
    /// Unguarded branch joins retain only unanimous origins.
    moved: BTreeMap<u32, Option<Pos>>,
    /// Directly constructed class roots, also after a move into another local;
    /// never aliases received from calls/fields.
    fresh_class_roots: BTreeSet<u32>,
    /// Stable CLASS borrow provenance; expiry never grants ownership.
    borrowed_slots: BTreeSet<u32>,
    /// Mutable scalar field aliases. Every read and write goes to the owner's
    /// field, so an alias whose loan has ended has no value of its own.
    mutable_field_aliases: BTreeSet<u32>,
    /// Set only while a named owner is evaluated as the base of a field read.
    projecting_owner: bool,
    nll_fuel: usize,
    /// Source-local frozen shared handles in the bounded leaf-class profile.
    /// These are still ordinary Wasm i32 object offsets. The existing guest
    /// bump heap does not have reference counting or deterministic class drop;
    /// no general Shared<T>, nested graph or cross-actor sharing is admitted.
    shared_handles: BTreeSet<u32>,
    /// Borrowed class locals keyed by their own slot.
    loans: paths::Loans,
    windows: BTreeMap<u32, scalar_arrays::Window>,
    /// Loans held for the arguments of calls being checked.
    call_loans: u32,
    /// Parameters marked `rebind` without `mut`.
    read_only_params: BTreeSet<u32>,
    /// Proven typed compile-time scalar bindings only; ordinary locals never enter.
    const_scalars: BTreeMap<u32, ConstScalar>,
    /// The `const` pairs, whose key and value the compiler knows.
    const_pairs: BTreeSet<u32>,
    /// Compiler-issued lexical protected state permissions.
    state_write_scope: bool,
    state_read_scope: bool,
    imports: &'a mut Vec<Import>,
    data: &'a mut Vec<u8>,
    /// Unwind slots, allocated on the first try/defer/recover.
    unwind: Option<(Option<u32>, u32, u32, u32, u32)>,
    /// > 0 while checking an isolated defer/recover body.
    cleanup_depth: u32,
    /// The type that the next variant or ternary must have, when it is an enum
    /// with a record. `consume_as` sets it for one expression.
    expected_data: Option<Type>,
    /// The next variant is returned, so a plain local in it is given up.
    returned_variant: bool,
    /// Only a checked literal Boolean may prove a ternary arm unreachable.
    dead_division_arm: bool,
    declared_pure: bool,
    value_region: bool,
    cleanup_io_shadow: [bool; 3],
    telemetry_aliases: Vec<String>,
    /// Cursor binder of the recovery callback being checked.
    recover_cursor: Option<String>,
    /// Non-escaping error-view binder; only explicitly admitted read-only
    /// properties may be lowered from the compiler-owned unwind slots.
    recover_error: Option<String>,
    catch_views: Vec<(String, ErrorHandleSlot)>,
    /// Opt-in L3 ownership-event export (`borrow_export`); `None` normally.
    trace: Option<crate::borrow_export::FnTrace>,
    loan_census: Option<crate::loan_binding_census::Record>,
    /// Opt-in AttoIndex fact export (`index_export`); `None` normally.
    ix: Option<crate::index_export::FnIx>,
    cov_fn: Option<(u32, String)>,
    cov_next_statement: usize,
    cov_next_event: usize,
    /// Guard ordinal shared with AttoIndex (`<fn>/g<n>`), counted with or
    /// without indexing so branch-arm probe keys match (atto.tool-hooks.v1).
    guard_seq: u32,
    /// Checking the body of a top-level `susp` callable: await is legal.
    suspending: bool,
    /// Resolving the operand of `await`: the only admitted use of a Future.
    consuming_future: bool,
    // Exact original scalar return literal mismatch, not a guessed global span.
    project_return_mismatch: Option<Pos>,
}

type R<T> = Result<T, Diagnostic>;
/// Compiler-owned slots and isolated bindings for one cleanup factory.
type CleanupCaptured = (Vec<(u32, TE)>, Vec<Local>);

fn string_member_err(name: &str, pos: Pos) -> Diagnostic {
    match name {
        "replace_literal" | "split_literal" | "is_identifier" | "is_route_segment" => Diagnostic::new(
            pos,
            "E_UNSUPPORTED",
            format!("string.{name} is not supported by the browser compiler yet"),
        ),
        _ => Diagnostic::new(pos, "E_UNBOUND", format!("unknown string member '{name}'")),
    }
}

fn type_err(pos: Pos, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, "E_TYPE", msg)
}

impl Globals<'_> {
    fn tn(&self, t: Type) -> String {
        match t {
            Type::Class(i) if self.is_tuple(t) => {
                let parts: Vec<_> = self.classes[i as usize].fields.iter().map(|f| self.tn(f.ty)).collect();
                format!("Tuple<{}>", parts.join(", "))
            }
            Type::Class(i) => data_enums::shown(&self.classes[i as usize].name).to_owned(),
            Type::Enum(i) => self.enums[i as usize].name.clone(),
            Type::Data(i) => self.data.get(i).name.clone(),
            Type::EnumOf(i) => self.data.uses[i as usize].name.clone(),
            Type::ActorRef(i) => format!("ActorRef<{}>", self.actors[i as usize].name),
            Type::Named(i) | Type::NamedRef(i) | Type::Callable(i) => self.type_names[i as usize].0.clone(),
            t => t.name().to_string(),
        }
    }

    /// Whether this is the class that stores a tuple.
    fn is_tuple(&self, t: Type) -> bool {
        matches!(t, Type::Class(c) if self.classes[c as usize].name.starts_with(crate::tuple_binding_lower::PREFIX))
    }

    fn class(&self, name: &str) -> Option<u32> {
        self.classes.iter().position(|c| c.name == name).map(|i| i as u32)
    }
    fn enum_(&self, name: &str) -> Option<u32> {
        self.enums.iter().position(|c| c.name == name).map(|i| i as u32)
    }
    fn actor(&self, name: &str) -> Option<u32> {
        self.actors.iter().position(|c| c.name == name).map(|i| i as u32)
    }
}

/// Resolve parser type names against the declaration tables.
fn resolve(t: Type, type_names: &[(String, Pos)], classes: &[String], enums: &EnumTable, actors: &[String]) -> R<Type> {
    resolve_with(t, &[], &TypeScope { type_names, classes, enums, actors })
}

/// The declarations that a written type can name.
#[derive(Clone, Copy)]
struct TypeScope<'a> {
    type_names: &'a [(String, Pos)],
    classes: &'a [String],
    enums: &'a EnumTable<'a>,
    actors: &'a [String],
}

/// `params` are the type parameters that the type is written under.
fn resolve_with(t: Type, params: &[(&str, Type)], scope: &TypeScope) -> R<Type> {
    let TypeScope { type_names, classes, enums, actors } = *scope;
    Ok(match t {
        // Internal Error identities are not yet an admitted source value type.
        Type::Error => return Err(Diagnostic::new(Pos::default(), "E_UNSUPPORTED_TYPE",
            "first-class Error values require validated ownership and escape analysis")),
        Type::ResultError(_) if classes.iter().chain(actors).any(|name| name == "Error")
            || enums.decls.iter().any(|e| e.name == "Error") =>
            return Err(Diagnostic::new(Pos::default(), "E_RESERVED",
                "Result<T,Error> uses the built-in Error, which this program redeclares")),
        Type::Named(i) => {
            let (n, pos) = &type_names[i as usize];
            if let Some((_, ty)) = params.iter().find(|(name, _)| name == n) {
                *ty
            } else if let Some(c) = classes.iter().position(|c| c == n) {
                Type::Class(c as u32)
            } else if let Some(e) = enums.decls.iter().position(|e| e.name == *n) {
                if enums.decls[e].is_data() { enums.named(e as u32, &[], params, *pos, scope)? } else { Type::Enum(e as u32) }
            } else if actors.iter().any(|a| a == n) {
                return Err(type_err(*pos, format!("'{n}' is an actor; its references have type ActorRef<{n}>")));
            } else {
                return Err(Diagnostic::new(*pos, "E_UNKNOWN_TYPE", format!("unknown type '{n}'")));
            }
        }
        Type::EnumOf(i) => enums.written(i, params, scope)?,
        Type::Callable(_) => {
            // function_values replaces the type of every local, parameter and
            // result. What is left is a field, a message or a type argument.
            let signature = callable_ir::CallableSignature::from_source_type(
                t, type_names, Pos { line: 1, col: 1 })?;
            return Err(Diagnostic::new(
                type_names[match t { Type::Callable(i) => i as usize, _ => unreachable!() }].1,
                "E_UNSUPPORTED",
                format!("a function of type {} can only be a local, a parameter or a result",
                    signature.source_spelling()),
            ));
        }
        Type::NamedRef(i) => {
            let (n, pos) = &type_names[i as usize];
            match actors.iter().position(|a| a == n) {
                Some(a) => Type::ActorRef(a as u32),
                None => return Err(type_err(*pos, format!("ActorRef<{n}> needs an actor type, and '{n}' is not one"))),
            }
        }
        t => t,
    })
}

/// No actor names its state directly, serial actors included. A serial actor
/// handles one message at a time, so its guard needs no lock, but the source
/// looks the same.
fn sealed_actor_state(actor: &ActorInfo, field: &str, pos: Pos) -> Diagnostic {
    Diagnostic::new(pos, "E_SEALED", format!(
        "state '{field}' of actor '{0}' cannot be read or written directly; use self.handle_state(critical-read |s| -> s.{field}) or self.handle_state(critical-write |s| -> {{ ... }})",
        actor.name))
}

fn isolation(pos: Pos, actor: &str, what: &str, name: &str) -> Diagnostic {
    Diagnostic::new(
        pos,
        "E_ISOLATION",
        format!(
            "actor '{actor}' cannot implicitly access {what} '{name}'; move the dependency to another source unit and import it explicitly"
        ),
    )
}

/// Field initializers run while the object is under construction: the Java
/// reference forbids calls there, and this compiler admits only constants.
fn const_init(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Float(_) | ExprKind::Str(_) => true,
        ExprKind::Unary(_, a) | ExprKind::Ascribe(a, _, _) => const_init(a),
        ExprKind::Binary(_, a, b) => const_init(a) && const_init(b),
        ExprKind::Ternary(c, a, b) => const_init(c) && const_init(a) && const_init(b),
        ExprKind::Member(base, _) => matches!(base.kind, ExprKind::Var(_)),
        ExprKind::New(name, args) => crate::ast::variant_parts(name).is_some() && args.iter().all(const_init),
        _ => false,
    }
}

/// Validate locally decidable generator item/delegation types before the
/// deliberate guest-Wasm continuation gate. This is not full expression
/// inference: unresolved/compound expressions remain fail-closed until the
/// generator IR and ownership-aware checker are implemented.
fn precheck_generator_body(body: &[Stmt], funcs: &[Func]) -> R<()> {
    for stmt in body {
        match stmt {
            Stmt::Yield(expr, _) => {
                if matches!(&expr.kind, ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Float(_)) {
                    return Err(Diagnostic::new(expr.pos, "E_TYPE",
                        "Generator<int> can only yield int items"));
                }
            }
            Stmt::YieldFrom(expr, _) => {
                match &expr.kind {
                    ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Float(_) => {
                        return Err(Diagnostic::new(expr.pos, "E_TYPE",
                            "yield* requires a generator/iterator, not a scalar"));
                    }
                    ExprKind::Call(name, args) => {
                        if let Some(target) = funcs.iter().find(|f|
                            f.name == *name && f.params.len() == args.len())
                        {
                            if !target.is_generator || target.ret != Type::GeneratorInt {
                                return Err(Diagnostic::new(expr.pos, "E_TYPE",
                                    format!("yield* target '{name}' is not a Generator<int>")));
                            }
                        }
                    }
                    _ => {}
                }
            }
            Stmt::If { arms, otherwise, .. } => {
                for (_, branch) in arms {
                    precheck_generator_body(branch, funcs)?;
                }
                if let Some(branch) = otherwise {
                    precheck_generator_body(branch, funcs)?;
                }
            }
            Stmt::While { body, .. } | Stmt::Loop { body, .. }
            | Stmt::ForIn { body, .. } | Stmt::Block(body) => {
                precheck_generator_body(body, funcs)?;
            }
            Stmt::For { body, .. } => precheck_generator_body(body, funcs)?,
            Stmt::Match { arms, .. } => {
                for arm in arms {
                    precheck_generator_body(&arm.body, funcs)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The first executable for-in profile has no exception unwinder for
/// arbitrary user calls inside the loop. Restrict the body to effect-free
/// scalar expressions, local mutations, conditional control-flow, and early
/// return/break/continue. Checked arithmetic traps terminate the Wasm
/// instance, and no guest iterator is allowed to escape that instance.
fn generator_forin_scalar_expr(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) |
        ExprKind::Str(_) | ExprKind::Var(_) => true,
        ExprKind::Unary(_, a) => generator_forin_scalar_expr(a),
        ExprKind::Binary(_, a, b) => generator_forin_scalar_expr(a)
            && generator_forin_scalar_expr(b),
        // `set x <- value` has no effect of its own.
        ExprKind::Ownership(OwnershipOp::BindingTransfer, false, a) => generator_forin_scalar_expr(a),
        ExprKind::Ternary(a, b, c) => generator_forin_scalar_expr(a)
            && generator_forin_scalar_expr(b) && generator_forin_scalar_expr(c),
        _ => false,
    }
}

fn generator_forin_safe_body(body: &[Stmt]) -> bool {
    body.iter().all(|s| match s {
        Stmt::Bind { init, .. } | Stmt::Assign { value: init, .. } =>
            generator_forin_scalar_expr(init),
        Stmt::If { arms, otherwise, .. } =>
            arms.iter().all(|(cond, branch)|
                generator_forin_scalar_expr(cond) && generator_forin_safe_body(branch))
                && otherwise.as_ref().is_none_or(|b| generator_forin_safe_body(b)),
        Stmt::Block(b) => generator_forin_safe_body(b),
        Stmt::Return(Some(e), _) => generator_forin_scalar_expr(e),
        Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => true,
        _ => false,
    })
}

/// Reject delegation cycles before code generation so an actor cannot
/// recursively allocate child frames without ever yielding an item.
/// The admitted graph is statically resolved and each frame has at most
/// one live delegated child; depth is bounded independently of wasm stacks.
fn validate_generator_graph(gens: &[TGenerator], p: &Program) -> R<()> {
    fn visit(node: usize, depth: u32, colors: &mut [u8],
             gens: &[TGenerator], p: &Program) -> R<()> {
        if colors[node] == 1 {
            return Err(Diagnostic::new(p.funcs[node].pos, "E_GENERATOR_CYCLE",
                "generator yield* delegation must be acyclic"));
        }
        if colors[node] == 2 { return Ok(()); }
        if depth > 64 {
            return Err(Diagnostic::new(p.funcs[node].pos, "E_NESTING",
                "generator delegation chain exceeds 64 frames"));
        }
        colors[node] = 1;
        if let Some(gen) = gens.iter().find(|g| g.function as usize == node) {
            for step in &gen.steps {
                if let TGenStep::Delegate { function, .. } = step {
                    visit(*function as usize, depth + 1, colors, gens, p)?;
                }
            }
        }
        colors[node] = 2;
        Ok(())
    }
    let mut colors = vec![0; p.funcs.len()];
    for g in gens {
        visit(g.function as usize, 1, &mut colors, gens, p)?;
    }
    Ok(())
}

/// Only one immutable int parameter and one mutable counter are admitted.
/// A C-style for must use i <= limit, i++, and yield i without side effects.
fn generator_count_loop(f: &Func, stmt: &Stmt) -> Option<i64> {
    if f.params.len() != 1 || f.params[0].ty != Type::Int { return None; }
    let Stmt::For { init: Some(init), cond: Some(cond),
                    update: Some(update), body, .. } = stmt else { return None; };
    let Stmt::Bind { kind: BindKind::Let | BindKind::LetMutOwner, name, ty, init: initial, .. } =
        init.as_ref() else { return None; };
    if ty.is_some_and(|t| t != Type::Int) { return None; }
    let ExprKind::Int(Some(start)) = &initial.kind else { return None; };
    if *start > i64::MAX as u64 { return None; }
    let ExprKind::Binary(BinOp::Le, left, right) = &cond.kind else { return None; };
    if !matches!(&left.kind, ExprKind::Var(s) if s == name)
        || !matches!(&right.kind, ExprKind::Var(s) if s == &f.params[0].name) { return None; }
    let Stmt::Assign { name: update_name, value, .. } = update.as_ref() else { return None; };
    if update_name != name { return None; }
    let ExprKind::Binary(BinOp::Add, left, right) = &value.kind else { return None; };
    if !matches!(&left.kind, ExprKind::Var(s) if s == name)
        || !matches!(&right.kind, ExprKind::Int(Some(1))) { return None; }
    if body.len() != 1 || !matches!(&body[0],
        Stmt::Yield(Expr { kind: ExprKind::Var(s), .. }, _) if s == name) { return None; }
    Some(*start as i64)
}

/// Delegate arguments cannot evaluate arbitrary expressions or alias locals.
fn generator_arg(f: &Func, target: &Func, args: &[Expr]) -> Option<TGenArg> {
    match (target.params.as_slice(), args) {
        ([], []) => Some(TGenArg::None),
        ([p], [arg]) if p.ty == Type::Int => match &arg.kind {
            ExprKind::Int(Some(n)) if *n <= i64::MAX as u64 =>
                Some(TGenArg::Literal(*n as i64)),
            ExprKind::Var(name) if f.params.len() == 1
                && f.params[0].ty == Type::Int && *name == f.params[0].name =>
                Some(TGenArg::Parameter),
            _ => None,
        },
        _ => None,
    }
}

/// Gate every generated class copy against the **canonical** closed-world
/// AOT descriptor checker, vendored byte-identically from the independently
/// tested atto-borrow-checker.rs copy_graph_v1 module. No user annotations or
/// method names can mint a witness, and this does not admit actor sends.
fn compiler_copy_descriptors(classes: &[ClassInfo], pos: Pos) -> R<Vec<crate::copy_graph_v1::TypeDescriptor>> {
    use crate::copy_graph_v1::{Field as CopyField, FieldKind as CopyFieldKind,
        TypeDescriptor, MAX_COPY_TYPES, MAX_COPY_FIELDS};
    if classes.is_empty() || classes.len() > MAX_COPY_TYPES {
        return Err(Diagnostic::new(pos, "E_COPY_GRAPH_BUDGET", "class descriptor budget exceeded"));
    }
    // Preflight the complete inventory before any descriptor allocation.
    let mut total_fields = 0usize;
    for class in classes {
        total_fields = total_fields.checked_add(class.fields.len()).ok_or_else(||
            Diagnostic::new(pos, "E_COPY_GRAPH_BUDGET", "field descriptor budget exceeded"))?;
        if total_fields > MAX_COPY_FIELDS {
            return Err(Diagnostic::new(pos, "E_COPY_GRAPH_BUDGET", "field descriptor budget exceeded"));
        }
    }
    let mut layouts = Vec::with_capacity(classes.len());
    for (id, class) in classes.iter().enumerate() {
        let mut fields = Vec::with_capacity(class.fields.len());
        for (i, f) in class.fields.iter().enumerate() {
            let kind = match f.ty {
                Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_) =>
                    CopyFieldKind::Scalar,
                Type::Class(child) => {
                    let target = classes.get(child as usize).ok_or_else(||
                        Diagnostic::new(pos, "E_COPY_AOT_WITNESS", "invalid typed class field target"))?;
                    if !f.referent_mutable && target.immutable_copy_leaf {
                        CopyFieldKind::ImmutableShared
                    } else {
                        CopyFieldKind::OwnedMutable(child + 1)
                    }
                }
                _ => CopyFieldKind::Unresolved,
            };
            fields.push(CopyField { id: i as u32 + 1, kind });
        }
        layouts.push(TypeDescriptor {
            id: id as u32 + 1,
            parent: None,
            fields,
            deep_copy_witness: class.deep_copy_idx.is_some() && !class.state_container,
            shallow_copy_witness: class.shallow_copy_idx.is_some() && !class.state_container,
            sendable: false,
        });
    }
    Ok(layouts)
}

// The production path still uses canonical admission without a scoped bypass.
fn authenticate_flat_copy_aot(classes: &[ClassInfo], ci: u32, pos: Pos, mode: crate::copy_graph_v1::CopyMode) -> R<()> {
    use crate::copy_graph_v1::{admit_copy, CopyRequest};
    let layouts = compiler_copy_descriptors(classes, pos)?;
    let requested = ci.checked_add(1).ok_or_else(|| Diagnostic::new(
        pos, "E_COPY_AOT_WITNESS", "invalid concrete class identifier"))?;
    let plan = admit_copy(&layouts, CopyRequest {
        concrete_type: requested,
        static_type: requested,
        mode,
        actor_send: false,
    }).map_err(|err| Diagnostic::new(pos, err.0,
        "class lacks a complete, concrete, closed-world compiler-generated mode-specific copy witness"))?;
    // Only the fresh root is allocated. Proven permanently immutable leaves
    // retain identity in both modes; mutable graph copies still require a
    // separate identity memo and rollback-safe graph allocation plan.
    if plan.copied_type_ids != vec![requested] {
        return Err(Diagnostic::new(pos, "E_COPY_DEEP_UNSUPPORTED",
            "nested mutable class graph requires a memoized AOT copy runtime"));
    }
    Ok(())
}

/// Resolve generic Result declarations through the ordinary production AST
/// before backend or nominal representation erasure. The generic Result/Error
/// object ABI has no certified guest layout yet: validate identity and reject
/// rather than coercing it to the existing Result<int,string> tagged record.
fn validate_unlowered_nominal_types(p: &Program) -> R<()> {
    if p.newtypes.is_empty() && p.generic_results.is_empty() {
        return Ok(());
    }
    let mut graph = crate::newtype_typed_ir::NominalGraph::default();
    let mut names = std::collections::BTreeSet::new();
    for decl in &p.newtypes {
        if decl.public {
            return Err(Diagnostic::new(decl.pos, "E_UNSUPPORTED_TYPE",
                "public opaque newtype requires a verified cross-module nominal ABI"));
        }
        if p.classes.iter().any(|x| x.name == decl.name)
            || p.enums.iter().any(|x| x.name == decl.name)
            || p.actors.iter().any(|x| x.name == decl.name)
            || p.contracts.iter().any(|x| x.name == decl.name)
        {
            return Err(Diagnostic::new(decl.pos, "E_DUPLICATE",
                "newtype identity collides with a nominal class/enum/actor/contract"));
        }
        if !names.insert(decl.name.as_str()) {
            return Err(Diagnostic::new(decl.pos, "E_DUPLICATE",
                "duplicate nominal newtype declaration"));
        }
        if decl.representation != Type::Int {
            return Err(Diagnostic::new(decl.pos, "E_UNSUPPORTED_TYPE",
                "only exact i64 nominal storage has a validation contract"));
        }
        graph.declare("<private-module>", &decl.name,
            crate::newtype_const_generic_admission::Interval {
                low: decl.low, high: decl.high,
            }, decl.pos)?;
    }
    fn resolve_arg(
        p: &Program,
        names: &std::collections::BTreeSet<&str>,
        ty: Type,
        pos: Pos,
        error_position: bool,
    ) -> R<()> {
        match ty {
            Type::Named(i) => {
                let (name, at) = p.type_names.get(i as usize).ok_or_else(|| {
                    Diagnostic::new(pos, "E_UNSUPPORTED_TYPE", "invalid generic type symbol index")
                })?;
                if error_position {
                    if !matches!(name.as_str(), "Error" | "RangeError") {
                        return Err(Diagnostic::new(*at, "E_UNSUPPORTED_TYPE",
                            "generic Result Err must be a declared Error subclass"));
                    }
                } else if !names.contains(name.as_str()) && !p.classes.iter().any(|c| c.name == *name)
                    && !p.enums.iter().any(|e| e.name == *name)
                {
                    return Err(Diagnostic::new(*at, "E_UNKNOWN_TYPE",
                        format!("unknown Result success type '{name}'")));
                }
            }
            Type::GenericResult(i) => {
                let nested = p.generic_results.get(i as usize).ok_or_else(|| {
                    Diagnostic::new(pos, "E_UNSUPPORTED_TYPE", "invalid nested Result specialization")
                })?;
                resolve_arg(p, names, nested.ok, nested.pos, false)?;
                resolve_arg(p, names, nested.err, nested.pos, true)?;
            }
            Type::Int | Type::Bool | Type::Float | Type::Str | Type::ResultIntStr
                if !error_position => {}
            _ => return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                "unverified generic Result payload or Error-class type")),
        }
        Ok(())
    }
    for generic in &p.generic_results {
        resolve_arg(p, &names, generic.ok, generic.pos, false)?;
        resolve_arg(p, &names, generic.err, generic.pos, true)?;
    }
    let at = p.generic_results.first().map(|g| g.pos)
        .or_else(|| p.newtypes.first().map(|n| n.pos)).unwrap_or_default();
    Err(Diagnostic::new(at, "E_UNSUPPORTED_TYPE",
        "production nominal Result typed AST is admitted but owned RangeError objects, generic Wasm layout and public AOT ABI are not yet implemented"))
}

/// Shared declaration validation for the ordinary checker and restricted machine check-only path.
fn validate_nominal_declarations(p: &Program) -> R<()> {
    let mut seen: BTreeMap<&str, Pos> = BTreeMap::new();
    let decl_names = p
        .classes
        .iter()
        .map(|c| (c.name.as_str(), c.pos, "class"))
        .chain(p.enums.iter().map(|e| (e.name.as_str(), e.pos, "enum")))
        .chain(p.actors.iter().map(|a| (a.name.as_str(), a.pos, "actor")));
    for (name, pos, kind) in decl_names {
        if matches!(
            name,
            "And" | "Or" | "Xor" | "stdio" | "ActorRef" | "ActorMail" | "int" | "bool" | "boolean"
        ) || is_reserved_collection_or_loan_name(name) {
            return Err(Diagnostic::new(
                pos,
                "E_DUPLICATE",
                format!("'{name}' is a builtin and cannot be redefined"),
            ));
        }
        if seen.insert(name, pos).is_some() {
            return Err(Diagnostic::new(
                pos,
                "E_DUPLICATE",
                format!("duplicate type name '{name}' ({kind})"),
            ));
        }
    }
    for f in &p.funcs {
        if seen.contains_key(f.name.as_str()) {
            return Err(Diagnostic::new(
                f.pos,
                "E_DUPLICATE",
                format!("'{}' is already declared as a type", f.name),
            ));
        }
    }
    Ok(())
}

// Validate the emitted flat-copy typed IR, independently of its constructor.
// This is a structural check, not a proof of Wasm emission or runtime alias
// authority. Only the currently admitted scalar/immutable-leaf profile uses it.
fn audit_generated_flat_copy(info: &ClassInfo, me: Type, function: &TFunc, pos: Pos) -> R<()> {
    let invalid = || Diagnostic::new(pos, "E_COPY_AOT_WITNESS",
        "generated flat copy does not match the checked concrete field layout");
    let count = u32::try_from(info.fields.len()).map_err(|_| invalid())?;
    let bytes = count.checked_mul(FIELD_BYTES).ok_or_else(invalid)?.max(FIELD_BYTES);
    if !matches!(me, Type::Class(_)) || info.state_container ||
        function.params.as_slice() != [me] || function.ret != me ||
        function.locals.as_slice() != [me] ||
        function.body.len() != info.fields.len() + 2 {
        return Err(invalid());
    }
    let local = |v: &TE, expected: u32| {
        v.ty == me && matches!(&v.e, TExpr::Local(slot) if *slot == expected)
    };
    if !matches!(&function.body[0], TStmt::Set(1, value)
        if value.ty == me && matches!(&value.e, TExpr::Alloc(n) if *n == bytes)) {
        return Err(invalid());
    }
    for (i, field) in info.fields.iter().enumerate() {
        let expected = (i as u32).checked_mul(FIELD_BYTES).ok_or_else(invalid)?;
        if field.slot != expected { return Err(invalid()); }
        match &function.body[i+1] {
            TStmt::FieldSet { obj, offset, ty, value }
                if local(obj,1) && *offset == expected && *ty == field.ty &&
                   value.ty == field.ty => {
                if !matches!(&value.e, TExpr::FieldGet { obj: source, offset: from }
                    if local(source.as_ref(),0) && *from == expected) {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    if !matches!(function.body.last(), Some(TStmt::Return(Some(value))) if local(value,1)) {
        return Err(invalid());
    }
    Ok(())
}

impl ClassDecl {
    pub(crate) fn machine_event_eligible(&self) -> bool {
        !self.state_container && self.bases.is_empty() && self.implements.is_empty()
            && self.fields.is_empty() && self.methods.is_empty() && self.ctor.is_none()
    }
}

/// Resolve a machine event using the production nominal resolver, not the graph's
/// local spelling order. This does not prove Sendable, constructors or an ABI.
pub(crate) fn resolve_machine_event_class(p: &Program, event: &str, pos: Pos) -> R<u32> {
    validate_nominal_declarations(p)?;
    let classes: Vec<String> = p.classes.iter().map(|c| c.name.clone()).collect();
    let actors: Vec<String> = p.actors.iter().map(|a| a.name.clone()).collect();
    let names = [(event.to_owned(), pos)];
    match resolve(Type::Named(0), &names, &classes, &EnumTable::new(p), &actors)? {
        Type::Class(id) => {
            if !p.classes.get(id as usize).is_some_and(ClassDecl::machine_event_eligible) {
                return Err(Diagnostic::new(pos, "E_MACHINE_EVENT_TYPE", "restricted event requires an empty ordinary class"));
            }
            Ok(id)
        }
        _ => Err(Diagnostic::new(pos, "E_MACHINE_EVENT_TYPE", "event must be an ordinary class")),
    }
}
#[cfg(test)]
use crate::copy_graph_v1 as canonical;
#[cfg(test)]
#[path = "scoped_copy_inventory.rs"]
mod scoped_copy_inventory;

#[cfg(test)]
mod compiler_copy_descriptor_tests {
    use super::*;
    use crate::copy_graph_v1::{CopyMode, FieldKind};
    fn class(name: &str, fields: Vec<FieldInfo>, immutable: bool) -> ClassInfo {
        ClassInfo { name: name.into(), state_container: false, immutable_copy_leaf: immutable,
            fields, methods: vec![], new_idx: 0, deep_copy_idx: Some(1),
            shallow_copy_idx: Some(2), ctor_idx: None, ctor_params: vec![] }
    }
    fn field(ty: Type, referent_mutable: bool) -> FieldInfo {
        FieldInfo { name: "field".into(), ty, visibility: FieldVisibility::Public,
            mode: FieldMode::Final, binding: FieldBinding::Val,
            deferred: false, referent_mutable, implicit_binding: false, slot: 0 }
    }
    fn observe_copy(source: &str) -> Vec<CopyLocalObservation> {
        COPY_LOCAL_OBSERVATIONS.with(|r| { assert!(r.replace(Some(vec![])).is_none()); });
        let result = crate::compile(source);
        let records = COPY_LOCAL_OBSERVATIONS.with(|r| r.replace(None).unwrap());
        assert!(result.is_ok(), "{:?}", result.err());
        records
    }
    // Replay only known straight-line bindings in a fixture. The ledger
    // cannot certify branches, calls, field identities or external aliases.
    fn replay_roots(events:&[RootEvent]) -> Option<BTreeMap<u32,(u32,u32)>> {
        let mut roots:BTreeMap<u32,(u32,u32)>=BTreeMap::new();
        let mut next=0u32;
        for event in events {
            let (dest, value)=match *event {
                RootEvent::New { dest,class } => { next=next.checked_add(1)?; (dest,(next,class)) }
                RootEvent::Move { source,dest,class } => {
                    if source==dest || roots.contains_key(&dest) { return None; }
                    let value=roots.remove(&source)?;
                    if value.1!=class {return None;}
                    (dest,value)
                }
                RootEvent::Copy { source,dest,class } => {
                    let &(_,ty)=roots.get(&source)?;
                    if ty!=class {return None;}
                    next=next.checked_add(1)?;
                    (dest,(next,class))
                }
                RootEvent::Unknown => return None,
            };
            if roots.insert(dest,value).is_some() {return None;}
        }
        Some(roots)
    }
    // Test-only replay of actual checked constructor IR, not a runtime
    // identity proof. Zero-argument, scalar/direct-new field profile only.
    // Allocate once per *call occurrence*, not once per nominal type.
    fn replay_constructor(p:&TProgram, target:u32, class:Type, next:&mut u32,
                          depth:usize, edges:&mut BTreeMap<(u32,u32),u32>) -> Option<u32> {
        if depth>4 || *next>=64 || !matches!(class,Type::Class(_)) {return None;}
        let f=p.funcs.get(target as usize)?;
        if !f.params.is_empty() || f.ret!=class || f.locals.as_slice()!=[class] ||
            f.body.len()<2 || f.body.len()>66 {return None;}
        let local=|v:&TE| v.ty==class && matches!(&v.e,TExpr::Local(0));
        let bytes=((f.body.len()-2) as u32).checked_mul(FIELD_BYTES)?.max(FIELD_BYTES);
        if !matches!(&f.body[0],TStmt::Set(0,v) if v.ty==class && matches!(&v.e,TExpr::Alloc(n) if *n==bytes)) ||
            !matches!(f.body.last(),Some(TStmt::Return(Some(v))) if local(v)) {return None;}
        *next=next.checked_add(1)?;
        let root=*next;
        for (i,s) in f.body[1..f.body.len()-1].iter().enumerate() {
            let TStmt::FieldSet{obj,offset,ty,value}=s else{return None;};
            if !local(obj) || *offset!=i as u32*FIELD_BYTES || *ty!=value.ty {return None;}
            match (&value.e,*ty) {
                (TExpr::I64(_),Type::Int)=>{},
                (TExpr::Call(child,args),Type::Class(_)) if args.is_empty()=>{
                    let id=replay_constructor(p,*child,*ty,next,depth+1,edges)?;
                    if edges.insert((root,*offset),id).is_some(){return None;}
                }
                _=>return None,
            }
        }
        Some(root)
    }
    #[test]
    fn actual_source_copy_guests_compile_and_export_for_execution() {
        // Exercise the ordinary source -> checked IR -> Wasm pipeline.
        // These are the currently admitted scalar/immutable-leaf cases,
        // not a grant of mutable scoped-copy admission.
        let cases = [
            ("scalar", "define class Boxed as pub let int n = 20; end pub fnc main(): int { let a = new Boxed(); let b = a; let c = copy! b; let d = copy!! c; return d.n; }"),
            ("nested", "define class Leaf as pub val int n = 21; end define class Pair as pub val Leaf left = new Leaf(); pub val Leaf right = new Leaf(); end pub fnc main(): int { let a = new Pair(); let b = copy! a; let c = copy!! b; return b.left.n + c.right.n; }"),
        ];
        let dir=std::env::var_os("ATTO_COPY_SOURCE_FIXTURES").map(std::path::PathBuf::from);
        for (name, source) in cases {
            let wasm=crate::compile(source).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert_eq!(&wasm[..8],b"\0asm\x01\0\0\0");
            if let Some(dir)=&dir {
                std::fs::write(dir.join(format!("{name}.wasm")),wasm)
                    .expect("export actual source-compiled fixture");
            }
        }
    }

    #[test]
    fn checked_constructor_occurrences_have_distinct_descendant_identities() {
        let source="define class Leaf as pub val int n = 21; end define class Pair as pub val Leaf left = new Leaf(); pub val Leaf right = new Leaf(); end pub fnc main(): int { let a = new Pair(); let b = new Pair(); return a.left.n + b.right.n; }";
        let mut captured=None;
        let bytes=crate::compile_inner_mode(source,None,false,false,Some(&mut captured)).unwrap();
        assert_eq!(&bytes[..8],b"\0asm\x01\0\0\0");
        let p=captured.expect("ordinary checked IR");
        let main=&p.funcs[p.main as usize];
        let calls:Vec<_>=main.body.iter().filter_map(|s|match s {
            TStmt::Set(_,TE{e:TExpr::Call(target,args),ty:ty@Type::Class(_)}) if args.is_empty()=>Some((*target,*ty)),
            _=>None,
        }).collect();
        assert_eq!(calls.len(),2);
        assert_eq!(calls[0],calls[1]);
        let mut next=0;
        let mut edges=BTreeMap::new();
        let a=replay_constructor(&p,calls[0].0,calls[0].1,&mut next,0,&mut edges).unwrap();
        let b=replay_constructor(&p,calls[1].0,calls[1].1,&mut next,0,&mut edges).unwrap();
        assert_ne!(a,b);
        assert_eq!(next,6);
        assert_eq!(edges.len(),4);
        let ids:BTreeSet<_>=edges.values().copied().collect();
        assert_eq!(ids.len(),4);
        assert_eq!(edges.keys().copied().collect::<BTreeSet<_>>(),[(a,0),(a,FIELD_BYTES),(b,0),(b,FIELD_BYTES)].into_iter().collect());
        // Mutate the real typed constructor: duplicate physical field offset,
        // unknown child target, or incorrect child nominal type must fail closed.
        for variant in 0..3 {
            let mut invalid=p.clone();
            let body=&mut invalid.funcs[calls[0].0 as usize].body;
            if let TStmt::FieldSet{offset,value,..}=&mut body[2] {
                match variant {
                    0=>*offset=0,
                    1=>if let TExpr::Call(target,_) =&mut value.e {*target=u32::MAX;},
                    _=>value.ty=Type::Class(u32::MAX),
                }
            } else {panic!("expected constructor field");}
            assert!(replay_constructor(&invalid,calls[0].0,calls[0].1,&mut 0,0,&mut BTreeMap::new()).is_none());
        }
    }

    #[test]
    fn checked_binding_events_distinguish_object_creation_move_and_copy() {
        let source="define class Boxed as pub let int n = 20; end pub fnc main(): int { let a = new Boxed(); let b = a; let c = copy! b; let d = copy!! c; return d.n; }";
        ROOT_EVENTS.with(|r| assert!(r.replace(Some(vec![])).is_none()));
        let result=crate::compile(source);
        let events=ROOT_EVENTS.with(|r| r.replace(None).unwrap());
        assert!(result.is_ok(), "{:?}",result.err());
        let [RootEvent::New{dest:a,class},RootEvent::Move{source,dest:b,class:mc},
             RootEvent::Copy{source:cs,dest:c,class:cc},RootEvent::Copy{source:ds,dest:d,class:dc}]=events.as_slice()
             else {panic!("unexpected checked binding sequence: {events:?}")};
        assert_eq!((a,class),(source,mc));
        assert_eq!((b,class),(cs,cc));
        assert_eq!((c,class),(ds,dc));
        let roots=replay_roots(&events).unwrap();
        assert!(!roots.contains_key(a));
        assert_eq!(roots[b],(1,*class));
        assert_eq!(roots[c],(2,*class));
        assert_eq!(roots[d],(3,*class));
        assert_eq!(roots.len(),3);
        // Mutations: a consumed source, mismatched class, occupied destination,
        // and an unsupported event all fail closed in the replay.
        for invalid in [
            RootEvent::Copy{source:*a,dest:99,class:*class},
            RootEvent::Move{source:*b,dest:99,class:class+1},
            RootEvent::Copy{source:*b,dest:*c,class:*class},
            RootEvent::Unknown,
        ] {
            let mut mutant=events.clone();
            mutant.push(invalid);
            assert!(replay_roots(&mutant).is_none());
        }
    }
    #[test]
    fn actual_local_copy_observations_preserve_slot_and_freshness_distinctions() {
        let prefix="define class Boxed as pub let int n = 20; end ";
        let source=format!("{prefix}pub fnc main(): int {{ let a = new Boxed(); let b = copy! a; let c = copy!! b; return c.n; }}");
        let records=observe_copy(&source);
        assert_eq!(records.len(),2);
        assert_ne!(records[0].slot,records[1].slot);
        for r in records {
            assert!(r.fresh_root_marker && !r.moved && !r.borrowed_binder);
            assert_eq!(r.concrete_class,0);
            assert_eq!((r.shared_loans,r.exclusive_loans),(0,0));
        }
        // A move hands the marker on. A call result has it when the function
        // is known to make the object itself.
        for (init,fresh) in [("new Boxed()",true),("make()",true),("pass()",false)] {
            let source=format!("{prefix}fnc make(): Boxed {{ return new Boxed(); }} fnc pass(): Boxed {{ let p = make(); return p; }} pub fnc main(): int {{ let a = {init}; let b = a; let c = copy! b; return c.n; }}");
            let records=observe_copy(&source);
            assert_eq!(records.len(),1);
            assert!(records[0].fresh_root_marker == fresh && !records[0].moved, "{init}");
        }
    }
    #[test]
    fn compiler_descriptors_feed_shared_inventory_without_granting_copy() {
        let classes = vec![
            class("Root",vec![field(Type::Class(1),true),field(Type::Class(1),true)],false),
            class("Branch",vec![field(Type::Class(2),true)],false),
            class("Leaf",vec![field(Type::Int,false)],false),
        ];
        let pos=Pos::default();
        let d=compiler_copy_descriptors(&classes,pos).unwrap();
        let paths=super::scoped_copy_inventory::descriptor_inventory(&d,1).unwrap();
        let expected:BTreeMap<_,_>=[
            (vec![1],(2,FieldKind::OwnedMutable(2))),
            (vec![1,1],(3,FieldKind::OwnedMutable(3))),
            (vec![2],(2,FieldKind::OwnedMutable(2))),
            (vec![2,1],(3,FieldKind::OwnedMutable(3))),
        ].into_iter().collect();
        assert_eq!(paths,expected);
        assert_eq!(authenticate_flat_copy_aot(&classes,0,pos,CopyMode::Shallow).unwrap_err().code,
                   "E_COPY_SHALLOW_ALIAS");
        assert_eq!(authenticate_flat_copy_aot(&classes,0,pos,CopyMode::Deep).unwrap_err().code,
                   "E_COPY_DEEP_UNSUPPORTED");
    }
    #[test]
    fn compiler_inventory_rejects_missing_witness_and_recursive_layout() {
        let mut classes=vec![class("Root",vec![field(Type::Class(1),true)],false),
                             class("Leaf",vec![field(Type::Int,false)],false)];
        let pos=Pos::default();
        classes[1].shallow_copy_idx=None;
        let d=compiler_copy_descriptors(&classes,pos).unwrap();
        assert_eq!(super::scoped_copy_inventory::descriptor_inventory(&d,1),
                   Err(super::scoped_copy_inventory::InventoryError::Layout));
        classes[1].shallow_copy_idx=Some(2);
        classes[1].fields[0].ty=Type::Class(0);
        let d=compiler_copy_descriptors(&classes,pos).unwrap();
        assert_eq!(super::scoped_copy_inventory::descriptor_inventory(&d,1),
                   Err(super::scoped_copy_inventory::InventoryError::Layout));
    }
    #[test]
    fn actual_typed_producer_preserves_nominal_ids_and_fail_closed_modes() {
        let mut classes = vec![class("Root",vec![field(Type::Class(1),false)],false),
                               class("Leaf",vec![field(Type::Int,false)],true)];
        let pos=Pos::default();
        let d=compiler_copy_descriptors(&classes,pos).unwrap();
        assert_eq!(d[0].id,1);
        assert_eq!(d[1].id,2);
        assert_eq!(d[0].fields[0].id,1);
        assert_eq!(d[0].fields[0].kind,FieldKind::ImmutableShared);
        assert!(!d[0].sendable);
        assert!(authenticate_flat_copy_aot(&classes,0,pos,CopyMode::Shallow).is_ok());
        classes[0].fields[0].referent_mutable=true;
        assert_eq!(compiler_copy_descriptors(&classes,pos).unwrap()[0].fields[0].kind,FieldKind::OwnedMutable(2));
        assert_eq!(authenticate_flat_copy_aot(&classes,0,pos,CopyMode::Shallow).unwrap_err().code,"E_COPY_SHALLOW_ALIAS");
        classes[0].state_container=true;
        let d=compiler_copy_descriptors(&classes,pos).unwrap();
        assert!(!d[0].shallow_copy_witness && !d[0].deep_copy_witness);
    }
    #[test]
    fn generated_flat_copy_ir_rejects_layout_and_authority_mutations() {
        let me = Type::Class(0);
        let pos = Pos::default();
        let mut info = class("Root",vec![field(Type::Int,false),field(Type::Bool,false)],false);
        info.fields[1].slot=FIELD_BYTES;
        let fixture = || {
            let src = TE { e:TExpr::Local(0),ty:me };
            let dst = TE { e:TExpr::Local(1),ty:me };
            let mut body=vec![TStmt::Set(1,TE { e:TExpr::Alloc(2*FIELD_BYTES),ty:me })];
            for f in &info.fields {
                body.push(TStmt::FieldSet { obj:dst.clone(),offset:f.slot,ty:f.ty,
                    value:TE { e:TExpr::FieldGet { obj:Box::new(src.clone()),offset:f.slot },ty:f.ty } });
            }
            body.push(TStmt::Return(Some(dst)));
            TFunc { name:"fixture".into(),params:vec![me],ret:me,locals:vec![me],body }
        };
        assert!(audit_generated_flat_copy(&info,me,&fixture(),pos).is_ok());
        for variant in 0..9 {
            let mut f=fixture();
            match variant {
                0 => { f.body.remove(1); },
                1 => { f.body.swap(1,2); },
                2 => { f.body[0]=TStmt::Set(1,TE { e:TExpr::Alloc(FIELD_BYTES),ty:me }); },
                3 => { f.body[3]=TStmt::Return(Some(TE { e:TExpr::Local(0),ty:me })); },
                4 => { f.locals.clear(); },
                5 => { if let TStmt::FieldSet { obj,.. }=&mut f.body[1] { obj.e=TExpr::Local(0); } },
                6 => { if let TStmt::FieldSet { value,.. }=&mut f.body[1] {
                    value.e=TExpr::FieldGet { obj:Box::new(TE { e:TExpr::Local(1),ty:me }),offset:0 };
                } },
                7 => { if let TStmt::FieldSet { value,.. }=&mut f.body[1] { value.ty=Type::Bool; } },
                _ => { if let TStmt::FieldSet { offset,.. }=&mut f.body[2] { *offset=0; } },
            }
            assert_eq!(audit_generated_flat_copy(&info,me,&f,pos).unwrap_err().code,"E_COPY_AOT_WITNESS");
        }
    }

    #[test]
    fn complete_inventory_budget_is_checked_before_field_translation() {
        use crate::copy_graph_v1::{MAX_COPY_TYPES, MAX_COPY_FIELDS};
        let pos=Pos::default();
        assert_eq!(compiler_copy_descriptors(&[],pos).unwrap_err().code,"E_COPY_GRAPH_BUDGET");
        let classes: Vec<_> = (0..=MAX_COPY_TYPES).map(|_| class("C",vec![],true)).collect();
        assert_eq!(compiler_copy_descriptors(&classes,pos).unwrap_err().code,"E_COPY_GRAPH_BUDGET");
        let fields = (0..MAX_COPY_FIELDS).map(|_| field(Type::Int,false)).collect();
        let mut classes = [class("Root",fields,true),class("Other",vec![],true)];
        assert!(compiler_copy_descriptors(&classes,pos).is_ok());
        // Invalid first descriptor, over-budget entire inventory: budget
        // must win before the translation loop touches the invalid target.
        classes[0].fields[0].ty=Type::Class(u32::MAX);
        classes[1].fields.push(field(Type::Int,false));
        assert_eq!(compiler_copy_descriptors(&classes,pos).unwrap_err().code,"E_COPY_GRAPH_BUDGET");
        classes[1].fields.clear();
        assert_eq!(compiler_copy_descriptors(&classes,pos).unwrap_err().code,"E_COPY_AOT_WITNESS");
    }

    #[test]
    fn typed_producer_rejects_missing_class_instead_of_indexing_out_of_bounds() {
        let classes=vec![class("Root",vec![field(Type::Class(u32::MAX),false)],false)];
        assert_eq!(compiler_copy_descriptors(&classes,Pos::default()).unwrap_err().code,"E_COPY_AOT_WITNESS");
    }
}

pub fn check(p: &Program) -> R<TProgram> {
    check_with_return_origin(p, &BTreeMap::new(), &mut None)
}

/// Preserve ordinary inline-factory optimization; only fallback checker errors
/// may carry original project provenance.
pub(crate) fn check_with_return_origin(p: &Program, bodies: &crate::project_body_origin::Bodies,
    origin: &mut Option<(String, Pos, bool)>) -> R<TProgram> {
    check_with_return_origin_impl(p,bodies,origin,None,None)
}
pub(crate) fn check_with_direct_declarations(p:&Program,expected:&[crate::direct_census_identity::DirectDecl])->R<TProgram>{
    check_with_return_origin_impl(p,&BTreeMap::new(),&mut None,Some(expected),None)
}
pub(crate) fn check_with_return_origin_impl(p:&Program,bodies:&crate::project_body_origin::Bodies,
    origin:&mut Option<(String,Pos,bool)>,expected:Option<&[crate::direct_census_identity::DirectDecl]>,
    queries: Option<crate::bounded_set_guest::GeneratedQueries>)->R<TProgram>{
    *origin = None;
    validate_unlowered_nominal_types(p)?;
    let resolved;
    let p = if p.classes.iter().any(|c| !c.methods.is_empty()) {
        let mut program = p.clone();
        receiver_effects::resolve(&mut program)?;
        resolved = program;
        &resolved
    } else { p };
    let flattened;
    let p=if !p.contracts.is_empty() || p.classes.iter().any(|c| !c.bases.is_empty() || !c.implements.is_empty() || c.methods.iter().any(|m|m.override_member)) {
        flattened=inheritance::lower(p)?;
        &flattened
    }else{p};
    // Strict complete source-shape admission, then production typed checking.
    // Unsupported forms follow the unchanged checker path.
    if let Some(inline) = inline_factory::inline_scalar_returns(p) {
        if let Ok(candidate) = check_lowered(&inline, &BTreeMap::new(), &mut None, None, &Default::default()) {
            if inline_factory_certificate::derive(&candidate).is_some() {
                if let Some(expected)=expected{crate::direct_census_identity::verify(expected,&inline,&candidate)?;}
                return Ok(candidate);
            }
        }
    }
    let specialized = static_callback::specialize(p);
    let p = specialized.as_ref().unwrap_or(p);
    let (desugared, starters) = task_desugar::desugar(p)?;
    let valued = function_values::lower(&desugared, &starters, crate::file_constants::Table::read(&desugared)?)?;
    let lowered = direct_lambda::lower(&valued)?;
    let checked=check_lowered(&lowered,bodies,origin,queries,&starters)
        .map_err(crate::parser::without_inline_actor_names)?;
    if let Some(expected)=expected{crate::direct_census_identity::verify(expected,&lowered,&checked)?;}
    Ok(checked)
}

fn check_lowered(p: &Program, bodies: &crate::project_body_origin::Bodies,
    origin: &mut Option<(String, Pos, bool)>,
    queries: Option<crate::bounded_set_guest::GeneratedQueries>,
    starters: &task_desugar::Starters) -> R<TProgram> {
    let installed = crate::scalar_array::install(p, p.scalar_arrays | scalar_arrays::literal_types(p));
    let installed = crate::pair_value::install(installed, p.pairs);
    EnumTable::with_classes(&installed, |p, enums| check_installed(p, enums, bodies, origin, queries, starters))
}

fn check_installed(p: &Program, enums: &EnumTable, bodies: &crate::project_body_origin::Bodies,
    origin: &mut Option<(String, Pos, bool)>,
    queries: Option<crate::bounded_set_guest::GeneratedQueries>,
    starters: &task_desugar::Starters) -> R<TProgram> {
    let consts = crate::file_constants::Table::read(p)?;
    let in_fields;
    let p = if p.consts.is_empty() { p } else { in_fields = consts.in_fields(p); &in_fields };
    // Validate the bounded CFG and integer-only suspension/lifetime profile
    // before registering signatures. Reject unsupported generator effects
    // before emission; never substitute eager iterator materialization.
    for spec in &p.array_types {
        // Nominal resolution is performed by the same production type checker
        // that validates functions/classes, not by token-level generic guesses.
        if !p.classes.iter().any(|c| c.name == spec.element) {
            return Err(Diagnostic::new(spec.pos, "E_UNKNOWN_TYPE",
                format!("Array element '{}' requires a declared nominal class type", spec.element)));
        }
    }
    if let Some(spec) = p.array_types.first() {
        return Err(Diagnostic::new(spec.pos, "E_UNSUPPORTED",
            format!("Array<{}, layout={:?}> is a checked nominal generic specialization, but general-purpose Array storage and borrow lowering are not yet enabled outside the bounded compiled guest profile",
                spec.element, spec.layout)));
    }
    for f in &p.funcs {
        if f.is_generator {
            precheck_generator_body(&f.body, &p.funcs)?;
            // Build the exact bounded resume graph before the ABI-v2 gate.
            // It is a compiler IR only; no generator guest artifact is emitted.
            let plan = crate::generator_cfg::lower(&f.body)?;
            // Preflight the AST-visible slots. The final codegen must repeat
            // this check using all typed locals and hidden scratch slots.
            let declared_locals = plan.instructions.iter().filter(|op|
                matches!(op, crate::generator_cfg::Instruction::Evaluate(Stmt::Bind { .. }))
            ).count() as u32;
            let _frame = crate::generator_frame::GeneratorFrameLayout::new(
                f.params.len() as u32, declared_locals, plan.delegate_slots, f.pos
            )?;
            // Bounded single-int-parameter and live counter profile.
            let count_loops = f.body.iter().filter(|s| matches!(s, Stmt::For { .. })).count();
            let admitted = f.params.len() <= 1
                && f.params.iter().all(|p| p.ty == Type::Int)
                && count_loops <= 1 && plan.delegate_slots <= 1
                && f.body.iter().enumerate().all(|(i, stmt)| {
                    match stmt {
                        Stmt::Yield(Expr { kind: ExprKind::Int(Some(n)), .. }, _) =>
                            *n <= i64::MAX as u64,
                        Stmt::YieldFrom(Expr { kind: ExprKind::Call(name, args), .. }, _) =>
                            p.funcs.iter().any(|target| target.is_generator
                                && target.name == *name
                                && generator_arg(f, target, args).is_some()),
                        Stmt::For { .. } => generator_count_loop(f, stmt).is_some(),
                        Stmt::Return(None, _) => i + 1 == f.body.len(),
                        _ => false,
                    }
                });
            if !admitted && generator_lower::lower(f)?.is_none() {
                return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED",
                    "generator source requires typed, owned continuation lowering not yet implemented"));
            }
        }
        if (!f.is_generator && f.ret == Type::GeneratorInt)
            || f.params.iter().any(|p| p.ty == Type::GeneratorInt) {
            return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED_TYPE",
                "Generator<int> requires a compiled generator continuation"));
        }
    }
    for c in &p.classes {
        if c.methods.iter().any(|m| m.ret == Type::GeneratorInt
            || m.params.iter().any(|p| p.ty == Type::GeneratorInt))
            || c.ctor.as_ref().is_some_and(|ctor|
                ctor.params.iter().any(|p| p.ty == Type::GeneratorInt)) {
            return Err(Diagnostic::new(c.pos, "E_UNSUPPORTED_TYPE",
                "generator methods and parameters require a compiled iterator continuation"));
        }
    }
    for a in &p.actors {
        if a.persistence != ActorPersistenceMode::Volatile {
            // Validate an AOT-friendly scalar snapshot schema first. No guest
            // emission may silently treat durable/persistent as volatile.
            let _schema = crate::actor_persistence::ActorStateSchema::for_actor(a)?;
            let legacy_load = a.methods.iter().find(|m| m.name == "load_state");
            let legacy_save = a.methods.iter().find(|m| m.name == "save_state");
            let has_load = a.persistence_hooks.iter().any(|h| h.name == "load_state");
            let has_save = a.persistence_hooks.iter().any(|h| h.name == "save_state");
            match a.persistence {
                ActorPersistenceMode::Persistent => {
                    if legacy_load.is_some() || legacy_save.is_some() {
                        return Err(Diagnostic::new(a.pos, "E_PERSIST_SIGNATURE",
                            "persistent actor hooks must use susp fnc and exact Result types"));
                    }
                    if !has_load || !has_save ||
                        a.persistence_hooks.iter().any(|h| !h.body_provided) {
                        return Err(Diagnostic::new(a.pos, "E_PERSIST_HOOKS",
                            "persistent actors require implemented load_state and save_state hooks"));
                    }
                    return Err(Diagnostic::new(a.pos, "E_PERSIST_RUNTIME_UNAVAILABLE",
                        "hook signatures validated, but suspended storage bodies and recovery are not yet executable"));
                }
                ActorPersistenceMode::Durable => {
                    if has_load || has_save || legacy_load.is_some() || legacy_save.is_some() {
                        return Err(Diagnostic::new(a.pos, "E_DURABLE_HOOK_OVERRIDE",
                            "durable actor storage is runtime-owned; user load/save hooks cannot override it"));
                    }
                    return Err(Diagnostic::new(a.pos, "E_DURABLE_RUNTIME_UNAVAILABLE",
                        "automatic durable disk commits and revival are not implemented by this browser backend"));
                }
                ActorPersistenceMode::Volatile => unreachable!(),
            }
        }
        if a.methods.iter().any(|m| m.ret == Type::GeneratorInt
            || m.params.iter().any(|p| p.ty == Type::GeneratorInt)) {
            return Err(Diagnostic::new(a.pos, "E_UNSUPPORTED_TYPE",
                "actor generator methods require a compiled iterator continuation"));
        }
    }
    let tn = &p.type_names;
    // ---- one namespace for functions, classes, enums and actors
    validate_nominal_declarations(p)?;
    let class_names: Vec<String> = p.classes.iter().map(|c| c.name.clone()).collect();
    let actor_names: Vec<String> = p.actors.iter().map(|a| a.name.clone()).collect();
    let res = |t: Type| resolve(t, tn, &class_names, enums, &actor_names);

    crate::extension_methods::check_declarations(&p.funcs)?;

    // ---- top-level signatures keep indices 0..funcs.len()
    let mut sigs: BTreeMap<(String, usize), (u32, Vec<Type>, Type)> = BTreeMap::new();
    let mut overloads: OverloadTable = BTreeMap::new();
    let mut names: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, f) in p.funcs.iter().enumerate() {
        if reserved_top_level_function_name(&f.name) {
            return Err(Diagnostic::new(
                f.pos,
                "E_DUPLICATE",
                format!("'{}' is a builtin and cannot be redefined", f.name),
            ));
        }
        let key = (f.name.clone(), f.params.len());
        let params = f.params.iter().map(|q| res(q.ty)).collect::<R<Vec<_>>>()?;
        let ret = res(f.ret)?;
        if let Some(first) = sigs.get(&key) {
            // This bounded profile only admits exact, concrete Copy-like
            // caller types. Never select a generator or nominal owner by guess.
            let admitted = |t: Type| matches!(t, Type::Int | Type::Bool | Type::Float
                | Type::Str | Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr);
            let family = overloads.entry(key.clone()).or_insert_with(|| vec![first.clone()]);
            if f.name == "main" || f.is_generator || family.iter().any(|s| p.funcs[s.0 as usize].is_generator)
                || !params.iter().copied().all(admitted)
                || family.iter().any(|s| !s.1.iter().copied().all(admitted) || s.1 == params) {
                return Err(Diagnostic::new(f.pos, "E_DUPLICATE",
                    format!("function '{}' has duplicate or unsupported typed overload", f.name)));
            }
            family.push((i as u32, params, ret));
        } else {
            sigs.insert(key, (i as u32, params, ret));
            names.entry(f.name.clone()).or_default().push(f.params.len());
        }
    }

    // The full family is kept for any name with an omittable formal.
    // Do not let the legacy name/arity table bypass provenance lowering.
    if p.classes.iter().any(|c| c.ctor.as_ref().is_some_and(|k| k.params.iter().any(|q| q.omittable || q.none_default.is_some() || q.omission_default.is_some())) || c.methods.iter().any(|m| m.params.iter().any(|q| q.omittable || q.none_default.is_some() || q.omission_default.is_some())))
        || p.actors.iter().any(|a| a.methods.iter().any(|m| m.params.iter().any(|q| q.omittable || q.none_default.is_some() || q.omission_default.is_some()))) {
        return Err(Diagnostic::new(Pos::default(), "E_UNSUPPORTED", "omittable method and constructor ABI is not implemented"));
    }
    let omission_defaults = p.funcs.iter().map(|f| f.params.iter().map(|q| q.omission_default.clone()).collect()).collect();
    let mut presence_families: BTreeMap<String, Vec<(u32, Vec<crate::call_presence_v2::Formal>, Type)>> = BTreeMap::new();
    for f in &p.funcs {
        for q in &f.params {
            if (q.none_default.is_some() && (!matches!(q.ty, Type::OptionInt | Type::OptionStr) || q.mutable))
                || (q.omission_default.is_some() && (!q.omittable || q.mutable))
                || (q.omittable && !matches!(q.ty, Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr) && q.omission_default.is_none()) {
                return Err(type_err(q.pos, "invalid default metadata"));
            }
            if let Some(value) = &q.omission_default { constant_default(value, q.ty, 0, q.pos, &mut Vec::new())?; }
        }
        if f.params.iter().any(|q| q.omittable || q.none_default.is_some() || q.omission_default.is_some()) {
            if f.name == "main" || f.is_generator || f.params.len() + f.params.iter().filter(|q| q.omittable).count() > crate::parser::MAX_PARAMS {
                return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED", "entrypoints, generators and over-budget hidden parameter frames cannot have omittable parameters in this slice"));
            }
            presence_families.entry(f.name.clone()).or_default();
        }
    }
    for (i, f) in p.funcs.iter().enumerate() {
        if let Some(family) = presence_families.get_mut(&f.name) {
            if f.is_generator || f.params.iter().any(|q| !matches!(q.ty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr)) || f.params.iter().any(|q| q.omittable &&
                (q.mutable || !(matches!(q.ty, Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr) || (q.ty == Type::Int && q.omission_default.is_some())))) {
                return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED", "unsupported omittable overload family"));
            }
            let formals = f.params.iter().map(|q| Ok(crate::call_presence_v2::Formal {
                ty: res(q.ty)?, omittable: q.omittable,
                none_default: q.none_default.is_some(), omission_default: q.omission_default.is_some(),
            })).collect::<R<Vec<_>>>()?;
            family.push((i as u32, formals, res(f.ret)?));
        }
    }

    // ---- member function indices follow the top-level functions
    let mut next = p.funcs.len() as u32;
    let mut take = || {
        next += 1;
        next - 1
    };
    let methods_of = |owner: &str, ms: &[Method], fields: &[Field], instance_overloads: bool| -> R<Vec<MethodInfo>> {
        let mut out: Vec<MethodInfo> = Vec::new();
        for m in ms {
            // Only ordinary instance slots may overload by explicit arity.
            // Keep actor, protected state and static namespaces unchanged.
            if out.iter().any(|o| o.name == m.name && (!instance_overloads
                || o.is_static || m.is_static || o.params.len() == m.params.len()))
                || fields.iter().any(|f| f.name == m.name)
            {
                return Err(Diagnostic::new(
                    m.pos,
                    "E_DUPLICATE",
                    format!("'{owner}' already declares a member named '{}'", m.name),
                ));
            }
            out.push(MethodInfo {
                name: m.name.clone(),
                public: m.public,
                is_static: m.is_static,
                mutable_receiver: m.mutable_receiver,
                idx: 0,
                params: m.params.iter().map(|q| res(q.ty)).collect::<R<Vec<_>>>()?,
                ret: res(m.ret)?,
                // Every array that leaves a function has one name, see `scalar_arrays`.
                returns_new: fresh_returns::returns_new(m) || matches!(res(m.ret)?,
                    Type::Class(i) if crate::scalar_array::element(&p.classes[i as usize].name).is_some()),
            });
        }
        Ok(out)
    };
    // Admit only permanently immutable leaf layouts; a fixed reference slot
    // alone is never proof of immutability. No constructor or method can
    // inject aliases or mutate this leaf. The source declaration, including
    // private fields, supplies the entire closed-world witness.
    let immutable_copy_leaves: Vec<bool> = p.classes.iter().map(|c| {
        !c.state_container && !c.name.starts_with("__atto_tuple_private_") && !data_enums::is_owning_class(&c.name) &&
            c.ctor.is_none() && c.methods.is_empty() && c.fields.iter().all(|f|
                !f.referent_mutable && !f.binding.rebindable() &&
                f.mode == FieldMode::Final && f.init.as_ref().is_some_and(const_init) &&
                res(f.ty).is_ok_and(|t| matches!(t,
                    Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_))))
    }).collect();
    let fields_of = |owner: &str, fs: &[Field], actor: bool, global_base: u32| -> R<Vec<FieldInfo>> {
        let mut out: Vec<FieldInfo> = Vec::new();
        for (i, f) in fs.iter().enumerate() {
            if out.iter().any(|o| o.name == f.name) {
                return Err(Diagnostic::new(
                    f.pos,
                    "E_DUPLICATE",
                    format!("'{owner}' already declares a field named '{}'", f.name),
                ));
            }
            // Defense in depth beyond the parser: only an ordinary class
            // field may omit its initializer. Future source rewrites,
            // synthesized declarations, or actor lowering must never turn
            // missing const/actor initializers into zero-filled storage.
            // Validation precedes field_init(None) and allocation/codegen.
            if f.init.is_none() && (actor || !may_defer(f)) {
                return Err(Diagnostic::new(f.pos, "E_INIT",
                    format!("field '{owner}.{}' requires a declaration initializer; only an ordinary class field that is not 'const' may be initialized in a checked constructor", f.name)));
            }
            // A class 'const' is constexpr; it must not silently turn into
            // runtime initialization merely because Val/Final share a storage mode.
            // Non-const initializer effects are still intentionally unsupported
            // by the current restricted browser field-initialization backend.
            if !actor && f.binding == FieldBinding::Const &&
                !f.init.as_ref().is_some_and(const_init) {
                return Err(Diagnostic::new(f.pos, "E_CONST",
                    format!("class constant '{}.{}' requires a compile-time initializer", owner, f.name)));
            }
            let ty = res(f.ty)?;
            let ok = match ty {
                Type::Int | Type::Bool | Type::Float | Type::Str => true,
                Type::Enum(_) => true,
                Type::Data(_) => true,
                Type::Class(child) => !actor && !f.referent_mutable && f.binding != FieldBinding::Const &&
                    f.mode != FieldMode::ActorState && immutable_copy_leaves[child as usize] &&
                    matches!(f.init.as_ref().map(|e| &e.kind), Some(ExprKind::New(name, args))
                        if name == &class_names[child as usize] && args.is_empty()),
                _ => false,
            };
            if !ok {
                if !actor { borrow_projections::reject(p, owner, f, ty, &res)?; }
                return Err(Diagnostic::new(
                    f.pos,
                    "E_UNSUPPORTED_TYPE",
                    format!(
                        "field '{owner}.{}' has type {}; {} fields may be int, bool, float, string or an enum{} in the browser compiler",
                        f.name,
                        tn_plain(ty, tn, &class_names, enums, &actor_names),
                        if actor { "actor" } else { "class" },
                        if actor { " of plain values" } else { "" }
                    ),
                ));
            }
            out.push(FieldInfo {
                name: f.name.clone(),
                ty,
                visibility: f.visibility,
                mode: f.mode,
                binding: f.binding,
                deferred: f.init.is_none(),
                referent_mutable: f.referent_mutable,
                implicit_binding: f.implicit_binding,
                slot: if actor { global_base + i as u32 } else { i as u32 * FIELD_BYTES },
            });
        }
        Ok(out)
    };

    let mut classes = Vec::new();
    for (ci, c) in p.classes.iter().enumerate() {
        // An argument or result must not be able to refer to the object while
        // the method changes it. Field writes are limited where they are checked.
        // An array or a pair holds only values, so it cannot refer to the object either.
        let detached = |ty: Type| -> R<bool> {
            Ok(match res(ty)? {
                Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_) => true,
                Type::Class(i) => {
                    let name = &p.classes[i as usize].name;
                    crate::scalar_array::element(name).is_some() || crate::pair_value::value(name).is_some()
                }
                _ => false,
            })
        };
        for method in c.methods.iter().filter(|method| method.mutable_receiver) {
            let mut admitted = !c.state_container && !method.is_static
                && (method.ret == Type::Void || detached(method.ret)?);
            for param in &method.params { admitted &= detached(param.ty)?; }
            if !admitted {
                return Err(Diagnostic::new(method.pos, "E_UNSUPPORTED_TYPE",
                    "a method that changes its object can take and return only int, bool, float, string and enum values, arrays and pairs so far"));
            }
        }
        // A caller can construct or rewrite the public AST without the parser.
        // Independently enforce the *current* restricted protected-state
        // schema before allocating ordinary class slots or copy witnesses.
        if c.state_container {
            // Protected state has its own initialization and publication
            // protocol. A synthesized AST must not acquire ordinary-class
            // deferred initialization simply by changing a field's mode.
            if let Some(field) = c.fields.iter().find(|f| f.init.is_none() && f.mode != FieldMode::ActorState) {
                return Err(Diagnostic::new(field.pos, "E_INIT",
                    format!("protected state field '{}.{}' requires an explicit declaration initializer", c.name, field.name)));
            }
            if c.fields.is_empty() || c.fields.len() > 128 || c.methods.len() > 64
                || c.ctor.is_some() {
                return Err(Diagnostic::new(c.pos, "E_STATE_BORROW",
                    "protected state requires a bounded private schema and no custom constructor"));
            }
            for field in &c.fields {
                if !matches!(field.ty, Type::Int | Type::Bool)
                    || field.visibility != FieldVisibility::Private
                    || field.mode != FieldMode::ActorState
                    || field.binding != FieldBinding::ActorState
                    || field.referent_mutable || field.init.is_none() {
                    return Err(Diagnostic::new(field.pos, "E_STATE_BORROW",
                        "protected state requires initialized private owned int/bool slots"));
                }
            }
            let mut names = BTreeSet::new();
            for method in &c.methods {
                if method.is_static || matches!(method.name.as_str(), "handle_state" | "state_ro" | "state_w" | "handle_state_ro" | "handle_state_w")
                    || method.params.iter().any(|p| matches!(p.name.as_str(), "s" | "handle_state" | "state_ro" | "state_w" | "handle_state_ro" | "handle_state_w"))
                    || !names.insert(method.name.as_str()) {
                    return Err(Diagnostic::new(method.pos, "E_STATE_BORROW",
                        "protected methods require unique instance authority and an unshadowed lease binder"));
                }
            }
        }
        let fields = fields_of(&c.name, &c.fields, false, 0)?;
        if fields.iter().any(|f| matches!(f.ty, Type::Class(_))) &&
            (c.state_container || c.ctor.is_some() || !c.methods.is_empty() ||
             c.name.starts_with("__atto_tuple_private_")) {
            return Err(Diagnostic::new(c.pos, "E_COPY_UNPROVEN",
                "nested immutable copy layout requires a constructor-free ordinary root without methods"));
        }
        let mut methods = methods_of(&c.name, &c.methods, &c.fields, !c.state_container)?;
        let new_idx = take();
        let ctor_idx = c.ctor.as_ref().map(|_| take());
        for m in &mut methods {
            m.idx = take();
        }
        // This bounded AOT profile permits scalar slots and proven immutable
        // leaves only. Mutable class/actor/ADT handles require further proof,
        // and protected actor-state objects cannot bypass their sealed leases.
        // Custom copy_deep overrides need separate proof/hook chaining.
        let flat = !c.state_container && !data_enums::is_owning_class(&c.name) && fields.iter().all(|f| match f.ty {
            Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_) => true,
            Type::Class(child) => !f.referent_mutable && immutable_copy_leaves[child as usize],
            _ => false,
        });
        let can_generate_deep_copy = flat && !c.methods.iter().any(|m| m.name == "copy_deep");
        let can_generate_shallow_copy = flat && !c.methods.iter().any(|m| m.name == "copy");
        let deep_copy_idx = if can_generate_deep_copy { Some(take()) } else { None };
        let shallow_copy_idx = if can_generate_shallow_copy { Some(take()) } else { None };
        let ctor_params = match &c.ctor {
            Some(k) => k.params.iter().map(|q| res(q.ty)).collect::<R<Vec<_>>>()?,
            None => Vec::new(),
        };
        classes.push(ClassInfo {
            name: c.name.clone(),
            state_container: c.state_container,
            immutable_copy_leaf: immutable_copy_leaves[ci],
            fields,
            methods,
            new_idx,
            deep_copy_idx,
            shallow_copy_idx,
            ctor_idx,
            ctor_params,
        });
    }
    let mut actors = Vec::new();
    let mut globals = Vec::new();
    for a in &p.actors {
        match a.kind {
            ActorKind::Default | ActorKind::Serial => {}
            ActorKind::Isolated | ActorKind::Shared | ActorKind::Untrusted =>
                return Err(Diagnostic::new(a.pos, "E_UNSUPPORTED",
                    "isolated/shared/untrusted scheduling and TenantVM confinement are not yet proven")),
        }
        if a.receive.is_none() {
            return Err(Diagnostic::new(a.pos, if a.receives.is_some() { "E_ACTOR_RECEIVES" } else { "E_TYPE" },
                format!("actor '{}' requires exactly one receive(ActorMail<T> mail) entrypoint", a.name)));
        }
        let fields = fields_of(&a.name, &a.fields, true, globals.len() as u32)?;
        globals.extend(fields.iter().map(|f| f.ty));
        let mut methods = methods_of(&a.name, &a.methods, &a.fields, false)?;
        if let Some(m) = a.methods.iter().find(|m| m.name == "receive") {
            return Err(Diagnostic::new(
                m.pos,
                "E_TYPE",
                format!("actor mailbox handler '{}.receive' must use the sealed typed receive entrypoint", a.name),
            ));
        }
        let receive_idx = a.receive.as_ref().map(|_| take());
        for m in &mut methods {
            m.idx = take();
        }
        let payload = match &a.receive {
            Some(r) => {
                let t = res(r.payload)?;
                if let Type::Class(index) = t {
                    actor_loan_escape::reject(p, &a.name, &class_names[index as usize])?;
                }
                if !matches!(t, Type::Int | Type::Bool | Type::Enum(_)) && integer_mail_field(&classes, t).is_none() {
                    return Err(Diagnostic::new(
                        r.pos,
                        "E_UNSUPPORTED_TYPE",
                        format!(
                            "ActorMail<{}> is not supported by the browser compiler yet; expected int, bool, an enum without fields or a plain single-public-int class",
                            tn_plain(t, tn, &class_names, enums, &actor_names)
                        ),
                    ));
                }
                t
            }
            None => Type::Void,
        };
        if let Some(declared) = a.receives {
            if res(declared)? != payload {
                return Err(Diagnostic::new(a.pos, "E_ACTOR_RECEIVES",
                    "declared receives must exactly match the sealed handler payload"));
            }
        }
        if let Some(ActorSendEffect::Payload(declared)) = a.sends {
            let declared = res(declared)?;
            if declared == Type::Void {
                return Err(Diagnostic::new(a.pos, "E_ACTOR_SEND_CONTRACT",
                    "void is not an outbound DATA payload"));
            }
            if !matches!(declared, Type::Int | Type::Bool | Type::Enum(_)) {
                return Err(Diagnostic::new(a.pos, "E_UNSUPPORTED_TYPE",
                    "outbound DATA payload must be int, bool or an enum without fields"));
            }
        }
        actors.push(ActorInfo {
            name: a.name.clone(),
            fields,
            methods,
            receive_idx,
            receive_suspends: a.receive.as_ref().is_some_and(|r| r.suspends),
            payload,
        });
    }
    let total = next as usize;

    // Coverage counters (coverage_export) follow the actor-state globals.
    crate::coverage_export::set_base(globals.len() as u32);
    let mut pure_indices: BTreeSet<_> = p.funcs.iter().enumerate()
        .filter_map(|(i, f)| f.is_pure.then_some(i as u32)).collect();
    if let (Some(proof), [class]) = (queries, classes.as_slice()) {
        for method in &class.methods {
            if proof.admits(&class.name, &method.name) {
                pure_indices.insert(method.idx);
            }
        }
    }
    let mut g = Globals {
        receives: BTreeMap::new(),
        gives_owner: BTreeSet::new(),
        probing: false,
        trial: Vec::new(),
        pure_indices: PureCalls {
            pairs: p.classes.iter().enumerate().filter(|(_, c)| crate::pair_value::value(&c.name).is_some())
                .map(|(i, _)| i as u32).collect(),
            calls: pure_indices,
        },
        sigs,
        overloads,
        presence_families,
        omission_defaults,
        names,
        classes,
        enums: &p.enums,
        data: enums,
        consts,
        actors,
        type_names: tn,
        extension_imports: &p.extension_imports,
        funcs: &p.funcs,
        actor_calls: Default::default(),
        suspending: p.funcs.iter().filter(|f| f.is_suspending)
            .map(|f| (f.name.clone(), f.params.len())).collect(),
        starters,
    };

    check_extension_members(p, &g)?;
    let (marked, gives_owner) = marked_bodies(p, &g)?;
    g.gives_owner = gives_owner;
    receives::settle(&mut g, &marked);
    let g = g;

    // Only a check-only index run can add LIBRARY_ENTRY, and only without a main.
    let main = match g.sigs.get(&("main".to_string(), 0))
        .or_else(|| g.sigs.get(&(crate::index_export::LIBRARY_ENTRY.to_string(), 0))) {
        Some((i, _, ret)) => {
            if !matches!(ret, Type::Int | Type::Void) {
                return Err(Diagnostic::new(
                    p.funcs[*i as usize].pos,
                    "E_ENTRY",
                    "main() must return int or void",
                ));
            }
            *i
        }
        None => {
            let pos = p
                .funcs
                .iter()
                .find(|f| f.name == "main")
                .map(|f| f.pos)
                .unwrap_or(Pos { line: 1, col: 1 });
            return Err(Diagnostic::new(
                pos,
                "E_ENTRY",
                "executable source requires a zero-argument main() entrypoint",
            ));
        }
    };

    let mut imports = Vec::new();
    let mut data = Vec::new();
    let mut funcs: Vec<Option<TFunc>> = (0..total).map(|_| None).collect();

    // ---- top-level functions
    let mut generators = Vec::new();
    let mut tasks: Vec<TTask> = Vec::new();
    for (i, f) in p.funcs.iter().enumerate() {
        let params = f.params.iter().map(|q| res(q.ty)).collect::<R<Vec<_>>>()?;
        let ret = res(f.ret)?;
        if f.is_generator {
            if let Some(mut plan) = generator_lower::lower(f)? {
                plan.function = i as u32;
                generators.push(plan);
                funcs[i] = Some(TFunc {
                    name: f.name.clone(), params, ret,
                    locals: Vec::new(), body: Vec::new(),
                });
                continue;
            }
            // Original bounded CountTo/direct yield* fallback.
            let steps = f.body.iter().filter_map(|stmt| match stmt {
                Stmt::Yield(Expr { kind: ExprKind::Int(Some(n)), .. }, _) =>
                    Some(TGenStep::Yield(TE {
                        e: TExpr::I64(*n as i64), ty: Type::Int
                    })),
                Stmt::YieldFrom(Expr { kind: ExprKind::Call(name, args), .. }, _) => {
                    let target = p.funcs.iter().find(|target| target.is_generator
                        && target.name == *name && target.params.len() == args.len())
                        .expect("source validated before declaration lowering");
                    let arg = generator_arg(f, target, args)
                        .expect("argument validated before declaration lowering");
                    let idx = g.sigs.get(&(name.clone(), args.len()))
                        .expect("declared generator target").0;
                    Some(TGenStep::Delegate { function: idx, arg })
                }
                Stmt::For { .. } => Some(TGenStep::CountTo {
                    start: generator_count_loop(f, stmt).expect("verified counter loop")
                }),
                _ => None,
            }).collect();
            generators.push(TGenerator { function: i as u32, steps, locals: 0, live_after: Vec::new() });
            funcs[i] = Some(TFunc {
                name: f.name.clone(), params, ret,
                locals: Vec::new(), body: Vec::new(),
            });
            continue;
        }
        let mut named: Vec<(&str, Type, bool)> = f
            .params
            .iter()
            .zip(&params)
            .map(|(q, t)| (q.name.as_str(), *t, receives::rebinds(q, *t)))
            .collect();
        let hidden_names = f.params.iter().enumerate().filter(|(_, q)| q.omittable)
            .map(|(i, _)| format!("\0omitted:{i}")).collect::<Vec<_>>();
        named.extend(hidden_names.iter().map(|n| (n.as_str(), Type::Bool, false)));
        let mut return_origin = None;
        let mut body = body_check_with_return_origin(
            &g,
            BodyCheckInput {
                owner: Owner::TopLevel, index: i as u32, named: &named, mail: None,
                ret, body: &f.body, label: &f.name, pos: f.pos,
            },
            &mut imports, &mut data, &mut return_origin,
        ).inspect_err(|d| {
            if bodies.get(&f.name).is_some_and(|(_, original, calls)|
                crate::project_body_origin::proves_body_error(original, f, d, calls)) {
                *origin = Some((f.name.clone(), d.pos, true));
            } else if let Some(pos) = return_origin {
                *origin = Some((f.name.clone(), pos, false));
            }
        }).map_err(|d| match bodies.get(&f.name).and_then(|(file, _, _)| file.to_str()) {
            Some(file) => d.in_file(file),
            None => d,
        })?;
        // Apply the supplied-None default in the callee, before user code.
        // Omitted inputs already carry their omission default and never cascade.
        let mut prelude = Vec::new();
        let mut flag = f.params.len() as u32;
        for (j, q) in f.params.iter().enumerate() {
            let omitted_slot = if q.omittable { let s = flag; flag += 1; Some(s) } else { None };
            if let Some(default) = &q.none_default {
                if !matches!(q.ty, Type::OptionInt | Type::OptionStr) || q.mutable {
                    return Err(type_err(q.pos, "unsupported None default formal"));
                }
                if body.1.len() >= MAX_LOCALS {
                    return Err(Diagnostic::new(q.pos, "E_SOURCE_LIMIT", "default temporary exceeds local limit"));
                }
                let tmp = named.len() as u32 + body.1.len() as u32;
                body.1.push(q.ty);
                let value = constant_default(default, q.ty, tmp, q.pos, &mut data)?;
                let is_none = TE { ty: Type::Bool, e: TExpr::AdtIs {
                    obj: Box::new(TE { ty: q.ty, e: TExpr::Local(j as u32) }), tag: 0,
                }};
                let branch = TStmt::If(vec![(is_none, vec![TStmt::Set(j as u32, value)])], None);
                prelude.push(if let Some(s) = omitted_slot {
                    let supplied = TE { ty: Type::Bool, e: TExpr::Not(Box::new(TE {
                        ty: Type::Bool, e: TExpr::Local(s),
                    })) };
                    TStmt::If(vec![(supplied, vec![branch])], None)
                } else { branch });
            }
        }
        // UnwindFrame is function metadata, not an executable statement.
        // The emitter recognizes it only at index zero. Keep it before the
        // callee default-value prelude so early return/raise still routes
        // through the cleanup epilogue.
        if matches!(body.0.first(), Some(TStmt::UnwindFrame { .. })) {
            prelude.insert(0, body.0.remove(0));
        }
        prelude.append(&mut body.0);
        body.0 = prelude;
        let tfunc = TFunc {
            name: f.name.clone(),
            params: named.iter().map(|n| n.1).collect(),
            ret,
            locals: body.1,
            body: body.0,
        };
        if f.is_suspending {
            // task_desugar lets only task starters return a Future.
            if !matches!(ret, Type::Int | Type::Void | Type::Bool | Type::FutureInt) {
                return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED",
                    "susp callables currently return int, bool or void"));
            }
            tasks.push(task_plan::plan(&tfunc, i as u32, f.pos)?);
        }
        funcs[i] = Some(tfunc);
    }
    let task_main = p.funcs[main as usize].is_suspending;
    if !tasks.is_empty() && !task_main {
        return Err(Diagnostic::new(p.funcs[main as usize].pos, "E_SUSPEND",
            "susp callables run on the task scheduler: declare 'pub susp fnc main()'"));
    }

    // ---- classes: P.new, P.constructor, methods
    for (ci, c) in p.classes.iter().enumerate() {
        let info = &g.classes[ci];
        let me = Type::Class(ci as u32);
        let mut field_inits = Vec::new();
        // The locals of P.new: the object, and what the initializers need.
        let mut new_locals = vec![me];
        for (f, fi) in c.fields.iter().zip(&info.fields) {
            let first = (info.ctor_params.len() + new_locals.len()) as u32;
            if let Some(v) = field_init(&g, f, fi.ty, &c.name, false, (first, &mut new_locals), &mut imports, &mut data)? {
                field_inits.push((fi.slot, fi.ty, v));
            }
        }
        if c.ctor.is_none() && info.fields.iter().any(|f| f.deferred) {
            return Err(Diagnostic::new(c.pos, "E_INIT",
                format!("class '{}' has fields without an initializer but no constructor", c.name)));
        }
        if let (Some(k), Some(kidx)) = (&c.ctor, info.ctor_idx) {
            let mut named = vec![("self", me, false)];
            named.extend(
                k.params
                    .iter()
                    .zip(&info.ctor_params)
                    .map(|(q, t)| (q.name.as_str(), *t, receives::rebinds(q, *t))),
            );
            let owner = Owner::Class {
                c: ci as u32,
                ctor: true,
                is_static: false,
            };
            constructor_definite_init(&k.body, &info.fields, k.pos)?;
            let body = body_check(
                &g,
                BodyCheckInput {
                    owner, index: kidx, named: &named, mail: None, ret: Type::Void,
                    body: &k.body, label: "constructor", pos: k.pos,
                },
                &mut imports, &mut data,
            )?;
            let mut params = vec![me];
            params.extend(info.ctor_params.iter().copied());
            funcs[kidx as usize] = Some(TFunc {
                name: format!("{}.constructor", c.name),
                params,
                ret: Type::Void,
                locals: body.1,
                body: body.0,
            });
        }
        // P.new(args): allocate, run field initializers, run the constructor
        let n = info.ctor_params.len() as u32;
        let obj = TE {
            e: TExpr::Local(n),
            ty: me,
        };
        let mut body = vec![TStmt::Set(
            n,
            TE {
                e: TExpr::Alloc((info.fields.len() as u32 * FIELD_BYTES).max(FIELD_BYTES)),
                ty: me,
            },
        )];
        for (offset, ty, v) in field_inits {
            body.push(TStmt::FieldSet {
                obj: obj.clone(),
                offset,
                ty,
                value: v,
            });
        }
        if let Some(kidx) = info.ctor_idx {
            let mut args = vec![obj.clone()];
            args.extend(info.ctor_params.iter().enumerate().map(|(i, t)| TE {
                e: TExpr::Local(i as u32),
                ty: *t,
            }));
            body.push(TStmt::Expr(TE {
                e: TExpr::Call(kidx, args),
                ty: Type::Void,
            }));
        }
        if c.state_container {
            body.push(TStmt::StateRegister(obj.clone()));
        }
        body.push(TStmt::Return(Some(obj)));
        funcs[info.new_idx as usize] = Some(TFunc {
            name: format!("{}.new", c.name),
            params: info.ctor_params.clone(),
            ret: me,
            locals: new_locals,
            body,
        });
        // Generated source-independent whole-concrete-type copy plan. The
        // checker has proved each slot is scalar or permanently immutable; emitting
        // an allocation plus typed field loads/stores creates a fresh object
        // without invoking any initializer or user constructor a second time.
        // The copy function is private and has no reflective field access.
        for (copy_idx, mode, method_name) in [
            (info.deep_copy_idx, crate::copy_graph_v1::CopyMode::Deep, "copy_deep"),
            (info.shallow_copy_idx, crate::copy_graph_v1::CopyMode::Shallow, "copy"),
        ] {
            let Some(copy_idx) = copy_idx else { continue; };
            if scalar_arrays::is_array(&g, me).is_some() {
                funcs[copy_idx as usize] = Some(scalar_arrays::copier(&c.name, method_name, me));
                continue;
            }
            authenticate_flat_copy_aot(&g.classes, ci as u32, c.pos, mode)?;
            let source = TE { e: TExpr::Local(0), ty: me };
            let cloned = TE { e: TExpr::Local(1), ty: me };
            let mut body = vec![TStmt::Set(1, TE {
                e: TExpr::Alloc((info.fields.len() as u32 * FIELD_BYTES).max(FIELD_BYTES)),
                ty: me,
            })];
            for field in &info.fields {
                body.push(TStmt::FieldSet {
                    obj: cloned.clone(),
                    offset: field.slot,
                    ty: field.ty,
                    value: TE { e: TExpr::FieldGet {
                        obj: Box::new(source.clone()), offset: field.slot,
                    }, ty: field.ty },
                });
            }
            body.push(TStmt::Return(Some(cloned)));
            let generated = TFunc {
                name: format!("{}.{method_name}$generated", c.name),
                params: vec![me], ret: me, locals: vec![me], body,
            };
            audit_generated_flat_copy(info, me, &generated, c.pos)?;
            funcs[copy_idx as usize] = Some(generated);
        }
        for (m, mi) in c.methods.iter().zip(&info.methods) {
            if scalar_arrays::is_array(&g, me).is_some() {
                funcs[mi.idx as usize] = Some(scalar_arrays::method(&c.name, me, mi));
                continue;
            }
            let owner = Owner::Class {
                c: ci as u32,
                ctor: false,
                is_static: m.is_static,
            };
            let mut named = Vec::new();
            if !m.is_static {
                named.push(("self", me, mi.mutable_receiver));
            }
            named.extend(m.params.iter().zip(&mi.params).map(|(q, t)| (q.name.as_str(), *t, receives::rebinds(q, *t))));
            let label = format!("{}.{}", c.name, m.name);
            let body = body_check(
                &g,
                BodyCheckInput {
                    owner, index: mi.idx, named: &named, mail: None, ret: mi.ret,
                    body: &m.body, label: &label, pos: m.pos,
                },
                &mut imports, &mut data,
            )?;
            funcs[mi.idx as usize] = Some(TFunc {
                name: label,
                params: named.iter().map(|x| x.1).collect(),
                ret: mi.ret,
                locals: body.1,
                body: body.0,
            });
        }
    }

    // ---- actors: state initializers, receive, methods
    let mut tactors = Vec::new();
    let host_names = crate::module_lower::host_names(p.actors.iter().map(|a| a.name.as_str()));
    for (ai, a) in p.actors.iter().enumerate() {
        let info = &g.actors[ai];
        let owner = Owner::Actor { a: ai as u32 };
        let mut inits = Vec::new();
        let mut init_locals = Vec::new();
        let earlier: usize = tactors.iter().map(|a: &TActor| a.init_locals.len()).sum();
        for (f, fi) in a.fields.iter().zip(&info.fields) {
            let first = (1 + earlier + init_locals.len()) as u32;
            inits.push((fi.slot, field_init(&g, f, fi.ty, &a.name, true, (first, &mut init_locals), &mut imports, &mut data)?
                .ok_or_else(|| Diagnostic::new(f.pos, "E_INIT", "actor fields require initializers"))?));
        }
        if let (Some(r), Some(ridx)) = (&a.receive, info.receive_idx) {
            let label = format!("{}.receive", a.name);
            let named = [("$value", Type::Int, false), ("$sequence", Type::Int, false)];
            let body = body_check(
                &g,
                BodyCheckInput {
                    owner, index: ridx, named: &named,
                    mail: Some((r.mail.as_str(), info.payload)),
                    ret: Type::Void, body: &r.body, label: &label, pos: r.pos,
                },
                &mut imports, &mut data,
            )?;
            let tfunc = TFunc {
                name: label,
                params: vec![Type::Int, Type::Int],
                ret: Type::Void,
                locals: body.1,
                body: body.0,
            };
            if r.suspends {
                if !task_main {
                    return Err(Diagnostic::new(r.pos, "E_SUSPEND",
                        "a receive that awaits runs on the task scheduler: declare 'pub susp fnc main()'"));
                }
                tasks.push(task_plan::plan(&tfunc, ridx, r.pos)?);
            }
            funcs[ridx as usize] = Some(tfunc);
        }
        for (m, mi) in a.methods.iter().zip(&info.methods) {
            for (q, t) in m.params.iter().zip(&mi.params).map(|(q, t)| (q, *t)).chain(std::iter::once((
                &Param {
                    omittable: false, none_default: None, receives: None, omission_default: None,
                    name: String::new(),
                    ty: mi.ret,
                    mutable: false,
                    pos: m.pos,
                },
                mi.ret,
            ))) {
                actor_type_ok(&g, &a.name, t, q.pos)?;
            }
            let named: Vec<(&str, Type, bool)> = m
                .params
                .iter()
                .zip(&mi.params)
                .map(|(q, t)| (q.name.as_str(), *t, receives::rebinds(q, *t)))
                .collect();
            let label = format!("{}.{}", a.name, m.name);
            let body = body_check(
                &g,
                BodyCheckInput {
                    owner, index: mi.idx, named: &named, mail: None, ret: mi.ret,
                    body: &m.body, label: &label, pos: m.pos,
                },
                &mut imports, &mut data,
            )?;
            funcs[mi.idx as usize] = Some(TFunc {
                name: label,
                params: mi.params.clone(),
                ret: mi.ret,
                locals: body.1,
                body: body.0,
            });
        }
        tactors.push(TActor {
            name: host_names[ai].clone(),
            kind: a.kind,
            payload: info.payload,
            payload_values: match info.payload {
                Type::Bool => Some(2),
                Type::Enum(e) => Some(p.enums[e as usize].variants.len() as u32),
                _ => None,
            },
            inits,
            init_locals,
            state: a.fields.iter().zip(&info.fields).map(|(f, fi)| crate::actor_state_manifest_v1::StateField {
                name: fi.name.clone(),
                ty: fi.ty,
                literal: f.init.as_ref().is_some_and(crate::actor_state_manifest_v1::literal_initializer),
            }).collect(),
            receive: info.receive_idx,
        });
    }

    validate_generator_graph(&generators, p)?;
    if p.classes.iter().any(|c| c.state_container) {
        imports.extend([Import::StateRegister, Import::StateEnter, Import::StateLeave]);
    }
    imports.sort();
    imports.dedup();
    let funcs: Vec<TFunc> = funcs.into_iter().map(|f| f.expect("every function index is defined")).collect();
    let actor_calls = g.actor_calls.take();
    let errors = if actor_calls.is_empty() { Vec::new() } else { escaping_errors(&funcs) };
    for (actor, callee, pos) in actor_calls {
        let resumes = |at: usize| tasks.iter().any(|t| t.function as usize == at)
            || p.funcs.get(at).is_some_and(|f| f.is_generator || f.is_suspending);
        let why = crate::actor_stack_bound::call_effect(&funcs, resumes, callee as usize)
            .or_else(|| errors[callee as usize].any().then_some("can end with an error that it does not catch"));
        if let Some(why) = why {
            return Err(Diagnostic::new(pos, "E_ISOLATION", format!(
                "actor '{}' cannot call '{}': it {why}",
                g.actors[actor as usize].name, p.funcs[callee as usize].name)));
        }
    }
    // Explicit DATA effects must survive actual typed body lowering. Task
    // and generator bodies have separate IR; do not silently audit stubs.
    if p.actors.iter().any(|a| a.sends.is_some()) {
        // A sole straight-line task main is an external sender. Its typed
        // body is retained in funcs and has no suspended continuation.
        // Reject any edge into that entry from the actor effect graph.
        let simple_entry = matches!(tasks.as_slice(), [entry] if entry.function == main
            && entry.steps.iter().all(|step| matches!(step,
                TTaskStep::Run(_) | TTaskStep::Return(_) | TTaskStep::Unreachable)));
        if (!tasks.is_empty() && !simple_entry) || !generators.is_empty() {
            return Err(Diagnostic::new(Pos::default(), "E_ACTOR_SEND_CONTRACT",
                "explicit actor DATA effects are not yet verified across task/generator lowering"));
        }
        let inspect = |e: &TE, sends: &mut Vec<Type>, calls: &mut Vec<u32>| {
            match &e.e {
                TExpr::Send { value, .. } => sends.push(value.ty),
                TExpr::Call(index, _) if simple_entry && *index == main => calls.push(u32::MAX),
                TExpr::Call(index, _) => calls.push(*index),
                // Spawn has implicit actor initialization effects not modeled
                // by ordinary typed function edges. Reject a reachable spawn
                // until its authority and initialization graph are modeled.
                TExpr::Spawn(_) => calls.push(u32::MAX),
                _ => {}
            }
        };
        let graph: Vec<EffectNode<Type>> = funcs.iter().map(|f| {
            let sends = std::cell::RefCell::new(Vec::new());
            let calls = std::cell::RefCell::new(Vec::new());
            any_in_stmts(&f.body, &|e| {
                inspect(e, &mut sends.borrow_mut(), &mut calls.borrow_mut());
                false
            });
            EffectNode { sends: sends.into_inner(), calls: calls.into_inner() }
        }).collect();
        for (ai, actor) in p.actors.iter().enumerate() {
            let Some(clause) = actor.sends else { continue };
            let allowed = match clause {
                ActorSendEffect::Never => None,
                ActorSendEffect::Payload(t) => Some(res(t)?),
            };
            let info = &g.actors[ai];
            let roots: Vec<u32> = info.receive_idx.into_iter()
                .chain(info.methods.iter().map(|m| m.idx)).collect();
            let initializers: Vec<EffectNode<Type>> = tactors[ai].inits.iter()
                .map(|(_, init)| {
                    let sends = std::cell::RefCell::new(Vec::new());
                    let calls = std::cell::RefCell::new(Vec::new());
                    any_in(init, &|e| {
                        inspect(e, &mut sends.borrow_mut(), &mut calls.borrow_mut());
                        false
                    });
                    EffectNode { sends: sends.into_inner(), calls: calls.into_inner() }
                }).collect();
            audit_effect(allowed, &graph, &roots, &initializers).map_err(|e|
                Diagnostic::new(actor.pos, "E_ACTOR_SEND_CONTRACT",
                    format!("actor '{}' has an unverified outbound DATA effect: {e:?}", actor.name)))?;
        }
    }
    // A pure declaration is a checked transitive effect contract, not a hint.
    // Inspect fully resolved typed calls, including branches that are never
    // executed at runtime. Other functions are impure unless declared pure.
    for (idx, f) in p.funcs.iter().enumerate() {
        if !f.is_pure { continue; }
        if f.is_generator || !pure_stmts(&funcs[idx].body, &g.pure_indices) {
            return Err(Diagnostic::new(f.pos, "E_PURE",
                format!("pure fnc '{}' cannot perform I/O, use shared state, or call an impure function", f.name)));
        }
    }
    let strings = funcs
        .iter()
        .any(|f| f.params.contains(&Type::Str) || f.ret == Type::Str || f.locals.contains(&Type::Str) || any_in_stmts(&f.body, &uses_str))
        || tactors.iter().any(|a| a.inits.iter().any(|(_, e)| any_in(e, &uses_str)));
    for f in &funcs { audit_cleanup_slots(f)?; }
    audit_cleanup_call_effects(&funcs, &p.funcs)?;
    let concat = funcs.iter().any(|f| any_in_stmts(&f.body, &uses_concat));
    // Even uncalled match-only functions emit tag and payload loads.
    // The module's memory must not depend on a call constructing an ADT.
    let adt_memory_access = funcs.iter().any(|f| any_in_stmts(&f.body,
        &|e| matches!(e.e, TExpr::AdtNew { .. } | TExpr::DataNew { .. } | TExpr::DataField(..) | TExpr::AdtIs { .. }
            | TExpr::AdtPayload(_) | TExpr::AdtPropagate { .. } | TExpr::Trap { .. }
            | TExpr::ErrorNew { .. } | TExpr::ErrorMessage(_))));
    // unwrap() throws from inside an expression, so its steps count as well.
    let guest_eh = funcs.iter().any(|f| guest_eh_in_stmts(&f.body)
        || any_in_stmts(&f.body, &|e| match &e.e {
            TExpr::Trap { .. } => true,
            TExpr::Sequence(steps, _) => guest_eh_in_stmts(steps),
            _ => false,
        }));
    let raise_tag = funcs.iter().any(|f| stmt_exists(&f.body, &|s| matches!(s, TStmt::Raise(_))));
    let catch_depth = funcs.iter().any(|f| stmt_exists(&f.body, &|s| matches!(s, TStmt::Recover { .. })));
    // Failed integer arithmetic is an ordinary guest error (atto-spec
    // decisions/2026-12-22-arithmetic.md). Modules where nothing can observe
    // it keep the plain trap and byte-identical output.
    let reads_errors = catch_depth || funcs.iter().any(|f|
        stmt_exists(&f.body, &|s| matches!(s, TStmt::Try { catch: Some(_), .. }))
        || any_in_stmts(&f.body, &|e| matches!(e.e, TExpr::Trap { .. })));
    let runs_cleanup = funcs.iter().any(|f|
        stmt_exists(&f.body, &|s| matches!(s, TStmt::Try { .. } | TStmt::Defer { .. })));
    let arith_errors = if !(reads_errors || runs_cleanup)
        || !(!generators.is_empty() || !tasks.is_empty()
            || funcs.iter().any(|f| any_in_stmts(&f.body, &may_fail_arithmetic)))
    {
        None
    } else if !reads_errors {
        Some(ArithErrors::Coded)
    } else {
        let mut packed = [0i64; 3];
        let pos = p.funcs[main as usize].pos;
        for (slot, text) in packed.iter_mut().zip(ARITHMETIC_DIAGNOSTICS) {
            let (offset, len) = store_string(&mut data, text, pos)?;
            *slot = (i64::from(offset) << 32) | i64::from(len);
        }
        Some(ArithErrors::Records(packed))
    };
    let mut state_records = BTreeMap::new();
    let mut reached: Vec<Type> = globals.clone();
    while let Some(ty) = reached.pop() {
        let Type::Data(i) = ty else { continue };
        if state_records.contains_key(&i) { continue; }
        let variants: Vec<Vec<Type>> = g.data.get(i).fields().iter().map(|fields| fields.iter().map(|f| f.1).collect()).collect();
        reached.extend(variants.iter().flatten());
        state_records.insert(i, variants);
    }
    globals.extend((0..crate::coverage_export::count()).map(|_| Type::Int));
    Ok(TProgram {
        funcs,
        main,
        imports,
        data,
        heap: !p.classes.is_empty() || !state_records.is_empty() || concat || adt_memory_access || matches!(arith_errors, Some(ArithErrors::Records(_))) || !generators.is_empty() || !tasks.is_empty(),
        generators,
        tasks,
        task_main,
        globals,
        state_records,
        actors: tactors,
        strings,
        guest_eh,
        raise_tag,
        catch_depth,
        arith_errors,
    })
}

// The synchronous Wasm emitter reads activation/capture slots directly.
// Audit their typed local provenance before returning the checked program.
// This is a structural guard, not an allocation or general escape proof:
// evaluation of the captured expression and the host engine may allocate.
fn audit_cleanup_slots(f: &TFunc) -> R<()> {
    let registration = |s: &TStmt| matches!(s, TStmt::Defer { .. } | TStmt::Recover { .. });
    if !stmt_exists(&f.body, &registration) { return Ok(()); }
    let fail = |pos: Pos, why: &str| Diagnostic::new(pos, "E_CLEANUP_STORAGE",
        format!("cleanup storage in '{}': {why}", f.name));
    let Some(TStmt::UnwindFrame { ret, saved, msg, kind, pending }) = f.body.first() else {
        return Err(fail(Pos::default(), "missing owning unwind frame"));
    };
    let mut reserved = BTreeSet::new();
    let mut reserve = |slot: u32, ty: Type, pos: Pos| -> R<()> {
        let local = (slot as usize).checked_sub(f.params.len())
            .and_then(|index| f.locals.get(index));
        if local != Some(&ty) {
            return Err(fail(pos, "slot is not a declared local of the expected type"));
        }
        if !reserved.insert(slot) {
            return Err(fail(pos, "aliased cleanup or unwind slot"));
        }
        Ok(())
    };
    let frame_pos = Pos::default();
    match (*ret, f.ret) {
        (None, Type::Void) => {},
        (Some(slot), ty) if ty != Type::Void => reserve(slot, ty, frame_pos)?,
        _ => return Err(fail(frame_pos, "invalid snapshotted return slot")),
    }
    for (slot, ty) in [(*saved, Type::Bool), (*msg, Type::Error),
                       (*kind, Type::Bool), (*pending, Type::Bool)] {
        reserve(slot, ty, frame_pos)?;
    }
    let persistent_scalar = task_plan::scalar_cleanup_profile(f);
    let forbidden = |s: &TStmt| registration(s) ||
        matches!(s, TStmt::UnwindFrame { .. } | TStmt::Suspend { .. });
    for stmt in &f.body[1..] {
        match stmt {
            TStmt::Defer { flag, args, body, pos } |
            TStmt::Recover { flag, args, body, pos } => {
                reserve(*flag, Type::Bool, *pos)?;
                for (slot, value) in args {
                    if !matches!(value.ty, Type::Int | Type::Bool | Type::Str | Type::Float) {
                        return Err(fail(*pos, "capture type outside synchronous local profile"));
                    }
                    reserve(*slot, value.ty, *pos)?;
                }
                if stmt_exists(body, &forbidden) {
                    return Err(fail(*pos, "nested cleanup frame or suspension in handler"));
                }
            }
            _ if stmt_exists(std::slice::from_ref(stmt), &|s| registration(s) ||
                matches!(s, TStmt::UnwindFrame { .. }) ||
                (!persistent_scalar && matches!(s, TStmt::Suspend { .. }))) => {
                return Err(fail(frame_pos, "nested registration, frame or suspension outside synchronous profile"));
            }
            _ => {},
        }
    }
    // Registration slots are private to their handler. Factory arguments
    // execute in the enclosing scope, never in a published handler's scope.
    // Preserve the separate unwind metadata (e.g. ErrorView message/kind and
    // catch prologues); this check concerns only capture and activation slots.
    let mut capture_slots = BTreeSet::new();
    let mut activation_slots = BTreeSet::new();
    for stmt in &f.body[1..] {
        if let TStmt::Defer { flag, args, .. } | TStmt::Recover { flag, args, .. } = stmt {
            activation_slots.insert(*flag);
            capture_slots.extend(args.iter().map(|(slot, _)| *slot));
        }
    }
    let private_slot = |e: &TE| matches!(&e.e, TExpr::Local(slot)
        if capture_slots.contains(slot) || activation_slots.contains(slot));
    for stmt in &f.body[1..] {
        match stmt {
            TStmt::Defer { args, body, pos, .. } |
            TStmt::Recover { args, body, pos, .. } => {
                if args.iter().any(|(_, e)| any_in(e, &private_slot)) {
                    return Err(fail(*pos, "factory reads private cleanup storage"));
                }
                let owned: BTreeSet<u32> = args.iter().map(|(slot, _)| *slot).collect();
                if any_in_stmts(body, &|e| matches!(&e.e, TExpr::Local(slot)
                    if activation_slots.contains(slot)
                        || (capture_slots.contains(slot) && !owned.contains(slot)))) {
                    return Err(fail(*pos, "handler reads foreign cleanup storage"));
                }
            }
            _ if any_in_stmts(std::slice::from_ref(stmt), &private_slot) => {
                return Err(fail(frame_pos, "ordinary statement reads private cleanup storage"));
            }
            _ => {}
        }
    }
    // Source assignments and unrelated loop/try metadata may not alias the
    // compiler-owned registration/activation/unwind destinations.
    if stmt_exists(&f.body[1..], &|s| match s {
        TStmt::Set(slot, _) => reserved.contains(slot),
        TStmt::Suspend { dest:Some(slot), .. } => reserved.contains(slot),
        TStmt::Try { saved, .. } => reserved.contains(saved),
        TStmt::ForIn { handle_slot, value_slot, .. } =>
            reserved.contains(handle_slot) || reserved.contains(value_slot),
        _ => false,
    }) {
        return Err(fail(frame_pos, "ordinary statement writes a reserved cleanup slot"));
    }
    // Expression emitters also write scratch locals, including inside factory
    // arguments and cleanup bodies. Check every such destination recursively.
    if any_in_stmts(&f.body[1..], &|e| match &e.e {
        TExpr::PrintStrVal { tmp, .. } | TExpr::PrintObj { tmp, .. } |
        TExpr::AdtNew { tmp, .. } | TExpr::DataNew { tmp, .. } | TExpr::AdtExpect { tmp, .. } |
        TExpr::AdtPropagate { tmp, .. } => reserved.contains(tmp),
        TExpr::ErrorNew { message_tmp, handle_tmp, .. } =>
            reserved.contains(message_tmp) || reserved.contains(&handle_tmp.0),
        TExpr::Trap { value_tmp, caught, .. } =>
            value_tmp.iter().any(|slot| reserved.contains(slot))
                || caught.iter().any(|slot| reserved.contains(&slot.0)),
        _ => false,
    }) {
        return Err(fail(frame_pos, "expression scratch aliases a reserved cleanup slot"));
    }
    Ok(())
}

#[cfg(test)]
mod cleanup_slot_integrity_tests {
    use super::*;

    fn integer() -> TE { TE { e: TExpr::I64(7), ty: Type::Int } }
    fn valid() -> TFunc {
        let pos = Pos::default();
        TFunc {
            name: "cleanup_slot_fixture".into(),
            params: vec![Type::Int],
            ret: Type::Int,
            locals: vec![Type::Int, Type::Bool, Type::Error, Type::Bool, Type::Bool,
                         Type::Bool, Type::Int, Type::Bool],
            body: vec![
                TStmt::UnwindFrame { ret: Some(1), saved: 2, msg: 3, kind: 4, pending: 5 },
                TStmt::Defer { flag: 6, args: vec![(7, integer())], body: vec![], pos },
                TStmt::Recover { flag: 8, args: vec![], body: vec![], pos },
                TStmt::Return(Some(integer())),
            ],
        }
    }
    fn rejected(f: &TFunc) { assert!(audit_cleanup_slots(f).is_err()); }

    #[test]
    fn valid_distinct_typed_local_slots() { assert!(audit_cleanup_slots(&valid()).is_ok()); }

    #[test]
    fn pending_failure_requires_nominal_error_slot() {
        let mut f = valid();
        for wrong in [Type::Int, Type::Str, Type::Bool, Type::Float] {
            f.locals[2] = wrong;
            rejected(&f);
        }
        f.locals[2] = Type::Error;
        assert!(audit_cleanup_slots(&f).is_ok());
        let operand = CheckedErrorOperand::literal_message(0, 3, 9, 10);
        assert_eq!(operand.as_expr().ty, Type::Error);
        assert_ne!(Type::Error, Type::Int);
        assert_eq!(Type::Error.name(), "Error");
    }

    #[test]
    fn reject_parameter_bounds_type_and_alias_mutations() {
        for slot in [0, 1, 2, 6, 8, 9, u32::MAX] {
            let mut f = valid();
            if let TStmt::Defer { args, .. } = &mut f.body[1] { args[0].0 = slot; }
            rejected(&f);
        }
        let mut f = valid();
        if let TStmt::Recover { flag, .. } = &mut f.body[2] { *flag = 6; }
        rejected(&f);
        let mut f = valid();
        if let TStmt::Defer { args, .. } = &mut f.body[1] { args.push((7, integer())); }
        rejected(&f);
    }

    #[test]
    fn private_capture_reads_are_scoped_to_their_own_handler() {
        let local = |slot, ty| TE { e: TExpr::Local(slot), ty };
        let mut f = valid();
        if let TStmt::Defer { body, .. } = &mut f.body[1] {
            body.push(TStmt::Expr(local(7, Type::Int)));
        }
        assert!(audit_cleanup_slots(&f).is_ok());
        let mut f = valid();
        if let TStmt::Recover { body, .. } = &mut f.body[2] {
            body.push(TStmt::Expr(local(7, Type::Int)));
        }
        rejected(&f);
        let mut f = valid();
        if let TStmt::Defer { body, .. } = &mut f.body[1] {
            body.push(TStmt::Expr(local(6, Type::Bool)));
        }
        rejected(&f);
        let mut f = valid();
        if let TStmt::Defer { args, .. } = &mut f.body[1] {
            args[0].1 = local(7, Type::Int);
        }
        rejected(&f);
        let mut f = valid();
        f.body.insert(2, TStmt::Block(vec![TStmt::Expr(local(7, Type::Int))]));
        rejected(&f);
        let mut f = valid();
        if let TStmt::Recover { body, .. } = &mut f.body[2] {
            body.push(TStmt::Expr(TE { e: TExpr::ErrorMessage(ErrorHandleSlot(3)), ty: Type::Str }));
            body.push(TStmt::Expr(local(4, Type::Bool)));
        }
        assert!(audit_cleanup_slots(&f).is_ok()); // compiler-issued ErrorView
    }

    #[test]
    fn reject_expression_scratch_alias_in_factory_and_handler() {
        let mut f = valid();
        if let TStmt::Defer { args, .. } = &mut f.body[1] {
            args[0].1 = TE { e: TExpr::AdtExpect {
                source: Box::new(integer()), tmp: 7, success_tag: 1
            }, ty: Type::Int };
        }
        rejected(&f);
        let mut f = valid();
        if let TStmt::Recover { body, .. } = &mut f.body[2] {
            body.push(TStmt::Expr(TE { e: TExpr::Trap {
                value: Box::new(integer()), value_tmp: Some(8), ok: Box::new(integer()),
                caught: None, err: Box::new(integer())
            }, ty: Type::OptionInt }));
        }
        rejected(&f);
        // Non-reserved expression scratch remains outside this guard.
        let mut f = valid();
        f.locals.push(Type::Int);
        if let TStmt::Defer { body, .. } = &mut f.body[1] {
            body.push(TStmt::Expr(TE { e: TExpr::AdtExpect {
                source: Box::new(integer()), tmp: 9, success_tag: 1
            }, ty: Type::Int }));
        }
        assert!(audit_cleanup_slots(&f).is_ok());
    }

    #[test]
    fn reject_missing_frame_nested_registration_and_reserved_write() {
        let mut f = valid(); f.body.remove(0); rejected(&f);
        let mut f = valid();
        let registration = f.body.remove(1); f.body.insert(1, TStmt::Block(vec![registration]));
        rejected(&f);
        let mut f = valid(); f.body.insert(2, TStmt::Set(7, integer())); rejected(&f);
        let mut f = valid();
        if let TStmt::Defer { body, .. } = &mut f.body[1] {
            body.push(TStmt::Suspend { op: TSuspend::Sleep(integer()), dest: None });
        }
        rejected(&f);
    }
}

/// Messages of failed integer arithmetic, in `TProgram::arith_errors` order.
/// The first two are the shared cross-backend diagnostics.
const ARITHMETIC_DIAGNOSTICS: [&str; 3] =
    ["ORES_I64_OVERFLOW", "ORES_I64_DIVISION_BY_ZERO", "ORES_I64_SHIFT_COUNT"];

/// Whether evaluating this node itself (not its operands) can fail with an
/// ordinary arithmetic error.
pub(crate) fn may_fail_arithmetic(value: &TE) -> bool {
    match &value.e {
        TExpr::RefinementCheck(_, _, _, crate::wasm::PANIC_OVERFLOW) => true,
        TExpr::Neg(_) | TExpr::Builtin(Builtin::IntRem | Builtin::IntMod | Builtin::IntDiv, _, _) => true,
        TExpr::Bin(op, a, _) => a.ty == Type::Int && matches!(op,
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div
            | BinOp::Shl | BinOp::LShr | BinOp::AShr),
        _ => false,
    }
}

/// The source guest exception channels. Panic/trap is deliberately absent:
/// it is a fatal runtime outcome, not a catchable or locally recoverable
/// \`Error\`. These two bits are propagated through the typed call graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EscapeEffects {
    throws: bool,
    raises: bool,
    /// Integer arithmetic may throw its ordinary Error. Tracked apart from
    /// `throws`: it keeps a handler reachable, but it neither has to be
    /// declared nor makes a cleanup inadmissible (escaping a cleanup boundary
    /// it becomes a panic).
    arithmetic: bool,
}

impl EscapeEffects {
    fn union(self, other: Self) -> Self {
        Self {
            throws: self.throws || other.throws,
            raises: self.raises || other.raises,
            arithmetic: self.arithmetic || other.arithmetic,
        }
    }
    fn without_throw(self) -> Self {
        Self { throws: false, raises: self.raises, arithmetic: false }
    }
    fn any(self) -> bool { self.throws || self.raises }
}

/// Infer *escaping* effects of a typed expression. A trap discharges only
/// ordinary throw; it cannot intercept raise or a fatal runtime panic.
/// Evaluation of arguments occurs outside the called function's handler,
/// so argument effects must also be included in the result.
fn expr_escape_effects(value: &TE, effects: &[EscapeEffects]) -> EscapeEffects {
    let own = EscapeEffects { arithmetic: may_fail_arithmetic(value), ..Default::default() };
    own.union(operand_escape_effects(value, effects))
}

fn operand_escape_effects(value: &TE, effects: &[EscapeEffects]) -> EscapeEffects {
    fn combine<'a>(values: impl IntoIterator<Item=&'a TE>, effects: &[EscapeEffects]) -> EscapeEffects {
        values.into_iter().fold(EscapeEffects::default(),
            |acc, v| acc.union(expr_escape_effects(v, effects)))
    }
    match &value.e {
        TExpr::I64(_) | TExpr::F64(_) | TExpr::Bool(_)
        | TExpr::StrConst(_, _) | TExpr::Local(_) | TExpr::PrintStr { .. }
        | TExpr::EnumVal(_) | TExpr::GlobalGet(_) | TExpr::Alloc(_)
        | TExpr::CollectionAlloc(_) | TExpr::ArrayCell { store: None, .. }
        | TExpr::TraceSpanBegin { .. } | TExpr::TraceSpanEnd { .. }
        | TExpr::Spawn(_) | TExpr::RemoteActor(_) | TExpr::ErrorHandle(_) | TExpr::ErrorMessage(_)
        | TExpr::ErrorSameIdentity(_, _) => EscapeEffects::default(),
        TExpr::RefinementCheck(v, _, _, _) | TExpr::IntToFloat(v) | TExpr::FNeg(v) | TExpr::Neg(v)
        | TExpr::Not(v) | TExpr::Print { value: v, .. }
        | TExpr::PrintStrVal { value: v, .. } | TExpr::AdtIs { obj: v, .. }
        | TExpr::AdtPayload(v) | TExpr::AdtPropagate { source: v, .. } | TExpr::AdtExpect { source: v, .. }
        | TExpr::FieldGet { obj: v, .. }
        | TExpr::CollectionLoad { array: v, .. }
        | TExpr::LayoutCell { obj: v, store: None, .. }
        | TExpr::ArrayCell { store: Some(v), .. } | TExpr::ArrayStorage { cells: v, .. }
        | TExpr::StateFieldRead { obj: v, .. }
        | TExpr::PrintObj { obj: v, .. } | TExpr::ErrorNew { message: v, .. } =>
            expr_escape_effects(v, effects),
        TExpr::Trap { value: v, .. } =>
            expr_escape_effects(v, effects).without_throw(),
        TExpr::Bin(_, a, b) | TExpr::Builtin(_, a, b)
        | TExpr::LayoutCell { obj: a, store: Some(b), .. }
        | TExpr::Send { target: a, value: b } =>
            combine([a.as_ref(), b.as_ref()], effects),
        TExpr::Sequence(steps, tail) =>
            stmts_escape_effects(steps, effects)
                .union(expr_escape_effects(tail, effects)),
        TExpr::Ternary(cond, yes, no) =>
            combine([cond.as_ref(), yes.as_ref(), no.as_ref()], effects),
        TExpr::Str(_, receiver, arg) =>
            expr_escape_effects(receiver, effects)
                .union(arg.as_ref().map_or(EscapeEffects::default(),
                    |v| expr_escape_effects(v, effects))),
        TExpr::DataNew { values, .. } => combine(values.iter().map(|(_, v)| v), effects),
        TExpr::DataField(obj, _) => expr_escape_effects(obj, effects),
        TExpr::AdtNew { payload, .. } =>
            payload.as_ref().map_or(EscapeEffects::default(),
                |v| expr_escape_effects(v, effects)),
        TExpr::Call(target, args) => {
            let callee = effects.get(*target as usize).copied().unwrap_or(
                // Unknown typed call targets must fail closed, not be assumed pure.
                EscapeEffects { throws: true, raises: true, arithmetic: true });
            combine(args.iter(), effects).union(callee)
        }
    }
}

/// Compute escaping effects through typed blocks. An ordinary catch handles
/// the entire ordinary-throw effect of its protected body, including calls,
/// nested handlers and error-producing arguments; a raise always bypasses it.
/// The catch body is analyzed independently because it may itself escape.
fn stmts_escape_effects(body: &[TStmt], effects: &[EscapeEffects]) -> EscapeEffects {
    let mut all = EscapeEffects::default();
    for stmt in body {
        let next = match stmt {
            TStmt::Set(_, value) | TStmt::GlobalSet(_, value)
            | TStmt::Expr(value) | TStmt::StateRegister(value)
            | TStmt::Return(Some(value)) =>
                expr_escape_effects(value, effects),
            TStmt::Return(None) | TStmt::UnwindFrame { .. }
            | TStmt::RecoverNext | TStmt::Break | TStmt::Continue
            | TStmt::Unreachable | TStmt::Panic(_) => EscapeEffects::default(),
            TStmt::Suspend { op, .. } => suspend_operands(op).into_iter()
                .fold(EscapeEffects::default(), |acc, v| acc.union(expr_escape_effects(v, effects))),
            TStmt::Throw(value) => expr_escape_effects(value.as_expr(), effects)
                .union(EscapeEffects { throws: true, ..Default::default() }),
            TStmt::Raise(value) => expr_escape_effects(value.as_expr(), effects)
                .union(EscapeEffects { raises: true, ..Default::default() }),
            TStmt::CollectionStore { array: obj, value, .. } |
            TStmt::FieldSet { obj, value, .. } |
            TStmt::StateFieldWrite { obj, value, .. } =>
                expr_escape_effects(obj, effects)
                    .union(expr_escape_effects(value, effects)),
            TStmt::StateCriticalWrite(inner) | TStmt::Block(inner) =>
                stmts_escape_effects(inner, effects),
            TStmt::If(arms, other) => {
                let mut result = other.as_ref().map_or(EscapeEffects::default(),
                    |b| stmts_escape_effects(b, effects));
                for (cond, arm) in arms {
                    result = result.union(expr_escape_effects(cond, effects))
                        .union(stmts_escape_effects(arm, effects));
                }
                result
            }
            TStmt::Loop { cond, body, update } =>
                cond.as_ref().map_or(EscapeEffects::default(),
                    |v| expr_escape_effects(v, effects))
                    .union(stmts_escape_effects(body, effects))
                    .union(stmts_escape_effects(update, effects)),
            TStmt::ForIn { source, body, .. } =>
                // Pulling the generator runs its body, arithmetic included.
                EscapeEffects { arithmetic: true, ..Default::default() }
                    .union(expr_escape_effects(source, effects))
                    .union(stmts_escape_effects(body, effects)),
            TStmt::Try { body, catch, finally, .. } => {
                let protected = stmts_escape_effects(body, effects);
                let handled = if catch.is_some() {
                    protected.without_throw()
                } else { protected };
                // An ordinary Error handler cannot execute when the
                // protected region cannot emit an ordinary Error. Ignore
                // unreachable handler effects, without discharging raises.
                let caught = if protected.throws || protected.arithmetic {
                    catch.as_ref().map_or(EscapeEffects::default(),
                        |b| stmts_escape_effects(b, effects))
                } else { EscapeEffects::default() };
                let cleanup = finally.as_ref().map_or(EscapeEffects::default(),
                    |b| stmts_escape_effects(b, effects));
                handled.union(caught).union(cleanup)
            }
            // Registration expressions run immediately; callbacks run
            // only on exit/failure. Including them remains conservative.
            // In particular, we NEVER assume recover handles the current
            // function's own errors: caller catches outrank callee recover.
            TStmt::Defer { args, body, .. } |
            TStmt::Recover { args, body, .. } => {
                let captures = args.iter().fold(EscapeEffects::default(),
                    |acc, (_, arg)| acc.union(expr_escape_effects(arg, effects)));
                captures.union(stmts_escape_effects(body, effects))
            }
        };
        all = all.union(next);
        // The same structural definite-exit analysis used for guest
        // emission also establishes that later statements cannot execute.
        // Never infer an outgoing effect from dead code after return/raise.
        if returns(std::slice::from_ref(stmt)) { break; }
    }
    all
}

/// The errors that leave each function, by monotone fixed point, so recursion
/// and mutually recursive call groups converge without unsound assumptions.
fn escaping_errors(funcs: &[TFunc]) -> Vec<EscapeEffects> {
    let mut effects = vec![EscapeEffects::default(); funcs.len()];
    loop {
        let mut changed = false;
        for (index, f) in funcs.iter().enumerate() {
            let next = stmts_escape_effects(&f.body, &effects);
            if next != effects[index] {
                effects[index] = effects[index].union(next);
                changed = true;
            }
        }
        if !changed { return effects; }
    }
}

/// Validate each cleanup body with those exact effects. A callee that
/// catches its own throw, or a call wrapped in \`trap\`, can now be used
/// safely within cleanup; an escaping raise can never be suppressed by
/// an ordinary catch/trap. Unreachable-code precision remains deliberately
/// conservative until the CFG effect solver is complete.
fn audit_cleanup_call_effects(funcs: &[TFunc], declared: &[Func]) -> R<()> {
    let effects = escaping_errors(funcs);
    // A clause list asserts an upper bound on the ordinary exceptional
    // channels, not merely an annotation for documentation. Omission of a
    // clause inside an explicit list means that effect cannot escape.
    // Fully unannotated legacy functions remain inference-only.
    for (index, f) in declared.iter().enumerate() {
        let Some(contract) = f.declared_effects else { continue; };
        let actual = effects[index];
        if (actual.throws && !contract.throws) || (actual.raises && !contract.raises) {
            let missing = match (actual.throws && !contract.throws, actual.raises && !contract.raises) {
                (true, true) => "throws(Error), raises(Error)",
                (true, false) => "throws(Error)",
                (false, true) => "raises(Error)",
                (false, false) => unreachable!(),
            };
            return Err(Diagnostic::new(f.pos, "E_EFFECT",
                format!("function '{}' declares an incomplete exceptional-effect upper bound: escaping {missing}", f.name)));
        }
    }

    // Only registration is limited to the top-level browser profile:
    // try/finally and branch nesting can already be arbitrary.
    fn verify_scopes(body: &[TStmt], effects: &[EscapeEffects]) -> R<()> {
        for stmt in body {
            match stmt {
                TStmt::Defer { body: cleanup, pos, .. } |
                TStmt::Recover { body: cleanup, pos, .. } => {
                    if stmts_escape_effects(cleanup, effects).any() {
                        return Err(Diagnostic::new(*pos, "E_UNWIND_EFFECT",
                            "cleanup/recovery callback has a provably escaping throw or raise"));
                    }
                }
                TStmt::Try { body: inner, catch, finally, pos, .. } => {
                    if finally.as_ref().is_some_and(|b|
                        stmts_escape_effects(b, effects).any())
                    {
                        return Err(Diagnostic::new(*pos, "E_UNWIND_EFFECT",
                            "finally has an escaping throw or raise"));
                    }
                    verify_scopes(inner, effects)?;
                    if let Some(handler) = catch {
                        verify_scopes(handler, effects)?;
                    }
                    if let Some(cleanup) = finally {
                        verify_scopes(cleanup, effects)?;
                    }
                }
                TStmt::If(arms, other) => {
                    for (_, inner) in arms { verify_scopes(inner, effects)?; }
                    if let Some(inner) = other { verify_scopes(inner, effects)?; }
                }
                TStmt::Loop { body: inner, update, .. } => {
                    verify_scopes(inner, effects)?;
                    verify_scopes(update, effects)?;
                }
                TStmt::ForIn { body: inner, .. } |
                TStmt::Block(inner) | TStmt::StateCriticalWrite(inner) =>
                    verify_scopes(inner, effects)?,
                _ => {}
            }
        }
        Ok(())
    }
    for f in funcs { verify_scopes(&f.body, &effects)?; }
    crate::index_export::checked_records(|records| {
        for r in records {
            let i = r.index as usize;
            if let (Some(decl), Some(actual)) = (declared.get(i), effects.get(i)) {
                if r.owner == "top" && r.qname == decl.name {
                    r.record_contract(decl, actual.throws, actual.raises);
                }
            }
        }
    });
    Ok(())
}

fn tn_plain(t: Type, tn: &[(String, Pos)], classes: &[String], enums: &EnumTable, actors: &[String]) -> String {
    match t {
        Type::Data(i) => enums.get(i).name.clone(),
        Type::EnumOf(i) => enums.uses[i as usize].name.clone(),
        Type::Class(i) => enums.of(t).map_or_else(|| classes[i as usize].clone(), |made| made.name.clone()),
        Type::Enum(i) => enums.decls[i as usize].name.clone(),
        Type::ActorRef(i) => format!("ActorRef<{}>", actors[i as usize]),
        Type::Named(i) | Type::NamedRef(i) | Type::Callable(i) => tn[i as usize].0.clone(),
        t => t.name().to_string(),
    }
}

/// The variant whose number is the mail in local 0, which the receive entry has
/// checked. Mail is one i64, and a variant is an i32.
fn mailed_variant(tags: std::ops::Range<u32>, ty: Type) -> TE {
    if tags.len() == 1 { return TE { e: TExpr::EnumVal(tags.start), ty }; }
    let middle = tags.start + tags.len() as u32 / 2;
    let int = |e| Box::new(TE { e, ty: Type::Int });
    let below = TE { e: TExpr::Bin(BinOp::Lt, int(TExpr::Local(0)), int(TExpr::I64(i64::from(middle)))), ty: Type::Bool };
    TE {
        e: TExpr::Ternary(Box::new(below), Box::new(mailed_variant(tags.start..middle, ty)), Box::new(mailed_variant(middle..tags.end, ty))),
        ty,
    }
}

/// Actors are isolated from sibling classes and other actors, and from enums
/// that own something. Any other enum is only data.
fn actor_type_ok(g: &Globals, actor: &str, t: Type, pos: Pos) -> R<()> {
    match t {
        // Arrays and pairs are part of the language, not a declaration beside the actor.
        Type::Class(_) if scalar_arrays::is_array(g, t).is_some() || pairs::is_pair(g, t).is_some() => Ok(()),
        Type::Class(_) if g.data.of(t).is_some() => Err(Diagnostic::new(pos, "E_ISOLATION", format!(
            "actor '{actor}' cannot use enum '{}': it can hold an object, and an actor may only use an enum of plain values", g.tn(t)))),
        Type::Class(i) => Err(isolation(pos, actor, "sibling class", &g.classes[i as usize].name)),
        Type::ActorRef(i) => Err(isolation(pos, actor, "actor", &g.actors[i as usize].name)),
        _ => Ok(()),
    }
}

/// Whether a class field may leave its first value to the constructor. Binding
/// and storage mode must agree; the parser never separates them.
fn may_defer(f: &Field) -> bool {
    f.binding.may_defer()
        && f.mode == if f.binding.rebindable() { FieldMode::Constructor } else { FieldMode::Final }
}

/// `locals` belongs to the function that runs the initializers; its next slot
/// comes first.
#[allow(clippy::too_many_arguments)]
fn field_init(
    g: &Globals, f: &Field, ty: Type, owner: &str, actor: bool, (first, locals): (u32, &mut Vec<Type>),
    imports: &mut Vec<Import>, data: &mut Vec<u8>,
) -> R<Option<TE>> {
    let Some(init) = f.init.as_ref() else {
        // Defense in depth: a missing value may only represent the checked
        // ordinary-class constructor obligation. Actor/state/const fields
        // cannot silently turn absent values into allocator bytes.
        if actor || !may_defer(f) {
            return Err(Diagnostic::new(f.pos, "E_INIT",
                format!("field '{owner}.{}' has no valid deferred initialization authority", f.name)));
        }
        return Ok(None);
    };
    if let Type::Class(child) = ty {
        let leaf = &g.classes[child as usize];
        if !actor && !f.referent_mutable && leaf.immutable_copy_leaf &&
            matches!(&init.kind, ExprKind::New(name, args) if name == &leaf.name && args.is_empty()) {
            return Ok(Some(TE { e: TExpr::Call(leaf.new_idx, vec![]), ty }));
        }
        return Err(Diagnostic::new(init.pos, "E_COPY_UNPROVEN", "nested initializer lacks a verified immutable leaf witness"));
    }
    if !const_init(init) {
        return Err(Diagnostic::new(
            init.pos,
            "E_UNSUPPORTED",
            format!(
                "field initializer '{owner}.{}' must be a constant expression; initialize computed values in the constructor",
                f.name
            ),
        ));
    }
    let mut cx = FnCx::new(g, Owner::FieldInit { actor }, Type::Void, imports, data);
    cx.nparams = first;
    let v = cx.consume_expected(init, ty)?;
    locals.append(&mut cx.locals);
    if v.ty != ty {
        return Err(type_err(
            init.pos,
            format!(
                "field '{owner}.{}' has type {} but its initializer has type {}",
                f.name,
                g.tn(ty),
                g.tn(v.ty)
            ),
        ));
    }
    if !actor && f.binding == FieldBinding::Const {
        let _ = checked_const_i64::evaluate(&v, &BTreeMap::new(), init.pos)?;
    }
    Ok(Some(v))
}

/// Check one callable body. `named` are the wasm parameters in order.
#[allow(clippy::too_many_arguments)]

#[derive(Clone)]
struct ConstructorInitFlow {
    /// Every currently reachable path has assigned the field.
    definite: BTreeSet<String>,
    /// At least one reachable path has assigned the field. A subsequent
    /// write would assign a fixed (not 'let') field twice on that path.
    possible: BTreeSet<String>,
}

impl ConstructorInitFlow {
    fn join(&mut self, other: &Self) {
        self.definite.retain(|name| other.definite.contains(name));
        self.possible.extend(other.possible.iter().cloned());
    }
}

#[cfg(test)]
mod constructor_flow_join_tests {
    use super::*;
    // Independently enumerate nonempty sets of three-field concrete paths.
    fn abstract_paths(paths: u16) -> ConstructorInitFlow {
        let mut definite = BTreeSet::new();
        let mut possible = BTreeSet::new();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            if (0..8).filter(|s| paths & (1 << s) != 0).all(|s| s & (1 << i) != 0) {
                definite.insert(name.to_string());
            }
            if (0..8).any(|s| paths & (1 << s) != 0 && s & (1 << i) != 0) {
                possible.insert(name.to_string());
            }
        }
        ConstructorInitFlow { definite, possible }
    }

    #[test]
    fn exhaustive_constructor_join_matches_concrete_path_union() {
        let states: Vec<_> = (1..=255).map(abstract_paths).collect();
        let mut checked = 0;
        for a in 1u16..=255 {
            for b in 1u16..=255 {
                let mut actual = states[(a - 1) as usize].clone();
                actual.join(&states[(b - 1) as usize]);
                let expected = &states[((a | b) - 1) as usize];
                assert_eq!(actual.definite, expected.definite);
                assert_eq!(actual.possible, expected.possible);
                checked += 1;
            }
        }
        assert_eq!(checked, 65025);
        println!("RUST_CONSTRUCTOR_JOIN_ORACLE_PASS path_sets=255 joins={checked}");
    }
}

fn ctor_init_expr(e: &Expr, flow: &ConstructorInitFlow, fields: &[FieldInfo]) -> R<()> {
    match &e.kind {
        ExprKind::Sequence(..) => Err(Diagnostic::new(e.pos, "E_UNSUPPORTED",
            "sequence expressions in constructors require initialization flow analysis")),
        ExprKind::Await(_) | ExprKind::Task { .. } | ExprKind::SpawnTask { .. } | ExprKind::SuspLambda { .. } =>
            Err(Diagnostic::new(e.pos, "E_SUSPEND", "constructors cannot suspend or start tasks")),
        ExprKind::Duration(_) => Ok(()),
        ExprKind::Member(base, name) if matches!(base.kind, ExprKind::SelfRef) => {
            if fields.iter().any(|f| f.deferred && f.name == *name)
                && !flow.definite.contains(name) {
                return Err(Diagnostic::new(e.pos, "E_INIT_READ",
                    format!("read of field '{name}' before definite initialization")));
            }
            Ok(())
        }
        ExprKind::Member(base, _) => ctor_init_expr(base, flow, fields),
        ExprKind::MethodCall(base, _, args) => {
            ctor_init_expr(base, flow, fields)?;
            for arg in args { ctor_init_expr(arg, flow, fields)?; }
            Ok(())
        }
        ExprKind::Unary(_, v) | ExprKind::Trap(v) | ExprKind::Propagate(v)
        | ExprKind::Ownership(_, _, v) | ExprKind::Ascribe(v, _, _) => ctor_init_expr(v, flow, fields),
        ExprKind::Binary(_, a, b) => {
            ctor_init_expr(a, flow, fields)?;
            ctor_init_expr(b, flow, fields)
        }
        ExprKind::Ternary(cond, yes, no) => {
            ctor_init_expr(cond, flow, fields)?;
            ctor_init_expr(yes, flow, fields)?;
            ctor_init_expr(no, flow, fields)
        }
        ExprKind::Index(base, index) => {
            ctor_init_expr(base, flow, fields)?;
            ctor_init_expr(index, flow, fields)
        }
        ExprKind::Slice { base, start, end, step } => {
            ctor_init_expr(base, flow, fields)?;
            for e in [start, end, step].into_iter().flatten() { ctor_init_expr(e, flow, fields)?; }
            Ok(())
        }
        ExprKind::Spread(item) => ctor_init_expr(item, flow, fields),
        ExprKind::Call(_, args) | ExprKind::New(_, args) | ExprKind::Array(args) => {
            for arg in args { ctor_init_expr(arg, flow, fields)?; }
            Ok(())
        }
        ExprKind::Lambda { body, .. } => {
            // No constructor state can escape into closures: the companion
            // shared self-ownership admission rejects those captures. Here
            // check reads conservatively without granting a write afterward.
            let mut nested = flow.clone();
            match body {
                LambdaBody::Expression(e) => ctor_init_expr(e, &nested, fields),
                LambdaBody::Statement(s) =>
                    ctor_init_stmts(std::slice::from_ref(s.as_ref()),
                        &mut nested, fields, true).map(|_| ()),
                LambdaBody::Block(stmts) =>
                    ctor_init_stmts(stmts, &mut nested, fields, true).map(|_| ()),
            }
        }
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) |
        ExprKind::Str(_) | ExprKind::Var(_) | ExprKind::SelfRef |
        ExprKind::StateRead(_) | ExprKind::Spawn(..) => Ok(()),
    }
}

fn ctor_require_initialized(flow: &ConstructorInitFlow, fields: &[FieldInfo], pos: Pos) -> R<()> {
    for field in fields {
        if field.deferred && !flow.definite.contains(&field.name) {
            return Err(Diagnostic::new(pos, "E_INIT",
                format!("constructor may complete without initializing field '{}'", field.name)));
        }
    }
    Ok(())
}

/// Returns true if execution can still reach the next statement normally.
/// Exceptional paths need no successful object publication. The analysis
/// never relies on Wasm's zero-initialized allocation as a semantic default.
fn ctor_init_stmts(
    body: &[Stmt], flow: &mut ConstructorInitFlow,
    fields: &[FieldInfo], ambiguous: bool,
) -> R<bool> {
    for stmt in body {
        let live = match stmt {
            Stmt::Bind { init, .. } => {
                ctor_init_expr(init, flow, fields)?; true
            }
            Stmt::Assign { value, .. } => {
                ctor_init_expr(value, flow, fields)?; true
            }
            Stmt::FieldAssign { target, field, value, pos, .. } => {
                if !matches!(target.kind, ExprKind::SelfRef) {
                    ctor_init_expr(target, flow, fields)?;
                }
                // Evaluate the RHS *before* assignment. self.f = self.f
                // cannot manufacture initialization out of a prior read.
                ctor_init_expr(value, flow, fields)?;
                if let Some(f) = fields.iter().find(|f| f.deferred && f.name == *field)
                    .filter(|_| matches!(target.kind, ExprKind::SelfRef)) {
                    // A 'let' field may be assigned again, so only the other
                    // bindings need a proof of exactly one write. A write in
                    // an ambiguous region counts inside that region only:
                    // every caller discards the flow it passed in there.
                    if f.assign_once() {
                        if ambiguous {
                            return Err(Diagnostic::new(*pos, "E_INIT_FLOW",
                                "first write to a field that is not 'let' inside a loop, deferred callback, match or exceptional region is not yet proven exactly once"));
                        }
                        if flow.possible.contains(field) {
                            return Err(Diagnostic::new(*pos, "E_INIT_ONCE",
                                format!("field '{field}' might be initialized more than once")));
                        }
                    }
                    flow.possible.insert(field.clone());
                    flow.definite.insert(field.clone());
                }
                true
            }
            Stmt::Expr(e) | Stmt::Yield(e, _) | Stmt::YieldFrom(e, _) => {
                ctor_init_expr(e, flow, fields)?; true
            }
            Stmt::Return(expr, pos) => {
                if let Some(e) = expr { ctor_init_expr(e, flow, fields)?; }
                ctor_require_initialized(flow, fields, *pos)?;
                false
            }
            Stmt::Throw(e, _) | Stmt::Raise(e, _) => {
                ctor_init_expr(e, flow, fields)?; false
            }
            Stmt::Break(_) | Stmt::Continue(_) => false,
            Stmt::Block(stmts) | Stmt::StateWrite { body: stmts, .. } =>
                ctor_init_stmts(stmts, flow, fields, ambiguous)?,
            Stmt::If { arms, otherwise, .. } => {
                // Condition effects do not initialize fields. Merge all
                // normal exits: intersection for definite, union for possible.
                let before = flow.clone();
                let mut survivors = Vec::new();
                for (condition, arm) in arms {
                    ctor_init_expr(condition, &before, fields)?;
                    let mut branch = before.clone();
                    if ctor_init_stmts(arm, &mut branch, fields, ambiguous)? {
                        survivors.push(branch);
                    }
                }
                if let Some(other) = otherwise {
                    let mut branch = before.clone();
                    if ctor_init_stmts(other, &mut branch, fields, ambiguous)? {
                        survivors.push(branch);
                    }
                } else {
                    survivors.push(before);
                }
                if survivors.is_empty() {
                    false
                } else {
                    let mut merged = survivors[0].clone();
                    for branch in survivors.iter().skip(1) {
                        merged.join(branch);
                    }
                    *flow = merged;
                    true
                }
            }
            Stmt::While { cond, body, .. } => {
                ctor_init_expr(cond, flow, fields)?;
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                true
            }
            Stmt::Loop { body, .. } => {
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                true
            }
            Stmt::For { init, cond, update, body, .. } => {
                if let Some(init) = init {
                    if !ctor_init_stmts(std::slice::from_ref(init.as_ref()),
                        flow, fields, ambiguous)? { return Ok(false); }
                }
                if let Some(cond) = cond { ctor_init_expr(cond, flow, fields)?; }
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                if let Some(update) = update {
                    // 'continue' reaches the update without the rest of the body.
                    let mut nested = flow.clone();
                    ctor_init_stmts(std::slice::from_ref(update.as_ref()),
                        &mut nested, fields, true)?;
                }
                true
            }
            Stmt::ForIn { source, body, .. } => {
                ctor_init_expr(source, flow, fields)?;
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                true
            }
            Stmt::UsingTelemetry { body, .. } => {
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                true
            }
            Stmt::Try { body, catch, finally, .. } => {
                // Exception edges / cleanup order are not yet part of the
                // constructor CFG. Inspect all reads, but no assignment in
                // these ambiguous regions counts after them.
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                if let Some((_, handler)) = catch {
                    let mut nested = flow.clone();
                    ctor_init_stmts(handler, &mut nested, fields, true)?;
                }
                if let Some(cleanup) = finally {
                    let mut nested = flow.clone();
                    ctor_init_stmts(cleanup, &mut nested, fields, true)?;
                }
                true
            }
            Stmt::Defer { args, body, .. } | Stmt::Recover { args, body, .. } => {
                for arg in args { ctor_init_expr(arg, flow, fields)?; }
                let mut nested = flow.clone();
                ctor_init_stmts(body, &mut nested, fields, true)?;
                true
            }
            Stmt::Match { subject, arms, .. } => {
                ctor_init_expr(subject, flow, fields)?;
                for arm in arms {
                    if let Some(guard) = &arm.guard { ctor_init_expr(guard, flow, fields)?; }
                    let mut nested = flow.clone();
                    ctor_init_stmts(&arm.body, &mut nested, fields, true)?;
                }
                true
            }
        };
        if !live { return Ok(false); }
    }
    Ok(true)
}

fn constructor_definite_init(body: &[Stmt], fields: &[FieldInfo], pos: Pos) -> R<()> {
    let initial: BTreeSet<String> = fields.iter()
        .filter(|f| !f.deferred).map(|f| f.name.clone()).collect();
    let mut flow = ConstructorInitFlow {
        definite: initial.clone(),
        possible: initial,
    };
    if ctor_init_stmts(body, &mut flow, fields, false)? {
        ctor_require_initialized(&flow, fields, pos)?;
    }
    Ok(())
}

/// A constructor receiver is a temporary initialization capability, not a
/// publishable reference. This admission pass operates on the *parsed AST*,
/// so both inline and out-of-line constructors have exactly the same rule.
/// Only direct field projection/assignment is allowed before publication.
/// Nested callbacks/closures cannot capture even a direct field projection.
fn constructor_self_expr(e: &Expr, captured: bool) -> R<()> {
    let denied = || Diagnostic::new(e.pos, "E_OWNERSHIP",
        "under-construction self cannot escape, be captured or dispatch methods");
    match &e.kind {
        ExprKind::Sequence(..) => Err(Diagnostic::new(e.pos, "E_UNSUPPORTED",
            "sequence expressions in constructors require initialization flow analysis")),
        ExprKind::Await(_) | ExprKind::Task { .. } | ExprKind::SpawnTask { .. } | ExprKind::SuspLambda { .. } => Err(denied()),
        ExprKind::Duration(_) => Ok(()),
        ExprKind::SelfRef => Err(denied()),
        ExprKind::Member(base, _) if matches!(base.kind, ExprKind::SelfRef) => {
            if captured { Err(denied()) } else { Ok(()) }
        }
        ExprKind::Member(base, _) => constructor_self_expr(base, captured),
        ExprKind::MethodCall(base, _, args) => {
            // An arbitrary method can publish its receiver, even if it
            // returns an innocent scalar. Never dispatch on construction self.
            constructor_self_expr(base, true)?;
            for arg in args { constructor_self_expr(arg, captured)?; }
            Ok(())
        }
        ExprKind::Unary(_, inner) | ExprKind::Trap(inner)
        | ExprKind::Ownership(_, _, inner) | ExprKind::Propagate(inner)
        | ExprKind::Ascribe(inner, _, _) =>
            constructor_self_expr(inner, captured),
        ExprKind::Binary(_, left, right) => {
            constructor_self_expr(left, captured)?;
            constructor_self_expr(right, captured)
        }
        ExprKind::Ternary(cond, yes, no) => {
            constructor_self_expr(cond, captured)?;
            constructor_self_expr(yes, captured)?;
            constructor_self_expr(no, captured)
        }
        ExprKind::Index(base, index) => {
            constructor_self_expr(base, captured)?;
            constructor_self_expr(index, captured)
        }
        ExprKind::Slice { base, start, end, step } => {
            constructor_self_expr(base, captured)?;
            for e in [start, end, step].into_iter().flatten() { constructor_self_expr(e, captured)?; }
            Ok(())
        }
        ExprKind::Spread(item) => constructor_self_expr(item, captured),
        ExprKind::Call(_, args) | ExprKind::New(_, args) | ExprKind::Array(args) => {
            for arg in args { constructor_self_expr(arg, captured)?; }
            Ok(())
        }
        ExprKind::Lambda { body, .. } => match body {
            LambdaBody::Expression(expr) => constructor_self_expr(expr, true),
            LambdaBody::Statement(stmt) =>
                constructor_self_stmts(std::slice::from_ref(stmt.as_ref()), true),
            LambdaBody::Block(stmts) => constructor_self_stmts(stmts, true),
        },
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_)
        | ExprKind::Str(_) | ExprKind::Var(_) | ExprKind::StateRead(_)
        | ExprKind::Spawn(..) => Ok(()),
    }
}

fn constructor_self_stmts(body: &[Stmt], captured: bool) -> R<()> {
    for stmt in body {
        match stmt {
            Stmt::Bind { init, .. } => constructor_self_expr(init, captured)?,
            Stmt::Assign { value, .. } => constructor_self_expr(value, captured)?,
            Stmt::FieldAssign { target, value, .. } => {
                if !matches!(target.kind, ExprKind::SelfRef) || captured {
                    constructor_self_expr(target, captured)?;
                }
                constructor_self_expr(value, captured)?;
            }
            Stmt::Expr(expr) | Stmt::Throw(expr, _) | Stmt::Raise(expr, _)
            | Stmt::Yield(expr, _) | Stmt::YieldFrom(expr, _) =>
                constructor_self_expr(expr, captured)?,
            Stmt::Return(Some(expr), _) => constructor_self_expr(expr, captured)?,
            Stmt::Return(None, _) | Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::StateWrite { body, .. } | Stmt::Loop { body, .. }
            | Stmt::UsingTelemetry { body, .. }
            | Stmt::Block(body) => constructor_self_stmts(body, captured)?,
            Stmt::Try { body, catch, finally, .. } => {
                constructor_self_stmts(body, captured)?;
                if let Some((_, handler)) = catch {
                    constructor_self_stmts(handler, captured)?;
                }
                if let Some(cleanup) = finally {
                    constructor_self_stmts(cleanup, captured)?;
                }
            }
            Stmt::Defer { args, body, .. } | Stmt::Recover { args, body, .. } => {
                for arg in args { constructor_self_expr(arg, captured)?; }
                constructor_self_stmts(body, true)?;
            }
            Stmt::If { arms, otherwise, .. } => {
                for (cond, body) in arms {
                    constructor_self_expr(cond, captured)?;
                    constructor_self_stmts(body, captured)?;
                }
                if let Some(other) = otherwise {
                    constructor_self_stmts(other, captured)?;
                }
            }
            Stmt::While { cond, body, .. } => {
                constructor_self_expr(cond, captured)?;
                constructor_self_stmts(body, captured)?;
            }
            Stmt::For { init, cond, update, body, .. } => {
                if let Some(initializer) = init {
                    constructor_self_stmts(std::slice::from_ref(initializer.as_ref()), captured)?;
                }
                if let Some(cond) = cond { constructor_self_expr(cond, captured)?; }
                if let Some(update) = update {
                    constructor_self_stmts(std::slice::from_ref(update.as_ref()), captured)?;
                }
                constructor_self_stmts(body, captured)?;
            }
            Stmt::ForIn { source, body, .. } => {
                constructor_self_expr(source, captured)?;
                constructor_self_stmts(body, captured)?;
            }
            Stmt::Match { subject, arms, .. } => {
                constructor_self_expr(subject, captured)?;
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        constructor_self_expr(guard, captured)?;
                    }
                    constructor_self_stmts(&arm.body, captured)?;
                }
            }
        }
    }
    Ok(())
}

/// Verified callable signature and its source body. Grouping this
/// context avoids long positional argument lists where receiver/return
/// authority could accidentally be swapped between checker call sites.
/// Every body that declares a class parameter, and the index of every body whose
/// result has no other owner.
fn marked_bodies<'a>(p: &'a Program, g: &Globals) -> R<(Vec<receives::MarkedBody<'a>>, BTreeSet<u32>)> {
    use receives::{marker, rebinds, MarkedBody};
    let mut out = Vec::new();
    let mut gives_owner = BTreeSet::new();
    let mut add = |params: &'a [Param], types: &[Type], receiver: Option<(Type, bool)>, rest: MarkedBody<'a>| {
        let markers: Vec<_> = params.iter().zip(types).map(|(q, t)| marker(q, *t)).collect();
        let plain: Vec<_> = params.iter().zip(types).map(|(q, t)| receives::plain(g, q, *t, rest.suspends)).collect();
        if matches!(rest.ret, Type::Class(_)) && !rest.suspends
            && fresh_returns::gives_owner(rest.body, params, &markers) {
            gives_owner.insert(rest.index);
        }
        if markers.iter().all(Option::is_none) && !plain.contains(&true) { return; }
        let named = receiver.iter().map(|&(ty, mutable)| ("self", ty, mutable))
            .chain(params.iter().zip(types).map(|(q, t)| (q.name.as_str(), *t, rebinds(q, *t)))).collect();
        out.push(MarkedBody { named, markers, plain, ..rest });
    };
    let body = |owner, index, ret, body: &'a [Stmt], label: String, pos| MarkedBody {
        owner, index, ret, body, label, pos, alias: None, suspends: false, named: Vec::new(), markers: Vec::new(), plain: Vec::new(),
    };
    for (i, f) in p.funcs.iter().enumerate() {
        // Overloaded and omittable families admit no class parameter.
        let Some((index, types, ret)) = g.sigs.get(&(f.name.clone(), f.params.len())) else { continue };
        if *index != i as u32 { continue; }
        if f.is_generator && f.params.iter().zip(types).any(|(q, t)| marker(q, *t).is_some()) {
            return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED",
                "a generator cannot declare mut or rebind class parameters"));
        }
        if f.is_generator { continue; }
        add(&f.params, types, None, MarkedBody { suspends: f.is_suspending,
            ..body(Owner::TopLevel, *index, *ret, &f.body, f.name.clone(), f.pos) });
    }
    for (ci, c) in p.classes.iter().enumerate() {
        let (info, c_index) = (&g.classes[ci], ci as u32);
        let me = Type::Class(c_index);
        if let (Some(k), Some(index)) = (&c.ctor, info.ctor_idx) {
            let owner = Owner::Class { c: c_index, ctor: true, is_static: false };
            add(&k.params, &info.ctor_params, Some((me, false)), MarkedBody { alias: Some(info.new_idx),
                ..body(owner, index, Type::Void, &k.body, "constructor".into(), k.pos) });
        }
        for (m, mi) in c.methods.iter().zip(&info.methods) {
            let owner = Owner::Class { c: c_index, ctor: false, is_static: m.is_static };
            add(&m.params, &mi.params, (!m.is_static).then_some((me, mi.mutable_receiver)),
                body(owner, mi.idx, mi.ret, &m.body, format!("{}.{}", c.name, m.name), m.pos));
        }
    }
    Ok((out, gives_owner))
}

/// Extension rules D1, D4 and I4 that need the resolved receiver type.
fn check_extension_members(p: &Program, g: &Globals) -> R<()> {
    use crate::extension_methods::method_name;
    let receiver = |f: &Func| g.sigs.get(&(f.name.clone(), f.params.len()))
        .and_then(|(_, types, _)| types.first().copied());
    let declared = p.funcs.iter().filter_map(|f| Some((f, method_name(&f.name)?, f.pos)));
    let imported = p.extension_imports.iter().filter_map(|import| {
        let f = p.funcs.iter().find(|f| f.name == import.symbol)?;
        Some((f, method_name(&import.name)?, import.pos))
    });
    for (f, name, pos) in declared.chain(imported) {
        match receiver(f) {
            Some(Type::Int | Type::Bool | Type::Str) => {}
            Some(Type::Class(c)) => {
                let class = &g.classes[c as usize];
                if class.state_container {
                    return Err(Diagnostic::new(pos, "E_EXTENSION_RECEIVER",
                        format!("state '{}' cannot be an extension receiver", class.name)));
                }
                if accessible_member(class, name, false) {
                    return Err(Diagnostic::new(pos, "E_EXTENSION_SHADOWS_MEMBER",
                        format!("'{}' already has a member named '{name}'", class.name)));
                }
            }
            _ => return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "extension methods currently support only int, bool, string and imported class or struct receivers")),
        }
    }
    Ok(())
}

fn accessible_member(class: &ClassInfo, name: &str, inside: bool) -> bool {
    class.fields.iter().any(|f| f.name == name && (inside || f.visibility != FieldVisibility::Private))
        || class.methods.iter().any(|m| m.name == name && (inside || m.public))
}

struct BodyCheckInput<'a> {
    owner: Owner,
    /// Function index of the checked body in `TProgram::funcs`.
    index: u32,
    named: &'a [(&'a str, Type, bool)],
    mail: Option<(&'a str, Type)>,
    ret: Type,
    body: &'a [Stmt],
    label: &'a str,
    pos: Pos,
}

fn body_check(
    g: &Globals,
    input: BodyCheckInput<'_>,
    imports: &mut Vec<Import>,
    data: &mut Vec<u8>,
) -> R<(Vec<TStmt>, Vec<Type>)> {
    body_check_with_return_origin(g, input, imports, data, &mut None)
}

fn body_check_with_return_origin(
    g: &Globals,
    input: BodyCheckInput<'_>,
    imports: &mut Vec<Import>,
    data: &mut Vec<u8>,
    return_origin: &mut Option<Pos>,
) -> R<(Vec<TStmt>, Vec<Type>)> {
    *return_origin = None;
    let BodyCheckInput { owner, index, named, mail, ret, body, label, pos } = input;
    // This is shared by inline class constructors and out-of-line headers
    // after they are lowered to the same production ClassDecl AST.
    if matches!(owner, Owner::Class { ctor: true, .. }) {
        constructor_self_stmts(body, false)?;
    }
    let mut cx = FnCx::new(g, owner, ret, imports, data);
    cx.declared_pure = g.pure_indices.calls.contains(&index);
    cx.nparams = named.len() as u32;
    let home = match owner {
        Owner::TopLevel => label,
        Owner::Class { c, ctor: false, .. } => g.consts.method_home(&g.classes[c as usize].name, pos),
        Owner::Class { c, .. } => &g.classes[c as usize].name,
        Owner::Actor { a } => &g.actors[a as usize].name,
        Owner::FieldInit { .. } => "",
    };
    cx.extension_scope = crate::import_link::file_scope(home);
    cx.const_scope = crate::file_constants::Scope::of(home);
    cx.suspending = match owner {
        Owner::TopLevel => g.suspending.contains(&(label.to_string(), named.len())),
        Owner::Actor { a } => mail.is_some() && g.actors[a as usize].receive_suspends,
        _ => false,
    };
    if let Some((mail_name, payload)) = mail {
        cx.scopes[0].push(Local {
            name: mail_name.to_string(),
            slot: 0,
            ty: Type::Int,
            permissions: BindingPermissions::legacy(false),
            mail: Some(payload),
        });
    } else {
        for (i, (n, t, m)) in named.iter().enumerate() {
            cx.scopes[0].push(Local {
                name: n.to_string(),
                slot: i as u32,
                ty: *t,
                permissions: if i == 0 && matches!(owner, Owner::Class { ctor: false, is_static: false, .. }) {
                    BindingPermissions::receiver(*m)
                } else {
                    BindingPermissions::legacy(*m)
                },
                mail: None,
            });
        }
    }
    // Opt-in L3 conformance export (borrow_export): top-level fnc only.
    let traced = !g.probing && crate::borrow_export::enabled() && matches!(owner, Owner::TopLevel) && mail.is_none();
    if traced {
        let mut trace = crate::borrow_export::FnTrace::new();
        for (i, (_, t, _)) in named.iter().enumerate() {
            match receives::lent(g, index, i) {
                Some(writes) => trace.lent_parameter(i as u32, writes, pos),
                None => trace.init(i as u32, is_copy_scalar(*t), pos),
            }
        }
        cx.trace = Some(trace);
    }
    // The constructor of a pair is not source, so reports leave it out.
    let source = !matches!(owner, Owner::Class { c, .. } if pairs::is_pair(g, Type::Class(c)).is_some());
    let indexed = !g.probing && source && crate::index_export::enabled();
    if indexed {
        let mut ix = crate::index_export::FnIx::new();
        for l in &cx.scopes[0] {
            let role = if l.mail.is_some() { "mail" } else if l.name == "self" { "self" } else { "param" };
            ix.bind(l.slot, &l.name, g.tn(l.ty), l.permissions.can_rebind(), role, pos);
        }
        cx.ix = Some(ix);
    }
    if !g.probing && crate::loan_binding_census::enabled() && matches!(owner, Owner::TopLevel) && label=="main" && named.is_empty() {
        cx.loan_census=Some(crate::loan_binding_census::Record{function:index,bindings:vec![],source_issues:vec![],valid:body.iter().all(|s|matches!(s,Stmt::Bind{..}|Stmt::Assign{..}|Stmt::FieldAssign{..}|Stmt::Expr(_)|Stmt::Return(..)))});
    }
    if !g.probing && source && crate::coverage_export::enabled() {
        let qname = match owner {
            Owner::Class { c, ctor: true, .. } => format!("{}.constructor", g.classes[c as usize].name),
            _ => label.to_string(),
        };
        let arity = if mail.is_some() { 1 } else {
            named.iter().filter(|(n, _, _)| !n.starts_with('\0') && !n.starts_with('$') && *n != "self").count()
        };
        cx.cov_fn = Some((index, format!("{qname}/{arity}")));
    }
    cx.bind_marked_params(index);
    let entry_hit = cx.cov_hit("function", "", pos);
    cx.scopes.push(Vec::new());
    let checked = cx.stmts(body);
    if let (Some(p), Err(d)) = (cx.project_return_mismatch, &checked) {
        if d.code == "E_TYPE" && d.pos == p { *return_origin = Some(p); }
    }
    let checked = checked.map(|mut t| { if let Some(h) = entry_hit { t.insert(0, h); } t });
    let unwind = cx.unwind;
    let checked = checked.and_then(|mut tbody| {
        if let Some((ret, saved, msg, kind, pending)) = unwind {
            tbody.insert(0, TStmt::UnwindFrame { ret, saved, msg, kind, pending });
        }
        if ret != Type::Void && !returns(&tbody) {
            let what = if matches!(owner, Owner::TopLevel) { "fnc" } else { "method" };
            return Err(Diagnostic::new(
                pos,
                "E_RETURN",
                format!("non-void {what} '{label}' must explicitly return on every path"),
            ));
        }
        Ok(tbody)
    }).and_then(|tbody| receives::decided(g, index, pos).map(|()| tbody));
    if !g.probing { crate::borrow_export::record(
        label,
        cx.trace.take(),
        "class, actor and constructor bodies are outside structured-cfg-v1",
        checked.as_ref().err(),
        pos,
    ); }
    if indexed {
        let qname = match owner {
            Owner::Class { c, ctor: true, .. } => format!("{}.constructor", g.classes[c as usize].name),
            _ => label.to_string(),
        };
        let owner_s = match owner {
            Owner::TopLevel => "top".to_string(),
            Owner::Class { c, .. } => format!("class:{}", g.classes[c as usize].name),
            Owner::Actor { a } => format!("actor:{}", g.actors[a as usize].name),
            Owner::FieldInit { .. } => "field-init".to_string(),
        };
        let arity = if mail.is_some() { 1 } else { named.iter().filter(|(n, _, _)| !n.starts_with('\0') && !n.starts_with('$') && *n != "self").count() as u32 };
        crate::index_export::record(crate::index_export::FnRecord {
            index, qname, arity, owner: owner_s, pos, ret: g.tn(ret),
            suspends: cx.suspending, rejected: None,
            ix: cx.ix.take().unwrap_or_default(),
        }, checked.as_ref().err());
    }
    let tbody = checked?;
    if let Some((index, body)) = cx.cov_fn.as_ref() {
        crate::coverage_export::finish_body(*index, body, cx.cov_next_event);
    }
    if let Some(mut r)=cx.loan_census.take(){
        let expected:Vec<(usize,bool)>=body.iter().enumerate().filter_map(|(i,s)|match s{
            Stmt::Bind{init,..}=>match &init.kind{
                ExprKind::Ownership(OwnershipOp::Borrow,mutable,_)=>Some((i,*mutable)),
                _=>None,
            },
            _=>None,
        }).collect();
        r.source_issues=expected;
        crate::loan_binding_census::record(r);
    }
    Ok((tbody, cx.locals))
}

/// Definite-return analysis matching the Java reference: an `if` returns
/// only with an `else` whose every arm returns; an unconditional `loop`
/// without a `break` never falls through; `while true` is not special.
fn returns(body: &[TStmt]) -> bool {
    body.iter().any(|s| match s {
        TStmt::Return(_) | TStmt::Throw(_) | TStmt::Unreachable | TStmt::Panic(_) => true,
        TStmt::Raise(_) | TStmt::RecoverNext => true,
        TStmt::Try { body, catch, finally, .. } =>
            finally.as_ref().is_some_and(|f| returns(f))
                || (returns(body) && catch.as_ref().is_none_or(|c| returns(c))),
        TStmt::If(arms, Some(other)) => arms.iter().all(|(_, b)| returns(b)) && returns(other),
        TStmt::Loop { cond, body, .. } =>
            (cond.is_none() || cond.as_ref().is_some_and(|c|
                matches!(&c.e, TExpr::Bool(true)) && returns(body))) && !breaks(body),
        TStmt::Block(b) | TStmt::StateCriticalWrite(b) => returns(b),
        _ => false,
    })
}

/// Control never reaches the statement after `body`: it returns, or it jumps to
/// another point of the loop around it. `break` and `continue` cannot cross a
/// `try`, so no handler or `finally` block runs in between.
fn leaves(body: &[TStmt]) -> bool {
    body.iter().any(|s| match s {
        TStmt::Break | TStmt::Continue => true,
        TStmt::If(arms, Some(other)) => arms.iter().all(|(_, b)| leaves(b)) && leaves(other),
        TStmt::Block(b) => leaves(b),
        _ => returns(std::slice::from_ref(s)),
    })
}

// Independently re-establish the parser's restricted critical-write profile.
// Do not trust source rewrites or public AST construction to preserve it.
// Bound traversal before ordinary recursive expression checking.
fn state_write_ast(body: &[Stmt], is_enum: &dyn Fn(&str) -> bool) -> bool {
    let mut budget = 65536usize;
    for stmt in body {
        let Stmt::FieldAssign { target, value, .. } = stmt else { return false; };
        if !matches!(&target.kind, ExprKind::SelfRef) { return false; }
        let mut todo = vec![(value, 0usize)];
        while let Some((e, depth)) = todo.pop() {
            if budget == 0 || depth > 256 { return false; }
            budget -= 1;
            match &e.kind {
                ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => {},
                ExprKind::Var(name) if name != "s" => {},
                ExprKind::Member(base, _) if matches!(&base.kind, ExprKind::SelfRef) => {},
                ExprKind::Member(base, field) if field == "value"
                    && matches!(&base.kind, ExprKind::Var(mail) if mail != "s") => {},
                // Building a variant reads nothing but its fields.
                ExprKind::Member(base, _) if matches!(&base.kind, ExprKind::Var(name) if is_enum(name)) => {},
                ExprKind::New(name, args) if crate::ast::variant_parts(name).is_some_and(|(owner, ..)|
                    is_enum(owner.split('#').next().unwrap_or(owner))) =>
                    todo.extend(args.iter().rev().map(|arg| (arg, depth + 1))),
                ExprKind::Unary(_, a) => todo.push((a.as_ref(), depth + 1)),
                ExprKind::Binary(_, a, b) => {
                    todo.push((b.as_ref(), depth + 1));
                    todo.push((a.as_ref(), depth + 1));
                }
                _ => return false,
            }
        }
    }
    true
}

// Only locally checked scalar expressions and exact-self state projections
// may survive lowering. A source-level variable is not itself proof that
// the lowered expression cannot access a global, call, or allocate.
fn state_write_ir(body: &[TStmt], receiver: Type) -> bool {
    let mut budget = 65536usize;
    for stmt in body {
        // Compiler-owned coverage counters are not protected or program state.
        if matches!(stmt, TStmt::GlobalSet(g, _) if crate::coverage_export::is_counter(*g)) { continue; }
        let TStmt::StateFieldWrite { obj, ty, value, .. } = stmt else { return false; };
        if obj.ty != receiver || !matches!(&obj.e, TExpr::Local(0))
            || !matches!(ty, Type::Int | Type::Bool) || value.ty != *ty {
            return false;
        }
        let mut todo = vec![(value, 0usize)];
        while let Some((e, depth)) = todo.pop() {
            if budget == 0 || depth > 256 || !matches!(e.ty, Type::Int | Type::Bool | Type::Float) {
                return false;
            }
            budget -= 1;
            match &e.e {
                TExpr::I64(_) if e.ty == Type::Int => {},
                TExpr::Bool(_) if e.ty == Type::Bool => {},
                TExpr::F64(_) if e.ty == Type::Float => {},
                TExpr::Local(slot) if *slot != 0 => {},
                TExpr::StateFieldRead { obj, .. }
                    if obj.ty == receiver && matches!(&obj.e, TExpr::Local(0))
                        && matches!(e.ty, Type::Int | Type::Bool) => {},
                TExpr::Neg(a) | TExpr::Not(a) | TExpr::FNeg(a) | TExpr::IntToFloat(a) =>
                    todo.push((a.as_ref(), depth + 1)),
                TExpr::Bin(_, a, b) => {
                    todo.push((b.as_ref(), depth + 1));
                    todo.push((a.as_ref(), depth + 1));
                }
                _ => return false,
            }
        }
    }
    true
}

/// The functions that `pure_expr` may call, and the classes of `Pair<V>`.
struct PureCalls { calls: BTreeSet<u32>, pairs: BTreeSet<u32> }

/// Exhaustive, allowlisted purity verification over the fully typed tree.
///
/// Unlike a denylist, these matches intentionally have NO wildcard arm:
/// extending either TExpr or TStmt requires explicitly reviewing the new
/// operation's effects before the Rust compiler can build. A benign-looking
/// wrapper must not hide an impure child expression or branch.
fn pure_expr(value: &TE, pure_indices: &PureCalls) -> bool {
    match &value.e {
        TExpr::I64(_) | TExpr::F64(_) | TExpr::Bool(_) |
        TExpr::StrConst(_, _) | TExpr::Local(_) | TExpr::EnumVal(_) => true,
        TExpr::RefinementCheck(a, _, _, _) | TExpr::IntToFloat(a) | TExpr::FNeg(a) |
        TExpr::Neg(a) | TExpr::Not(a) |
        TExpr::AdtIs { obj: a, .. } | TExpr::AdtPayload(a) | TExpr::DataField(a, _) =>
            pure_expr(a, pure_indices),
        TExpr::Bin(op, a, b) => {
            // Arithmetic, comparisons and eager boolean logic have no
            // observable external effects; newly added operators must be
            // reviewed explicitly, even if they reuse TExpr::Bin.
            let read_only = match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div |
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le |
                BinOp::Gt | BinOp::Ge | BinOp::And | BinOp::Or | BinOp::Xor |
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                BinOp::Shl | BinOp::LShr | BinOp::AShr => true,
            };
            read_only && pure_expr(a, pure_indices) && pure_expr(b, pure_indices)
        }
        TExpr::Builtin(op, a, b) => {
            // Fail closed when the builtin catalog adds a new operation.
            let read_only = match op {
                Builtin::And | Builtin::Or | Builtin::Xor
                | Builtin::IntRem | Builtin::IntMod | Builtin::IntDiv => true,
            };
            read_only && pure_expr(a, pure_indices) && pure_expr(b, pure_indices)
        }
        TExpr::Sequence(steps, tail) =>
            pure_stmts(steps, pure_indices) && pure_expr(tail, pure_indices),
        // The record never changes and its address cannot be seen, so building
        // one is like writing down a scalar.
        TExpr::DataNew { values, .. } => values.iter().all(|(_, value)| pure_expr(value, pure_indices)),
        TExpr::Ternary(c, a, b) =>
            pure_expr(c, pure_indices) &&
            pure_expr(a, pure_indices) && pure_expr(b, pure_indices),
        TExpr::Call(target, args) =>
            pure_indices.calls.contains(target) &&
            args.iter().all(|arg| pure_expr(arg, pure_indices)),
        TExpr::Str(op, a, b) => {
            // Exhaustive over string helpers too: a new helper may allocate
            // or mutate memory, so it cannot silently inherit purity.
            let read_only = match op {
                StrOp::Eq | StrOp::StartsWith | StrOp::EndsWith |
                StrOp::Contains | StrOp::Trim | StrOp::Cmp => true,
                StrOp::Concat => false,
            };
            read_only && pure_expr(a, pure_indices) &&
                b.as_ref().is_none_or(|b| pure_expr(b, pure_indices))
        },
        // The key and value of a pair never change. Other fields can.
        TExpr::FieldGet { obj, .. } =>
            matches!(obj.ty, Type::Class(c) if pure_indices.pairs.contains(&c)) && pure_expr(obj, pure_indices),
        // Disallowed effects include heap mutation/allocations, object/actor
        // state reads, I/O, actor operations, guest exception handling and
        // propagation. Keep these explicit when evolving the language.
        TExpr::Print { .. } | TExpr::PrintStr { .. } |
        TExpr::PrintStrVal { .. } | TExpr::PrintObj { .. } |
        TExpr::StateFieldRead { .. } | TExpr::GlobalGet(_) |
        TExpr::CollectionLoad { .. } | TExpr::CollectionAlloc(_) | TExpr::LayoutCell { .. } |
        TExpr::ArrayCell { .. } | TExpr::ArrayStorage { .. } |
        TExpr::Alloc(_) | TExpr::Spawn(_) | TExpr::RemoteActor(_) | TExpr::Send { .. } |
        TExpr::AdtNew { .. } | TExpr::Trap { .. } |
        TExpr::ErrorNew { .. } | TExpr::ErrorHandle(_) | TExpr::ErrorMessage(_) |
        TExpr::ErrorSameIdentity(_, _) |
        TExpr::AdtPropagate { .. } | TExpr::AdtExpect { .. } |
        TExpr::TraceSpanBegin { .. } | TExpr::TraceSpanEnd { .. } => false,
    }
}

fn pure_stmts(body: &[TStmt], pure_indices: &PureCalls) -> bool {
    body.iter().all(|stmt| match stmt {
        TStmt::Set(_, value) | TStmt::Expr(value) =>
            pure_expr(value, pure_indices),
        TStmt::Return(value) =>
            value.as_ref().is_none_or(|value| pure_expr(value, pure_indices)),
        TStmt::If(arms, otherwise) =>
            arms.iter().all(|(cond, block)|
                pure_expr(cond, pure_indices) && pure_stmts(block, pure_indices)) &&
            otherwise.as_ref().is_none_or(|block| pure_stmts(block, pure_indices)),
        TStmt::Loop { cond, body, update } =>
            cond.as_ref().is_none_or(|cond| pure_expr(cond, pure_indices)) &&
            pure_stmts(body, pure_indices) && pure_stmts(update, pure_indices),
        TStmt::Block(body) => pure_stmts(body, pure_indices),
        TStmt::Break | TStmt::Continue | TStmt::Unreachable => true,
        TStmt::Panic(_) => false,
        // Compiler-owned coverage counters are not observable program state.
        TStmt::GlobalSet(g, _) if crate::coverage_export::is_counter(*g) => true,
        TStmt::CollectionStore { .. } | TStmt::FieldSet { .. } | TStmt::StateFieldWrite { .. } |
        TStmt::StateCriticalWrite(_) | TStmt::StateRegister(_) |
        TStmt::GlobalSet(_, _) |
        TStmt::Throw(_) | TStmt::ForIn { .. } => false,
        TStmt::Raise(_) | TStmt::UnwindFrame { .. } | TStmt::Try { .. } |
        TStmt::Defer { .. } | TStmt::Recover { .. } | TStmt::RecoverNext => false,
        TStmt::Suspend { .. } => false,
    })
}

/// Typed operands evaluated by a suspension, in evaluation order.
pub(crate) fn suspend_operands(op: &TSuspend) -> Vec<&TE> {
    match op {
        TSuspend::Call { args, .. } | TSuspend::Spawn { args, .. } => args.iter().collect(),
        TSuspend::Await(v) | TSuspend::Sleep(v) => vec![v],
    }
}

/// Whether any expression node in `body` satisfies `f`.
pub(crate) fn any_in_stmts(body: &[TStmt], f: &dyn Fn(&TE) -> bool) -> bool {
    body.iter().any(|s| match s {
        TStmt::Suspend { op, .. } => suspend_operands(op).into_iter().any(|e| any_in(e, f)),
        TStmt::Set(_, e) | TStmt::GlobalSet(_, e) | TStmt::Expr(e) |
        TStmt::StateRegister(e) | TStmt::Return(Some(e)) => any_in(e, f),
        TStmt::FieldSet { obj, value, .. } | TStmt::StateFieldWrite { obj, value, .. } =>
            any_in(obj, f) || any_in(value, f),
        TStmt::CollectionStore { array, value, .. } =>
            any_in(array, f) || any_in(value, f),
        TStmt::If(arms, other) => {
            arms.iter().any(|(c, b)| any_in(c, f) || any_in_stmts(b, f)) || other.as_ref().is_some_and(|b| any_in_stmts(b, f))
        }
        TStmt::Loop { cond, body, update } => {
            cond.as_ref().is_some_and(|c| any_in(c, f)) || any_in_stmts(body, f) || any_in_stmts(update, f)
        }
        TStmt::ForIn { source, body, .. } => any_in(source, f) || any_in_stmts(body, f),
        TStmt::Throw(e) | TStmt::Raise(e) => any_in(e.as_expr(), f),
        TStmt::Try { body, catch, finally, .. } => any_in_stmts(body, f)
            || catch.as_ref().is_some_and(|b| any_in_stmts(b, f))
            || finally.as_ref().is_some_and(|b| any_in_stmts(b, f)),
        TStmt::Defer { args, body, .. } => args.iter().any(|(_, e)| any_in(e, f)) || any_in_stmts(body, f),
        TStmt::Recover { args, body, .. } => args.iter().any(|(_, e)| any_in(e, f)) || any_in_stmts(body, f),
        TStmt::UnwindFrame { .. } | TStmt::RecoverNext => false,
        TStmt::Block(b) | TStmt::StateCriticalWrite(b) => any_in_stmts(b, f),
        TStmt::Return(None) | TStmt::Break | TStmt::Continue | TStmt::Unreachable | TStmt::Panic(_) => false,
    })
}

pub(crate) fn any_in(e: &TE, f: &dyn Fn(&TE) -> bool) -> bool {
    if f(e) {
        return true;
    }
    match &e.e {
        TExpr::ErrorNew { message: value, .. } => any_in(value, f),
        TExpr::Trap { value, ok, err, .. } => any_in(value, f) || any_in(ok, f) || any_in(err, f),
        TExpr::RefinementCheck(a, _, _, _) | TExpr::Neg(a) | TExpr::Not(a) | TExpr::FNeg(a) | TExpr::IntToFloat(a) => any_in(a, f),
        TExpr::Bin(_, a, b) | TExpr::Builtin(_, a, b) => any_in(a, f) || any_in(b, f),
        TExpr::Sequence(s, e) => any_in_stmts(s, f) || any_in(e, f),
        TExpr::Ternary(c, a, b) => any_in(c, f) || any_in(a, f) || any_in(b, f),
        TExpr::Str(_, a, b) => any_in(a, f) || b.as_ref().is_some_and(|b| any_in(b, f)),
        TExpr::Call(_, args) => args.iter().any(|a| any_in(a, f)),
        TExpr::AdtNew { payload, .. } => payload.as_ref().is_some_and(|p| any_in(p, f)),
        TExpr::DataNew { values, .. } => values.iter().any(|(_, v)| any_in(v, f)),
        TExpr::AdtIs { obj, .. } | TExpr::AdtPayload(obj) | TExpr::DataField(obj, _) => any_in(obj, f),
        TExpr::AdtPropagate { source, .. } | TExpr::AdtExpect { source, .. } => any_in(source, f),
        TExpr::Print { value, .. } | TExpr::PrintStrVal { value, .. } => any_in(value, f),
        TExpr::FieldGet { obj, .. } | TExpr::StateFieldRead { obj, .. } |
        TExpr::PrintObj { obj, .. } => any_in(obj, f),
        TExpr::CollectionLoad { array, .. } => any_in(array, f),
        TExpr::LayoutCell { obj, store, .. } => any_in(obj, f) || store.as_ref().is_some_and(|v| any_in(v, f)),
        TExpr::ArrayCell { store, .. } => store.as_ref().is_some_and(|v| any_in(v, f)),
        TExpr::ArrayStorage { cells, .. } => any_in(cells, f),
        TExpr::Send { target, value } => any_in(target, f) || any_in(value, f),
        TExpr::I64(_) | TExpr::F64(_) | TExpr::Bool(_) | TExpr::StrConst(..) |
        TExpr::ErrorHandle(_) | TExpr::ErrorMessage(_) | TExpr::ErrorSameIdentity(..) |
        TExpr::Local(_) | TExpr::TraceSpanBegin { .. } | TExpr::TraceSpanEnd { .. } |
        TExpr::PrintStr { .. } | TExpr::EnumVal(_) | TExpr::CollectionAlloc(_) |
        TExpr::GlobalGet(_) | TExpr::Alloc(_) | TExpr::Spawn(_) | TExpr::RemoteActor(_) => false,
    }
}

/// An actual ordinary throw, including one nested in a conditional or loop.
fn guest_eh_in_stmts(body: &[TStmt]) -> bool {
    body.iter().any(|s| match s {
        TStmt::Throw(_) => true,
        TStmt::Raise(_) | TStmt::Try { .. } | TStmt::UnwindFrame { .. } => true,
        TStmt::If(arms, other) => arms.iter().any(|(_, b)| guest_eh_in_stmts(b))
            || other.as_ref().is_some_and(|b| guest_eh_in_stmts(b)),
        TStmt::Loop { body, update, .. } =>
            guest_eh_in_stmts(body) || guest_eh_in_stmts(update),
        TStmt::ForIn { body, .. } => guest_eh_in_stmts(body),
        TStmt::Block(b) | TStmt::StateCriticalWrite(b) => guest_eh_in_stmts(b),
        _ => false,
    })
}

fn uses_str(e: &TE) -> bool {
    e.ty == Type::Str
        || matches!(e.e, TExpr::Str(..) | TExpr::StrConst(..) | TExpr::PrintStrVal { .. })
        || matches!(&e.e, TExpr::PrintObj { pieces, .. } if pieces.iter().any(|p| matches!(p, PrintPiece::Field(_, Type::Str))))
}

fn uses_concat(e: &TE) -> bool {
    matches!(e.e, TExpr::Str(StrOp::Concat, ..))
}

/// Whether a loop body contains a `break` that targets this loop.
fn breaks(body: &[TStmt]) -> bool {
    body.iter().any(|s| match s {
        TStmt::Break => true,
        TStmt::If(arms, other) => arms.iter().any(|(_, b)| breaks(b)) || other.as_ref().is_some_and(|b| breaks(b)),
        TStmt::Block(b) | TStmt::StateCriticalWrite(b) => breaks(b),
        _ => false,
    })
}

impl<'a> FnCx<'a> {
    fn new(g: &'a Globals<'a>, owner: Owner, ret: Type, imports: &'a mut Vec<Import>, data: &'a mut Vec<u8>) -> Self {
        FnCx {
            g,
            owner,
            extension_scope: Some(String::new()),
            const_scope: crate::file_constants::Scope::File,
            ret,
            scopes: vec![Vec::new()],
            locals: Vec::new(),
            nparams: 0,
            loops: 0,
            loop_floors: Vec::new(),
            loop_edges: Vec::new(),
            throwing: Vec::new(),
            arm_loans: Vec::new(),
            loop_loans: Vec::new(),
            throw_loans: None,
            handler_scopes: 0,
            positive_divisor_params: BTreeSet::new(),
            moved: BTreeMap::new(),
            fresh_class_roots: BTreeSet::new(),
            borrowed_slots: BTreeSet::new(),
            mutable_field_aliases: BTreeSet::new(),
            projecting_owner: false,
            nll_fuel: NLL_WORK_BUDGET,
            shared_handles: BTreeSet::new(),
            loans: Default::default(),
            windows: BTreeMap::new(),
            call_loans: 0,
            read_only_params: BTreeSet::new(),
            const_scalars: BTreeMap::new(),
            const_pairs: BTreeSet::new(),
            state_write_scope: false,
            state_read_scope: false,
            imports,
            data,
            unwind: None,
            cleanup_depth: 0,
            expected_data: None,
            returned_variant: false,
            dead_division_arm: false,
            declared_pure: false,
            value_region: false,
            cleanup_io_shadow: [false; 3],
            telemetry_aliases: Vec::new(),
            recover_cursor: None,
            recover_error: None,
            catch_views: Vec::new(),
            trace: None,
            loan_census: None,
            ix: None,
            cov_fn: None,
            cov_next_statement: 0,
            cov_next_event: 0,
            guard_seq: 0,
            suspending: false,
            consuming_future: false,
            project_return_mismatch: None,
        }
    }

    /// Allocate the function's unwind slots once (top-level `fnc` only).
    ///
    /// Lifting this gate for actor methods (or the one for functions that
    /// actors call, `actor_stack_bound::call_effect`) must also implement atto-spec
    /// defer-recover-unwind-v1 "Panic cleanup scope": a panic inside an actor
    /// runs no `defer`/`finally`. Pinned by
    /// tests/actor-panic-skips-cleanup-guest.test.mjs.
    fn unwind_frame(&mut self, pos: Pos, what: &str) -> R<()> {
        if self.owner != Owner::TopLevel {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                format!("'{what}' in class and actor methods needs supervisor/cleanup integration")));
        }
        if self.cleanup_depth > 0 {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                format!("'{what}' inside a defer/recover body is not admitted: cleanup must not unwind")));
        }
        if self.unwind.is_none() {
            let ret = if self.ret == Type::Void { None } else { Some(self.temp(self.ret, pos)?) };
            let saved = self.temp(Type::Bool, pos)?;
            let msg = self.temp(Type::Error, pos)?;
            let kind = self.temp(Type::Bool, pos)?;
            let pending = self.temp(Type::Bool, pos)?;
            self.unwind = Some((ret, saved, msg, kind, pending));
        }
        Ok(())
    }

    /// defer/recover register only at the function's top-level scope, so
    /// the static LIFO order equals the dynamic registration order.
    fn top_registration(&self, pos: Pos, what: &str) -> R<()> {
        if self.scopes.len() != 2 || self.loops != 0 {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                format!("'{what}' is admitted only at the top level of a fnc body, not in a nested block or loop")));
        }
        Ok(())
    }

    /// Evaluate explicitly captured scalar/string arguments exactly once at
    /// registration. The resulting compiler-owned slots outlive the failed
    /// scope and are read by the deferred/recovery body on its owning task.
    fn cleanup_factory_args(&mut self, params: &[(String, Type, Pos)],
                            args: &[Expr], pos: Pos, kind: &str)
        -> R<CleanupCaptured>
    {
        if params.len() != args.len() {
            return Err(Diagnostic::new(pos, "E_ARITY", format!(
                "{kind} factory expects {} argument(s), found {}", params.len(), args.len())));
        }
        let mut sets = Vec::new();
        let mut bound = Vec::new();
        for ((name, ty, ppos), arg) in params.iter().zip(args) {
            let ty = self.resolve(*ty, *ppos)?;
            if !matches!(ty, Type::Int | Type::Bool | Type::Str | Type::Float) {
                return Err(Diagnostic::new(*ppos, "E_UNSUPPORTED_TYPE",
                    "cleanup factory parameters are restricted to scalar and string values"));
            }
            let v = self.consume_expected(arg, ty)?;
            if v.ty != ty {
                return Err(type_err(arg.pos, format!(
                    "{kind} factory argument has type {} but expected {}", self.tn(v.ty), self.tn(ty))));
            }
            let slot = self.temp(ty, *ppos)?;
            sets.push((slot, v));
            bound.push(Local { name: name.clone(), slot, ty, permissions: BindingPermissions::legacy(false), mail: None });
        }
        Ok((sets, bound))
    }

    /// Check a cleanup/recovery body in an isolated scope: it cannot see the
    /// enclosing locals (no by-reference capture lifetime is verified), only
    /// the explicit factory parameters in `bound`.
    fn isolated(&mut self, bound: Vec<Local>, cursor: Option<String>,
                error: Option<String>, body: &[Stmt]) -> R<Vec<TStmt>> {
        let outer_shadow = self.cleanup_io_shadow;
        self.cleanup_io_shadow = [outer_shadow[0] || self.lookup("stdio").is_some(), outer_shadow[1] || self.lookup("process").is_some(), outer_shadow[2] || self.lookup("Integer").is_some()];
        let scopes = std::mem::replace(&mut self.scopes, vec![bound, Vec::new()]);
        let loops = std::mem::replace(&mut self.loops, 0);
        let throwing = std::mem::take(&mut self.throwing);
        let shared_handles = std::mem::take(&mut self.shared_handles);
        let outer = self.ownership();
        self.set_ownership(Default::default());
        let prev_cursor = std::mem::replace(&mut self.recover_cursor, cursor);
        let prev_error = std::mem::replace(&mut self.recover_error, error);
        self.cleanup_depth += 1;
        let r = self.stmts(body);
        self.cleanup_depth -= 1;
        self.recover_cursor = prev_cursor;
        self.recover_error = prev_error;
        self.set_ownership(outer);
        self.shared_handles = shared_handles;
        self.throwing = throwing;
        self.loops = loops;
        self.scopes = scopes;
        self.cleanup_io_shadow = outer_shadow;
        r
    }

    /// Resolve only a live compiler-issued catch view or a checked immutable
    /// local owner. Ordinary expression lookup must not expose the identity.
    fn lexical_error_slot(&self, name: &str) -> Option<ErrorHandleSlot> {
        self.catch_views.iter().rev().find(|(binder, _)| binder == name)
            .map(|(_, slot)| *slot)
            .or_else(|| self.lookup(name)
                .filter(|l| l.ty == Type::Error && !l.permissions.can_rebind() && !self.moved.contains_key(&l.slot))
                .map(|l| ErrorHandleSlot(l.slot)))
    }

    fn reject_moved_error(&self, name: &str, pos: Pos) -> R<()> {
        if let Some(local) = self.lookup(name).filter(|l| l.ty == Type::Error) {
            if let Some(origin) = self.moved.get(&local.slot) {
                return Err(Diagnostic::new(pos, "E_MOVED", format!("use of moved Error '{name}'"))
                    .moved_value_access().with_checked_move_origin(*origin));
            }
        }
        Ok(())
    }

    /// Only the explicit local binding path may resolve the built-in Error
    /// annotation. All other source type positions remain fail-closed.
    fn error_local_annotation(&self, ty: Option<Type>) -> bool {
        match ty {
            Some(Type::Error) => true,
            Some(Type::Named(i)) => self.g.type_names.get(i as usize)
                .is_some_and(|(name, _)| name == "Error"),
            _ => false,
        }
    }

    /// Whether an ordinary throw may leave this body. A class constructor or
    /// method passes it to its caller, like a function does: objects need no
    /// cleanup here, and no actor turn can reach it: an actor cannot use a
    /// class, a function or a module member from outside itself, imported or
    /// not. Whoever lifts that has to decide first what a throw means in an
    /// actor turn; tests/cross_file_linking.rs pins it for imports.
    /// Protected state stays out as a precaution.
    fn may_throw(&self) -> bool {
        match self.owner {
            Owner::TopLevel => true,
            Owner::Class { c, .. } => !self.g.classes[c as usize].state_container,
            Owner::Actor { .. } | Owner::FieldInit { .. } => false,
        }
    }

    /// Lower a checked Error operand into a private immutable identity.
    /// Construction and lexical throw are admitted; general value transfer
    /// remains gated until deterministic lifetime management is available.
    fn guest_error_handle(&mut self, error: &Expr, what: &str, pos: Pos) -> R<CheckedErrorOperand> {
        let admitted = self.owner == Owner::TopLevel || what == "throw" && self.may_throw();
        if !admitted {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                format!("ordinary {what} is not supported in this body yet: it needs supervisor/cleanup integration")));
        }
        if self.cleanup_depth > 0 {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                format!("'{what}' inside a defer/recover body would replace the pending failure")));
        }
        // Do not admit arbitrary expression values, aliases or implicit
        // conversions. Raise of an existing identity remains gated.
        if matches!(what, "throw" | "Err") {
            if let ExprKind::Var(name) = &error.kind {
                self.reject_moved_error(name, error.pos)?;
                if let Some(slot) = self.lexical_error_slot(name) {
                    return Ok(CheckedErrorOperand(TE { e: TExpr::ErrorHandle(slot), ty: Type::Error }));
                }
            }
        }
        let args = match &error.kind {
            ExprKind::Call(name, args) | ExprKind::New(name, args) if name == "Error" => args,
            _ => return Err(type_err(error.pos,
                format!("{what} requires an Error subclass; this browser slice admits only {what} Error(message)"))),
        };
        if args.len() != 1 {
            return Err(Diagnostic::new(error.pos, "E_ARITY",
                "Error(message) requires exactly one string argument"));
        }
        if self.lookup("Error").is_some() || self.g.names.contains_key("Error")
            || self.g.class("Error").is_some() || self.g.enum_("Error").is_some()
            || self.g.actor("Error").is_some()
        {
            return Err(Diagnostic::new(error.pos, "E_RESERVED",
                "the guest Error constructor cannot be shadowed"));
        }
        let msg = self.value(&args[0])?;
        if msg.ty != Type::Str {
            return Err(type_err(args[0].pos, "Error(message) requires a string message"));
        }
        let message_tmp = self.temp(Type::Str, pos)?;
        let handle_tmp = ErrorHandleSlot(self.temp(Type::Error, pos)?);
        Ok(CheckedErrorOperand(TE {
            e: TExpr::ErrorNew { message: Box::new(msg), message_tmp, handle_tmp },
            ty: Type::Error,
        }))
    }

    fn tn(&self, t: Type) -> String {
        self.g.tn(t)
    }

    fn actor_name(&self) -> Option<&str> {
        match self.owner {
            Owner::Actor { a } => Some(&self.g.actors[a as usize].name),
            _ => None,
        }
    }

    fn lookup(&self, name: &str) -> Option<&Local> {
        self.scopes.iter().rev().flat_map(|s| s.iter().rev()).find(|l| l.name == name)
    }

    /// The value of the constant that `name` means here: a local hides it.
    fn constant(&self, name: &str, pos: Pos) -> Option<Expr> {
        if self.lookup(name).is_some() { return None; }
        self.g.consts.literal(&self.const_scope, name, pos)
    }

    /// `name` stands where only a local can, and is none.
    fn not_a_local(&self, name: &str, pos: Pos) -> Diagnostic {
        if self.constant(name, pos).is_some() {
            return Diagnostic::new(pos, "E_ASSIGN_CONST",
                format!("'{}' is a constant and never changes", crate::module_lower::written_name(name)));
        }
        Diagnostic::new(pos, "E_UNBOUND", format!("unknown name '{name}'"))
    }

    fn resolve(&self, t: Type, pos: Pos) -> R<Type> {
        let classes: Vec<String> = self.g.classes.iter().map(|c| c.name.clone()).collect();
        let actors: Vec<String> = self.g.actors.iter().map(|a| a.name.clone()).collect();
        let t = resolve(t, self.g.type_names, &classes, self.g.data, &actors)?;
        if let Some(a) = self.actor_name() {
            actor_type_ok(self.g, a, t, pos)?;
        }
        Ok(t)
    }

    fn declare(&mut self, name: &str, ty: Type, mutable: bool, pos: Pos) -> R<u32> {
        self.declare_local(name, ty, BindingPermissions::legacy(mutable), pos, false)
    }

    fn declare_local(&mut self, name: &str, ty: Type, permissions: BindingPermissions, pos: Pos,
                     allow_scalar_let_shadow: bool) -> R<u32> {
        let mutable = permissions.can_rebind();
        if self.catch_views.iter().any(|(binder, _)| binder == name) {
            return Err(Diagnostic::new(pos, "E_RESERVED", "caught Error view cannot be shadowed"));
        }
        if self.telemetry_aliases.iter().any(|alias| alias == name) {
            return Err(Diagnostic::new(pos, "E_TELEMETRY_ALIAS",
                format!("opaque span alias '{name}' cannot be shadowed")));
        }
        if let Some(previous) = self.scopes.last().unwrap().iter().rev().find(|l| l.name == name) {
            // A repeated ordinary scalar let gets a fresh lexical slot.
            // Keep parameters, capabilities, owned aggregates and live loans excluded.
            // A pair is two values that never change, so it follows the scalar rule.
            let repeatable = |ty: Type| matches!(ty, Type::Int | Type::Bool) || pairs::is_pair(self.g, ty).is_some();
            let can_shadow = allow_scalar_let_shadow && mutable && previous.permissions.can_rebind()
                && previous.slot >= self.nparams && previous.mail.is_none()
                && repeatable(ty) && repeatable(previous.ty)
                && !self.borrowed_slots.contains(&previous.slot)
                && !self.loans.values().any(|loan| loan.owner == previous.slot);
            if !can_shadow {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("duplicate binding '{name}'")));
            }
        }
        if name == "self" {
            return Err(Diagnostic::new(pos, "E_RESERVED", "'self' cannot be rebound"));
        }
        // An ErrorView and RecoveryCursor are compiler-issued capabilities, not
        // ordinary locals. Shadowing either binder would make an ordinary
        // expression such as err.message or cursor.next() resolve to the
        // wrong object and could counterfeit terminal recovery control flow.
        if self.cleanup_depth > 0 &&
            (self.recover_error.as_deref() == Some(name)
                || self.recover_cursor.as_deref() == Some(name))
        {
            return Err(Diagnostic::new(pos, "E_RESERVED",
                format!("recovery capability '{name}' cannot be shadowed")));
        }
        let slot = self.temp(ty, pos)?;
        self.scopes.last_mut().unwrap().push(Local {
            name: name.to_string(),
            slot,
            ty,
            permissions,
            mail: None,
        });
        if self.ix.is_some() {
            let tn = self.tn(ty);
            if let Some(ix) = self.ix.as_mut() { ix.bind(slot, name, tn, mutable, "local", pos); }
        }
        Ok(slot)
    }

    /// A fresh unnamed local.
    fn temp(&mut self, ty: Type, pos: Pos) -> R<u32> {
        if self.locals.len() >= MAX_LOCALS {
            return Err(Diagnostic::new(
                pos,
                "E_SOURCE_LIMIT",
                format!("more than {MAX_LOCALS} locals in one function"),
            ));
        }
        let slot = self.nparams + self.locals.len() as u32;
        self.locals.push(ty);
        Ok(slot)
    }

    fn pop_scope(&mut self) {
        if let Some(ended) = self.scopes.pop() {
            if self.trace.is_some() {
                // (slot, possibly moved): loop-local owners are released per
                // iteration, and a MAY-moved one cannot be released exactly.
                let locals: Vec<(u32, bool)> = ended.iter()
                    .map(|l| (l.slot, self.moved.contains_key(&l.slot)))
                    .collect();
                if let Some(tr) = self.trace.as_mut() {
                    tr.scope_ended(&locals, Pos::default());
                }
            }
            for l in &ended { self.loans.remove(&l.slot); }
            // A borrower from an outer scope cannot be read after its lender ends.
            self.loans.end_lenders(|owner| ended.iter().any(|l| l.slot == owner));
            for l in ended {
                self.shared_handles.remove(&l.slot);
                self.moved.remove(&l.slot);
                self.fresh_class_roots.remove(&l.slot);
                self.borrowed_slots.remove(&l.slot);
                self.mutable_field_aliases.remove(&l.slot);
                self.const_scalars.remove(&l.slot);
                self.const_pairs.remove(&l.slot);
            }
        }
    }

    fn scoped(&mut self, body: &[Stmt]) -> R<Vec<TStmt>> {
        self.scopes.push(Vec::new());
        let r = self.stmts(body);
        self.pop_scope();
        r
    }

    /// One arm of an `if`, or a loop body.
    fn arm(&mut self, body: &[Stmt], arm_loans: &[(u32, String)]) -> R<Vec<TStmt>> {
        self.scopes.push(Vec::new());
        let r = self.arm_stmts(body, arm_loans);
        self.pop_scope();
        r
    }

    /// The body of one `if` or `match` arm or of a loop, in a scope that the
    /// caller opened. Loans in `arm_loans` end inside it; the caller starts the
    /// next arm from its own state. When every path leaves by `return`, `break`
    /// or `throw`, the body also ends the loans that are not used where it leads.
    fn arm_stmts(&mut self, body: &[Stmt], arm_loans: &[(u32, String)]) -> R<Vec<TStmt>> {
        let all;
        let ways = if self.suspending || self.loans.is_empty() { None } else { loan_liveness::ways_out(body) };
        let arm_loans = if let Some(ways) = ways {
            all = self.loans_unused_after(ways).into_iter().chain(arm_loans.iter().cloned()).collect::<Vec<_>>();
            all.as_slice()
        } else { arm_loans };
        self.arm_loans = arm_loans.to_vec();
        let checked = self.stmts(body);
        self.arm_loans.clear();
        checked
    }

    /// The loans that nothing uses after leaving by any of these `ways`.
    fn loans_unused_after(&self, ways: loan_liveness::Ways) -> Vec<(u32, String)> {
        let has = |loans: &[(u32, String)], slot| loans.iter().any(|(unused, _)| *unused == slot);
        let floor = self.loop_floors.last().copied().unwrap_or(0);
        self.scopes.iter().enumerate()
            .flat_map(|(depth, scope)| scope.iter().map(move |local| (depth, local)))
            .filter(|(depth, local)| {
                // A handler around here cannot name what is declared inside its try.
                // A call on the way to a `return` can fail, so the handler counts
                // for a `return` too.
                self.loans.contains_key(&local.slot)
                    && (ways.breaks && !ways.returns && !ways.throws
                        || *depth >= self.handler_scopes
                        || self.throw_loans.as_ref().is_none_or(|unused| has(unused, local.slot)))
                    && (!ways.breaks || local.slot >= floor
                        || self.loop_edges.last().is_some_and(|edges| has(&edges.unused, local.slot)))
            })
            .map(|(_, local)| (local.slot, local.name.clone())).collect()
    }

    /// A moved root has no other name, so the local that receives it is a root
    /// too. `moved` tells a move from an alias of the same local. The same holds
    /// for the result of a call that always gives its object away.
    fn sole_owner(&self, value: &TE) -> bool {
        match value.e {
            TExpr::Local(source) => self.moved.contains_key(&source) && self.fresh_class_roots.contains(&source),
            TExpr::Call(index, _) => self.g.gives_owner.contains(&index),
            _ => false,
        }
    }

    /// The body of a loop may move a local from outside: `looped` refuses it if
    /// another iteration can follow. The condition and the update are parts of
    /// every iteration, so they may not.
    fn check_move_in_loop(&self, slot: u32, name: &str, pos: Pos) -> R<()> {
        if self.loop_floors.len() > self.loop_edges.len() && self.loop_floors.last().is_some_and(|floor| slot < *floor) {
            return Err(paths::moved_again(name, pos));
        }
        Ok(())
    }

    /// A loop condition is evaluated before EACH iteration, not once.
    /// Reject ownership moves from already-live locals even if a conditional
    /// branch, break, or early return would make the second evaluation rare.
    /// Evaluating it without a loop floor would silently permit repeated
    /// take! owner and repeated implicit class transfers.
    fn repeated_cond(&mut self, e: &Expr, what: &str) -> R<TE> {
        self.loop_floors.push(self.nparams + self.locals.len() as u32);
        let checked = self.cond(e, what);
        self.loop_floors.pop();
        checked
    }

    // Only checked source conditions on immutable, by-value scalar parameters
    // can refine a divisor. The typed statement has already been admitted.
    // Walk a bounded OR spine iteratively; a false conjunction gives no fact.
    fn note_false_positive_guard(&mut self, cond: &Expr) {
        let mut work = vec![cond];
        let mut fuel = 1024;
        while let Some(expr) = work.pop() {
            if fuel == 0 { break; }
            fuel -= 1;
            match &expr.kind {
                ExprKind::Binary(BinOp::Or, a, b) => {
                    work.push(a);
                    work.push(b);
                }
                // The production parser lowers lazy || to c ? true : rhs.
                // A false result implies both c and rhs were false. This
                // implication also holds for an explicitly written ternary
                // of the same shape, after the checker has typed it.
                ExprKind::Ternary(c, yes, no)
                    if matches!(&yes.kind, ExprKind::Bool(true)) => {
                    work.push(c);
                    work.push(no);
                }
                ExprKind::Binary(BinOp::Le, a, b)
                    if matches!(&b.kind, ExprKind::Int(Some(0))) => {
                    if let ExprKind::Var(name) = &a.kind {
                        if let Some(l) = self.lookup(name) {
                            if l.slot < self.nparams && !l.permissions.can_rebind()
                                && l.ty == Type::Int && l.mail.is_none()
                            {
                                let slot = l.slot;
                                self.positive_divisor_params.insert(slot);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // A parser-generated scalar mutation is one source operation, even
    // though it has a capture and store in the legacy statement IR. Check
    // the destination before evaluating the capture and again at commit.
    fn require_scalar_set_target(&self, name: &str, pos: Pos) -> R<()> {
        let local = self.lookup(name).ok_or_else(|| self.not_a_local(name, pos))?;
        if !local.permissions.can_rebind() || local.mail.is_some() {
            return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                "explicit set requires a rebindable local"));
        }
        if !matches!(local.ty, Type::Int | Type::Narrow(_)) {
            return Err(type_err(pos, "explicit scalar set requires an int destination"));
        }
        if self.moved.contains_key(&local.slot) {
            return Err(Diagnostic::new(pos, "E_MOVED", "explicit set target has been moved"));
        }
        if self.borrowed_slots.contains(&local.slot) ||
            self.loans.values().any(|loan| loan.owner == local.slot) {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "explicit set requires a writable unloaned local"));
        }
        Ok(())
    }

    fn stmts(&mut self, body: &[Stmt]) -> R<Vec<TStmt>> {
        let inherited = self.positive_divisor_params.clone();
        let result = self.stmts_with_positive_guards(body);
        self.positive_divisor_params = inherited;
        result
    }

    fn stmts_with_positive_guards(&mut self, body: &[Stmt]) -> R<Vec<TStmt>> {
        if let Some(r)=self.loan_census.as_mut(){if self.scopes.len()!=2||self.cleanup_depth!=0{r.valid=false;}}
        let mut checked = Vec::with_capacity(body.len());
        // A syntactic future-use witness is stable within this immutable body.
        // Slots (not names) distinguish shadowed or newly introduced loans.
        let mut next_use = BTreeMap::new();
        // Loans from around this arm that nothing uses after it.
        let outer_loans = std::mem::take(&mut self.arm_loans);
        if !outer_loans.is_empty() {
            let fuel = &mut self.nll_fuel;
            let unused: Vec<u32> = outer_loans.iter()
                .filter(|(_, name)| !body.iter().any(|s| loan_liveness::stmt_mentions(s, name, fuel)))
                .map(|(slot, _)| *slot)
                .collect();
            if let Some(tr) = self.trace.as_mut() { tr.loans_expired(&unused, Pos::default()); }
            for slot in unused { self.loans.remove(&slot); }
        }
        // Local to this checked statement list. No facts cross a branch,
        // loop, call, loan operation or nested lexical scope.
        let mut owner_sites = BTreeMap::<u32, (usize, Type)>::new();
        for (i, stmt) in body.iter().enumerate() {
            // Preserve the semantic predecessor and ownership census.
            let coverage_hit = self.cov_stmt(stmt);
            let staged_capture = matches!(stmt, Stmt::Bind { name, .. }
                if name.starts_with(crate::parser::SCALAR_SET_TEMP_PREFIX));
            let staged_commit = i.checked_sub(1).and_then(|j| body.get(j))
                .is_some_and(|previous| matches!(previous, Stmt::Bind { name, .. }
                    if name.starts_with(crate::parser::SCALAR_SET_TEMP_PREFIX)));
            if staged_capture || staged_commit {
                let write = if staged_capture { body.get(i + 1) } else { Some(stmt) };
                let Some(Stmt::Assign { name, pos, .. }) = write else {
                    return Err(Diagnostic::new(Pos::default(), "E_UNSUPPORTED",
                        "malformed compiler-generated explicit set stage"));
                };
                self.require_scalar_set_target(name, *pos)?;
                if let Some(tr) = self.trace.as_mut() {
                    tr.unavailable("staged scalar mutation has no canonical reinitialization op");
                }
                if let Some(ix) = self.ix.as_mut() {
                    ix.gap("staged scalar mutation contains compiler-generated locals");
                }
                if let Some(r) = self.loan_census.as_mut() { r.valid = false; }
            }
            let new_start = self.ix.as_ref().map_or(0, |ix| ix.checked_new_sites.len());
            let repeats = matches!(stmt, Stmt::While { .. } | Stmt::Loop { .. } | Stmt::For { .. } | Stmt::ForIn { .. });
            if (repeats || matches!(stmt, Stmt::If { .. } | Stmt::Match { .. } | Stmt::Try { .. }))
                && !self.suspending && !self.loans.is_empty() {
                let loans = &self.loans;
                let fuel = &mut self.nll_fuel;
                let unused = self.scopes.last().unwrap().iter()
                    .map(|local| (local.slot, &local.name))
                    .chain(outer_loans.iter().map(|(slot, name)| (*slot, name)))
                    .filter(|(slot, name)| loans.contains_key(slot) &&
                        !loan_liveness::has_future_use(body, i, *slot, name, fuel, &mut next_use))
                    .map(|(slot, name)| (slot, name.clone()))
                    .collect();
                if repeats { self.loop_loans = unused; } else { self.arm_loans = unused; }
            }
            let typed = self.stmt(stmt)?;
            self.arm_loans.clear();
            self.loop_loans.clear();
            self.note_throwing();
            // A direct, unconditional return is deliberately narrower than
            // the general returns() predicate (which also includes unwind).
            // No fact escapes this statement list or either branch.
            if self.scopes.len() == 2 && matches!(self.owner, Owner::TopLevel)
                && !self.suspending && self.unwind.is_none() && self.cleanup_depth == 0 {
                if let Stmt::If { arms, otherwise: None, .. } = stmt {
                    if let [(condition, arm)] = arms.as_slice() {
                        if matches!(arm.as_slice(), [Stmt::Return(..)]) {
                            self.note_false_positive_guard(condition);
                        }
                    }
                }
            }
            if let Some(ix) = self.ix.as_mut() {
                let unique = |class: &str, pos: Pos| {
                    let mut matches = (new_start..ix.checked_new_sites.len()).filter(|j|
                        ix.checked_new_sites.get(*j).is_some_and(|s| s.class == class && s.pos == pos));
                    let first = matches.next()?;
                    if matches.next().is_none() { Some(first) } else { None }
                };
                // Only scalar literal initialization and literal field stores
                // preserve the origin map. Checked explicit moves transfer a known
                // origin; all other operations invalidate it.
                let literal = |v: &TE| matches!((&v.e, v.ty),
                    (TExpr::I64(_), Type::Int) | (TExpr::Bool(_), Type::Bool));
                let mut preserve = false;
                let mut add = None;
                let mut retain = None;
                match (stmt, &typed) {
                    (Stmt::Bind { init, .. }, TStmt::Set(slot, v)) => {
                        if let (ExprKind::New(class, _), Type::Class(c), TExpr::Call(call, _)) =
                            (&init.kind, v.ty, &v.e)
                        {
                            if self.g.classes.get(c as usize).is_some_and(|c| c.new_idx == *call) {
                                add = unique(class, init.pos).map(|site| (*slot, (site, v.ty)));
                            }
                        } else if let (ExprKind::Ownership(OwnershipOp::Take, false, inner),
                            Type::Class(_), TExpr::Local(old)) = (&init.kind, v.ty, &v.e)
                        {
                            // Only a checked explicit move of an owned local:
                            // the checker has already invalidated its source.
                            if matches!(inner.kind, ExprKind::Var(_)) && self.moved.contains_key(old)
                                && !self.borrowed_slots.contains(old) && old != slot
                            {
                                if let Some(&(site, ty)) = owner_sites.get(old) {
                                    if ty == v.ty { add = Some((*slot, (site, ty))); }
                                }
                            }
                        } else if literal(v) { preserve = true; }
                    }
                    (Stmt::FieldAssign { target, value, .. }, TStmt::FieldSet { obj, offset, ty, value: v }) => {
                        if let (ExprKind::Var(_), TExpr::Local(slot)) = (&target.kind, &obj.e) {
                            if let (ExprKind::New(class, args), Type::Class(c), TExpr::Call(call, _)) =
                                (&value.kind, v.ty, &v.e)
                            {
                                if args.is_empty() && *ty == v.ty &&
                                    self.g.classes.get(c as usize).is_some_and(|c| c.new_idx == *call)
                                {
                                    if let Some(&(holder, holder_ty)) = owner_sites.get(slot) {
                                        if holder_ty == obj.ty {
                                            retain = unique(class, value.pos).map(|r| (holder,r,*offset));
                                        }
                                    }
                                }
                            } else if literal(v) && *ty == v.ty { preserve = true; }
                        }
                    }
                    (Stmt::Return(Some(src), _), TStmt::Return(Some(v))) => {
                        if let (Type::Class(_), TExpr::Local(slot)) = (v.ty, &v.e) {
                            let named = matches!(&src.kind, ExprKind::Var(_)) ||
                                matches!(&src.kind, ExprKind::Ownership(OwnershipOp::Take, false, inner)
                                    if matches!(inner.kind, ExprKind::Var(_)));
                            if named && self.moved.contains_key(slot) && !self.borrowed_slots.contains(slot) {
                                if let Some(&(site, ty)) = owner_sites.get(slot) {
                                    if ty == v.ty {
                                        if let Some(record) = ix.checked_new_sites.get_mut(site) {
                                            record.direct_return = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if !preserve { owner_sites.clear(); }
                if let Some((slot, site)) = add { owner_sites.insert(slot, site); }
                if let Some(edge) = retain {
                    if ix.checked_new_retains.len()<4096 { ix.checked_new_retains.push(edge); }
                    else { ix.checked_new_overflow = true; }
                }
            }
            if let Some(hit) = coverage_hit { checked.push(hit); }
            checked.push(typed);
            // Never retire an outer-scope loan inside a child scope, except
            // one that nothing uses after this arm of an `if`.
            // Count all syntactic possible uses, not only the straight line.
            // On budget exhaustion, the visitor treats the loan as live.
            let loans = &self.loans;
            let fuel = &mut self.nll_fuel;
            let ended: Vec<u32> = if staged_capture {
                // No loan retirement between the capture and its store.
                Vec::new()
            } else {
                self.scopes.last().unwrap().iter()
                    .map(|local| (local.slot, &local.name))
                    .chain(outer_loans.iter().map(|(slot, name)| (*slot, name)))
                    .filter(|(slot, name)| loans.contains_key(slot) &&
                        !loan_liveness::has_future_use(body, i, *slot, name, fuel, &mut next_use))
                    .map(|(slot, _)| slot)
                    .collect()
            };
            if let Some(r)=self.loan_census.as_mut(){r.after(i,&ended);}
            if let Some(tr) = self.trace.as_mut() { tr.loans_expired(&ended, Pos::default()); }
            for alias in ended {
                next_use.remove(&alias);
                self.loans.remove(&alias);
                // borrowed_slots is intentionally permanent through this
                // scope: an expired class alias is NEVER an owner.
            }
        }
        Ok(checked)
    }

    fn cond(&mut self, e: &Expr, what: &str) -> R<TE> {
        let c = self.expr(e)?;
        if c.ty != Type::Bool {
            return Err(type_err(
                e.pos,
                format!("{what} condition must have type bool, found {}", self.tn(c.ty)),
            ));
        }
        Ok(c)
    }

    fn stmt(&mut self, s: &Stmt) -> R<TStmt> {
        // Same visitation boundary as ix_stmt, including for init/update.
        if self.cov_fn.is_some() && crate::index_export::stmt_pos(s).is_some_and(|p| p.line != 0) {
            self.cov_next_statement += 1;
        }
        if self.ix.is_none() {
            // ix_stmt counts the match-subject guard; keep guard ordinals identical.
            if matches!(s, Stmt::Match { .. }) { self.guard_seq += 1; }
            return self.stmt_checked(s);
        }
        self.ix_stmt(s)
    }

    fn stmt_checked(&mut self, s: &Stmt) -> R<TStmt> {
        if self.trace.is_some() {
            let outside = match s {
                Stmt::Bind { .. } | Stmt::Expr(_) | Stmt::Return(..) | Stmt::Block(_) => None,
                // Structured control flow is exported as CFG blocks (structured-cfg-v1).
                Stmt::If { .. } | Stmt::While { .. } | Stmt::Loop { .. } | Stmt::For { .. }
                | Stmt::Break(_) | Stmt::Continue(_) => None,
                Stmt::Assign { name, .. } => self.assign_outside_profile(name),
                Stmt::FieldAssign { .. } => None, // The typed field checker decides trace admission.
                Stmt::Match { .. } => Some("match statement (pattern arms not exported yet)"),
                Stmt::ForIn { .. } => Some("generator for-in loop (generator protocol not exported)"),
                Stmt::Try { .. } | Stmt::Defer { .. } | Stmt::Recover { .. }
                | Stmt::UsingTelemetry { .. }
                | Stmt::Throw(..) | Stmt::Raise(..) => Some("unwind, cleanup or failure statement"),
                Stmt::StateWrite { .. } | Stmt::Yield(..) | Stmt::YieldFrom(..) =>
                    Some("protected state or generator statement"),
            };
            if let (Some(tr), Some(reason)) = (self.trace.as_mut(), outside) {
                tr.unavailable(reason);
            }
        }
        if let Some(t) = self.suspension_stmt(s)? {
            return Ok(t);
        }
        Ok(match s {
            Stmt::Bind { kind, name, ty, init, pos } => {
                if name == "_" {
                    return Err(Diagnostic::new(*pos, "E_WILDCARD_BINDING",
                        "'_' is a pattern wildcard, not a whole local binding"));
                }
                if self.error_local_annotation(*ty) {
                    // Restrict the initial source-level Error profile to one
                    // fresh constructor per explicit immutable local binding.
                    // No loop-local allocation, suspension, cleanup capture,
                    // aliasing, or aggregate storage is qualified here.
                    if *kind != BindKind::Val || self.owner != Owner::TopLevel
                        || self.suspending || self.cleanup_depth != 0
                        || !self.loop_floors.is_empty() || self.loops != 0
                    {
                        return Err(Diagnostic::new(*pos, "E_ERROR_LOCAL_PROFILE",
                            "Error local requires val in a synchronous top-level function outside loops and cleanup"));
                    }
                    if name == "Error" {
                        return Err(Diagnostic::new(*pos, "E_ERROR_LOCAL_PROFILE",
                            "Error local cannot shadow the built-in constructor"));
                    }
                    let (operand, moved) = match &init.kind {
                        ExprKind::Call(n, _) | ExprKind::New(n, _) if n == "Error" =>
                            (self.guest_error_handle(init, "construct", *pos)?, None),
                        ExprKind::Ownership(OwnershipOp::Take, false, inner) => {
                            self.check_owner_change(init.pos)?;
                            // First affine slice: only sequential, same-function
                            // top-level locals. No moves through handlers,
                            // conditional joins, loops or cleanup callbacks.
                            if self.scopes.len() != 2 || !self.catch_views.is_empty() {
                                return Err(Diagnostic::new(*pos, "E_ERROR_LOCAL_PROFILE",
                                    "Error take requires a sequential function-body binding"));
                            }
                            let ExprKind::Var(source) = &inner.kind else {
                                return Err(Diagnostic::new(inner.pos, "E_ERROR_LOCAL_PROFILE",
                                    "Error take requires a named local owner"));
                            };
                            self.reject_moved_error(source, inner.pos)?;
                            let owner = self.lookup(source).filter(|l| l.ty == Type::Error
                                && !l.permissions.can_rebind() && l.slot >= self.nparams)
                                .ok_or_else(|| Diagnostic::new(inner.pos, "E_ERROR_LOCAL_PROFILE",
                                    "Error take requires an immutable Error owner, not a catch view"))?;
                            let slot = owner.slot;
                            (CheckedErrorOperand(TE {
                                e: TExpr::ErrorHandle(ErrorHandleSlot(slot)), ty: Type::Error,
                            }), Some(slot))
                        }
                        _ => return Err(Diagnostic::new(*pos, "E_ERROR_LOCAL_PROFILE",
                            "Error local requires a fresh constructor or explicit take! of a local owner")),
                    };
                    let slot = self.declare_local(name, Type::Error, BindingPermissions::legacy(false), *pos, false)?;
                    // Commit the move only after destination admission succeeds.
                    // The old physical local is unreachable by source operations;
                    // reclamation and exception pin accounting are not yet implemented.
                    if let Some(old) = moved { self.moved.insert(old, Some(init.pos)); }
                    if let Some(tr) = self.trace.as_mut() {
                        tr.unavailable("nominal Error reclamation and owner events are not qualified");
                    }
                    if let Some(r) = self.loan_census.as_mut() { r.valid = false; }
                    if let Some(ix) = self.ix.as_mut() { ix.gap("nominal Error ownership and allocation provenance not qualified"); }
                    return Ok(TStmt::Set(slot, operand.0));
                }
                if self.array_window(init) {
                    if *kind != BindKind::Val || ty.is_some() {
                        return Err(type_err(*pos, "bind a borrowed slice with an inferred val"));
                    }
                    return self.bind_window(name, init, *pos);
                }
                let init = match &init.kind {
                    ExprKind::Ownership(OwnershipOp::BindingTransfer, false, rhs) => {
                        match self.arrow_source(rhs) {
                            ArrowSource::Loan(place) =>
                                return self.arrow_let_loan(*kind, name, *ty, place, *pos),
                            ArrowSource::Owned(rhs) => rhs,
                            ArrowSource::Checked => init,
                        }
                    }
                    _ => init,
                };
                if let ExprKind::Ownership(OwnershipOp::Borrow, mutable, inner) = &init.kind {
                    if *mutable { self.check_owner_change(*pos)?; }
                    return self.borrow_binding(*kind, name, *ty, inner, *mutable, *pos);
                }
                if let ExprKind::Ownership(OwnershipOp::Share, false, inner) = &init.kind {
                    // A narrow *class* path, separate from the existing scalar
                    // identity share! expression. The source must be a named,
                    // live owner or an existing tracked frozen handle.
                    if let ExprKind::Var(source) = &inner.kind {
                        if matches!(self.lookup(source).map(|l| l.ty), Some(Type::Class(_))) {
                            self.check_owner_change(*pos)?;
                            return self.share_leaf_class_binding(*kind, name, *ty, inner, *pos);
                        }
                    }
                }
                let want = match ty {
                    Some(t) => Some(self.resolve(*t, *pos)?),
                    None => None,
                };
                let v = match want {
                    Some(t) => self.consume_expected(init, t)?,
                    None => self.consume(init)?,
                };
                if let Some(t) = want {
                    if t != v.ty {
                        return Err(type_err(
                            init.pos,
                            format!(
                                "binding '{name}' has type {} but its initializer has type {}",
                                self.tn(t),
                                self.tn(v.ty)
                            ),
                        ));
                    }
                }
                // Unowned generator-valued locals could escape a close path.
                if v.ty == Type::GeneratorInt {
                    return Err(Diagnostic::new(*pos, "E_GENERATOR_OWNERSHIP",
                        "generator handles must be consumed by for-in until owned bindings support close"));
                }
                // Only an explicit const context may turn provable arithmetic
                // overflow into E_CONST_OVERFLOW. Ordinary val/let/return
                // expressions must compile to the checked Wasm trap helpers (#439).
                let const_pair = *kind == BindKind::Const && pairs::is_pair(self.g, v.ty).is_some();
                if const_pair { self.const_pair(init, &v)?; }
                let constant = if *kind == BindKind::Const {
                    checked_const_i64::evaluate(&v, &self.const_scalars, init.pos)?
                } else {
                    None
                };
                let permissions = match kind {
                    // `val` is `const mut`: a fixed name, and contents that may change.
                    BindKind::Val if scalar_arrays::is_array(self.g, v.ty).is_some() => BindingPermissions::receiver(true),
                    _ => BindingPermissions::local(*kind, matches!(v.ty, Type::Class(_))),
                };
                let slot = self.declare_local(name, v.ty, permissions, *pos, true)?;
                if let Some(constant) = constant {
                    self.const_scalars.insert(slot, constant);
                }
                if const_pair { self.const_pairs.insert(slot); }
                // A verified generated flat-class copier allocates a new root,
                // just like direct construction. Check the actual lowered call
                // index, not merely the spelling of a user-defined function.
                let fresh_copy = match (&init.kind, &v.e, v.ty) {
                    (ExprKind::Ownership(op @ (OwnershipOp::Copy | OwnershipOp::DeepCopy), false, _),
                        TExpr::Call(index, _), Type::Class(ci)) => {
                        let class = &self.g.classes[ci as usize];
                        !class.state_container && !class.name.starts_with("__atto_tuple_private_") &&
                            class.fields.iter().all(|f| match f.ty {
                                Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_) => true,
                                Type::Class(child) => !f.referent_mutable && self.g.classes[child as usize].immutable_copy_leaf,
                                _ => false,
                            }) &&
                            (if *op == OwnershipOp::Copy { class.shallow_copy_idx } else { class.deep_copy_idx }) == Some(*index)
                    }
                    _ => false,
                };
                #[cfg(test)]
                if let Type::Class(ci) = v.ty {
                    ROOT_EVENTS.with(|events| {
                        if let Some(events) = events.borrow_mut().as_mut() {
                            assert!(events.len() < 64, "root event budget");
                            let event = match (&init.kind, &v.e) {
                                (ExprKind::New(..), TExpr::Call(index, _))
                                    if self.g.classes[ci as usize].new_idx == *index =>
                                    RootEvent::New { dest:slot, class:ci },
                                (ExprKind::Var(_), TExpr::Local(source))
                                    if self.moved.contains_key(source) =>
                                    RootEvent::Move { source:*source, dest:slot, class:ci },
                                (ExprKind::Ownership(OwnershipOp::Copy | OwnershipOp::DeepCopy, false, _),
                                 TExpr::Call(_, args)) if fresh_copy => {
                                    match args.as_slice() {
                                        [TE { e:TExpr::Local(source), ty:Type::Class(from) }] if *from==ci =>
                                            RootEvent::Copy { source:*source, dest:slot, class:ci },
                                        _ => RootEvent::Unknown,
                                    }
                                }
                                _ => RootEvent::Unknown,
                            };
                            events.push(event);
                        }
                    });
                }
                // The qualified syntax may establish a fresh root only when
                // the typed result is the exact private generated constructor
                // call for the resolved nominal owner. A user method/factory
                // returning a class does not acquire this provenance.
                let fresh_alias = match (&init.kind, &v.e, v.ty) {
                    (ExprKind::MethodCall(base, name, _), TExpr::Call(index, _), Type::Class(ci))
                        if matches!(name.as_str(), "new" | "make") => {
                        let class = &self.g.classes[ci as usize];
                        matches!(&base.kind, ExprKind::Var(owner) if owner == &class.name)
                            && *index == class.new_idx
                    }
                    (ExprKind::Call(owner, _), TExpr::Call(index, _), Type::Class(ci)) => {
                        let class = &self.g.classes[ci as usize];
                        owner == &class.name && *index == class.new_idx
                    }
                    _ => false,
                };
                if fresh_copy || fresh_alias || self.sole_owner(&v) || self.fresh_array(&v) ||
                    (matches!(init.kind, ExprKind::New(..)) && matches!(v.ty, Type::Class(_))) {
                    self.fresh_class_roots.insert(slot);
                }
                if let Some(tr) = self.trace.as_mut() {
                    // Exactly `x`, `take! x` or `copy!! x`: the binding receives
                    // that moved/copied value; anything else is a fresh owner.
                    let retarget = match &init.kind {
                        ExprKind::Var(_) => true,
                        ExprKind::Ownership(OwnershipOp::Take | OwnershipOp::DeepCopy, _, inner) =>
                            matches!(inner.kind, ExprKind::Var(_)),
                        _ => false,
                    };
                    tr.bind(slot, is_copy_scalar(v.ty), retarget, *pos);
                }
                TStmt::Set(slot, v)
            }
            Stmt::Assign { name, value, pos } => {
                // A write and a fresh local share TStmt::Set after lowering.
                // A value conditional rejects even a local write. A pure fnc
                // may update its own locals, which no caller can observe.
                if self.value_region {
                    let code = if self.declared_pure { "E_PURE" } else { "E_IF_EFFECT" };
                    return Err(Diagnostic::new(*pos, code, "assignment in a value conditional"));
                }
                if name == "_" {
                    return Err(Diagnostic::new(*pos, "E_WILDCARD_ASSIGNMENT",
                        "'_' is a pattern wildcard, not an assignment target"));
                }
                let (slot, ty, mutable, mail) = match self.lookup(name) {
                    Some(l) => (l.slot, l.ty, l.permissions.can_rebind(), l.mail.is_some()),
                    None => return Err(self.not_a_local(name, *pos)),
                };
                if self.shared_handles.contains(&slot) {
                    return Err(Diagnostic::new(*pos, "E_SHARED_MUTATION",
                        "frozen shared handle cannot be rebound without a verified shared-owner drop"));
                }
                if !mutable || mail {
                    return Err(Diagnostic::new(
                        *pos,
                        "E_IMMUTABLE",
                        format!("cannot reassign val binding '{name}'"),
                    ));
                }
                if self.loans.values().any(|loan| loan.owner == slot) {
                    return Err(Diagnostic::new(*pos, "E_BORROW", "cannot reassign a borrowed alias or owner while the loan is live"));
                }
                // `set a <- new T();` after `set a <- b;`: the loan ends here.
                let was_loan = self.borrowed_slots.contains(&slot);
                if was_loan && self.loans.get(&slot).is_some_and(|loan| loan.mutable) && !self.set_runs_once_here(slot) {
                    return Err(Diagnostic::new(*pos, "E_BORROW", format!(
                        "'{name}' borrows its value for writing; setting it again is supported only in the block that declares it")));
                }
                if self.mutable_field_aliases.contains(&slot) {
                    self.live_field_alias(slot, *pos)?;
                    let v = self.consume_expected(value, ty)?;
                    if v.ty != ty {
                        return Err(type_err(value.pos,
                            format!("cannot assign {} to '{name}' of type {}", self.tn(v.ty), self.tn(ty))));
                    }
                    // The value may contain calls or moves. Check the loan again.
                    let (obj, offset) = self.live_field_alias(slot, *pos)?;
                    return Ok(TStmt::FieldSet { obj, offset, ty, value: v });
                }
                let value = match &value.kind {
                    ExprKind::Ownership(OwnershipOp::BindingTransfer, false, rhs) => {
                        match self.arrow_source(rhs) {
                            ArrowSource::Loan(place) =>
                                return self.arrow_set_loan(slot, name, ty, place, *pos),
                            ArrowSource::Owned(rhs) => rhs,
                            ArrowSource::Checked => value,
                        }
                    }
                    _ => value,
                };
                let v = self.consume_expected(value, ty)?;
                if v.ty != ty {
                    return Err(type_err(
                        value.pos,
                        format!("cannot assign {} to '{name}' of type {}", self.tn(v.ty), self.tn(ty)),
                    ));
                }
                // Replacing one fresh root with another preserves uniqueness.
                // Never insert here: a prior join may already have lost it.
                let fresh = matches!(value.kind, ExprKind::New(..))
                    || self.sole_owner(&v) || self.fresh_array(&v);
                if !fresh {
                    self.fresh_class_roots.remove(&slot);
                }
                if was_loan {
                    // The binding may have held a loan, so nothing is known about
                    // it from before. Later joins restore what other paths know.
                    self.loans.remove(&slot);
                    self.borrowed_slots.remove(&slot);
                    if fresh { self.fresh_class_roots.insert(slot); }
                    self.arrow_loan_unproved();
                }
                // Canonically the operand reads come first, then the write.
                if let Some(tr) = self.trace.as_mut() { tr.field_write(slot, false, *pos); }
                // a reassigned object binding owns a value again
                self.moved.remove(&slot);
                TStmt::Set(slot, v)
            }
            // A guard holds no lock: the runtime runs one turn of an actor at a
            // time, and the body has no call, suspension, loop or nested guard.
            Stmt::StateWrite { body, pos } if matches!(self.owner, Owner::Actor { .. }) => {
                if self.state_write_scope || self.state_read_scope || !state_write_ast(body, &|name| self.lookup(name).is_none() && self.g.enum_(name).is_some()) {
                    return Err(Diagnostic::new(*pos, "E_STATE_BORROW",
                        "critical-write requires non-nested pure state assignments"));
                }
                self.state_write_scope = true;
                let checked = self.scoped(body);
                self.state_write_scope = false;
                TStmt::Block(checked?)
            }
            Stmt::StateWrite { body, pos } => {
                let receiver = match self.owner {
                    Owner::Class { c, ctor: false, is_static: false }
                        if self.g.classes[c as usize].state_container => Type::Class(c),
                    _ => return Err(Diagnostic::new(*pos, "E_STATE_BORROW",
                        "critical-write requires a protected state container method")),
                };
                if self.state_write_scope || self.state_read_scope || !state_write_ast(body, &|name| self.lookup(name).is_none() && self.g.enum_(name).is_some()) {
                    return Err(Diagnostic::new(*pos, "E_STATE_BORROW",
                        "critical-write requires non-nested pure state assignments"));
                }
                self.state_write_scope = true;
                let checked = self.scoped(body);
                self.state_write_scope = false;
                let checked = checked?;
                if !state_write_ir(&checked, receiver) {
                    return Err(Diagnostic::new(*pos, "E_STATE_BORROW",
                        "critical-write lowered outside the verified scalar assignment profile"));
                }
                TStmt::StateCriticalWrite(checked)
            }
            Stmt::FieldAssign { target, field, value, arrow, pos } => {
                // `self.f = p;`, as in a constructor, keeps its meaning.
                if *arrow && matches!(self.place_type(value), Some(Type::Class(_) | Type::Array(_))) {
                    return Err(Diagnostic::new(value.pos, "E_OWNERSHIP", format!(
                        "field '{field}' can outlive this object, so a plain name cannot set it; \
                         write take! to move the object or copy! to copy it")));
                }
                self.field_assign(target, field, value, *pos)?
            }
            Stmt::Expr(Expr { kind: ExprKind::MethodCall(base, method, args), pos })
                if method == "next" && args.is_empty()
                    && matches!(&base.kind, ExprKind::Var(n) if self.recover_cursor.as_deref() == Some(n.as_str())) =>
            {
                let _ = pos;
                TStmt::RecoverNext
            }
            Stmt::Raise(error, pos) => {
                let msg = self.guest_error_handle(error, "raise", *pos)?;
                TStmt::Raise(msg)
            }
            Stmt::UsingTelemetry { operation, alias, body, pos } =>
                self.telemetry_scope(operation, alias, body, *pos)?,
            Stmt::Try { body, catch, finally, pos } => {
                self.unwind_frame(*pos, "try")?;
                let saved = self.temp(Type::Bool, *pos)?;
                // Loans that nothing uses after the try. One ends inside a block
                // only if no block that can still run mentions it.
                let arm_loans = std::mem::take(&mut self.arm_loans);
                let leaving = self.loans_unused_after(loan_liveness::Ways { throws: true, ..Default::default() });
                let fuel = &mut self.nll_fuel;
                let mut unused_in = |block: &[Stmt], loans: &[(u32, String)]| -> Vec<(u32, String)> {
                    loans.iter().filter(|(_, name)| !block.iter().any(|s| loan_liveness::stmt_mentions(s, name, fuel)))
                        .cloned().collect()
                };
                let handler_loans = unused_in(finally.as_deref().unwrap_or(&[]), &arm_loans);
                // An error in the handler runs the finally block and leaves the try.
                let leaving = unused_in(finally.as_deref().unwrap_or(&[]), &leaving);
                let body_loans = unused_in(catch.as_ref().map_or(&[], |(_, handler)| handler.as_slice()), &handler_loans);
                // break/continue may not bypass a handler or finally block.
                let loops = std::mem::replace(&mut self.loops, 0);
                let handler_scopes = std::mem::replace(&mut self.handler_scopes, self.scopes.len());
                let protected = |cx: &mut Self| -> R<paths::Protected> {
                    let mut after = None;
                    cx.throw_loans = Some(if catch.is_some() { body_loans.clone() } else { leaving.clone() });
                    let (body, thrown) = cx.throwing(|cx| cx.arm(body, &body_loans))?;
                    if !leaves(&body) { paths::arrive(&mut after, cx.ownership()); }
                    let catch = match catch {
                        Some((binder, handler)) => {
                            cx.set_ownership(thrown);
                            // Bounded lexical Error handle; no first-class source type yet.
                            if cx.lookup(binder).is_some()
                                || cx.catch_views.iter().any(|(name, _)| name == binder)
                                || cx.g.names.contains_key(binder)
                                || cx.g.class(binder).is_some()
                                || cx.g.enum_(binder).is_some()
                                || cx.g.actor(binder).is_some()
                                || crate::prelude::core_constructor(binder)
                                || matches!(binder.as_str(), "self" | "stdio" | "process" | "Error" | "And" | "Or" | "Xor" | "sleeper")
                            {
                                return Err(Diagnostic::new(*pos, "E_RESERVED", "caught Error binder conflicts with an existing name"));
                            }
                            let slot = ErrorHandleSlot(cx.temp(Type::Error, *pos)?);
                            let msg = ErrorHandleSlot(cx.unwind.expect("try needs unwind slots").2);
                            cx.catch_views.push((binder.clone(), slot));
                            cx.throw_loans = Some(leaving.clone());
                            let checked = cx.arm(handler, &handler_loans);
                            cx.catch_views.pop();
                            let mut handler = vec![TStmt::Set(slot.0, TE { e: TExpr::ErrorHandle(msg), ty: Type::Error })];
                            handler.extend(checked?);
                            if let Some(c) = cx.cov_hit("error", "catch", *pos) { handler.insert(0, c); }
                            if !leaves(&handler) { paths::arrive(&mut after, cx.ownership()); }
                            Some(handler)
                        },
                        None => None,
                    };
                    Ok((body, catch, after))
                };
                let throw_loans = self.throw_loans.take();
                let checked = match finally {
                    None => protected(self).map(|(body, catch, after)| {
                        self.continue_from(after);
                        (body, catch, None)
                    }),
                    Some(cleanup) => self.throwing(protected).and_then(|((body, catch, after), mut thrown)| {
                        thrown.end_loans(&handler_loans);
                        // The cleanup starts after any outcome of the other blocks.
                        self.set_ownership(thrown);
                        let fuel = &mut self.nll_fuel;
                        let mentioned: BTreeSet<u32> = self.scopes.iter().flatten()
                            .filter(|local| cleanup.iter().any(|s| loan_liveness::stmt_mentions(s, &local.name, fuel)))
                            .map(|local| local.slot).collect();
                        let mut cleanup = self.arm(cleanup, &arm_loans)?;
                        if let Some(c) = self.cov_hit("cleanup", "finally", *pos) { cleanup.insert(0, c); }
                        if exits_anywhere(&cleanup) {
                            return Err(Diagnostic::new(*pos, "E_UNSUPPORTED",
                                "a finally block must not return, throw or raise: it would replace the pending outcome"));
                        }
                        // The code after the try runs only after a normal end, so what
                        // the cleanup does not name is as that end left it.
                        self.continue_from(after.map(|end| end.with(&mentioned, &self.ownership())));
                        Ok((body, catch, Some(cleanup)))
                    }),
                };
                self.loops = loops;
                self.handler_scopes = handler_scopes;
                self.throw_loans = throw_loans;
                let (body, catch, finally) = checked?;
                for (slot, _) in &arm_loans { self.loans.remove(slot); }
                TStmt::Try { saved, body, catch, finally, pos: *pos }
            }
            Stmt::Defer { params, body, args, pos } => {
                self.top_registration(*pos, "defer")?;
                self.unwind_frame(*pos, "defer")?;
                let (sets, bound) = self.cleanup_factory_args(params, args, *pos, "defer")?;
                let flag = self.temp(Type::Bool, *pos)?;
                let mut body = self.isolated(bound, None, None, body)?;
                if let Some(c) = self.cov_hit("cleanup", "defer", *pos) { body.insert(0, c); }
                TStmt::Defer { flag, args: sets, body, pos: *pos }
            }
            Stmt::Recover { params, err, cursor, body, args, pos } => {
                self.top_registration(*pos, "recover")?;
                self.unwind_frame(*pos, "recover")?;
                let (sets, bound) = self.cleanup_factory_args(params, args, *pos, "recover")?;
                let flag = self.temp(Type::Bool, *pos)?;
                let mut body = self.isolated(bound, Some(cursor.clone()), Some(err.clone()), body)?;
                if !returns(&body) {
                    return Err(Diagnostic::new(*pos, "E_RETURN",
                        "a recovery handler must return a value or call the cursor's next() on every path"));
                }
                // atto.tool-hooks.v1 error.recover: the handler was entered.
                if let Some(c) = self.cov_hit("error", "recover", *pos) { body.insert(0, c); }
                TStmt::Recover { flag, args: sets, body, pos: *pos }
            }
            Stmt::Expr(e) => {
                if let ExprKind::Ownership(OwnershipOp::Drop, _, inner) = &e.kind {
                    self.check_owner_change(e.pos)?;
                    // drop! is a consuming, standalone statement. No stored
                    // owner/borrow may remain usable afterward. The browser
                    // backend does not yet implement deterministic heap object
                    // destructors, so only resource-free primitives are legal.
                    let ExprKind::Var(name) = &inner.kind else {
                        return Err(Diagnostic::new(e.pos, "E_DROP_CONTEXT",
                            "drop! requires a named owned local, not a computed value"));
                    };
                    let (slot, ty) = match self.lookup(name) {
                        Some(l) => (l.slot, l.ty),
                        None => return Err(self.not_a_local(name, inner.pos)),
                    };
                    if let Some(tr) = self.trace.as_mut() { tr.dropped(slot, e.pos); }
                    if self.moved.contains_key(&slot) {
                        return Err(Diagnostic::new(e.pos, "E_MOVED",
                            "cannot drop an already moved or dropped owner"));
                    }
                    if self.borrowed_slots.contains(&slot) || self.mutable_field_aliases.contains(&slot)
                        || self.loans.values().any(|loan| loan.owner == slot) {
                        return Err(Diagnostic::new(e.pos, "E_BORROW",
                            "cannot drop an owner while an active loan exists"));
                    }
                    if self.loop_floors.last().is_some_and(|floor| slot < *floor) {
                        return Err(Diagnostic::new(e.pos, "E_MOVED",
                            "cannot drop a local declared outside a repeated loop"));
                    }
                    if !matches!(ty, Type::Int | Type::Bool | Type::Float | Type::Str) {
                        return Err(Diagnostic::new(e.pos, "E_DROP_UNSUPPORTED",
                            "dropping resource-owning values requires verified destructor and reclamation lowering"));
                    }
                    let last_value = self.value(inner)?;
                    self.moved.insert(slot, Some(e.pos));
                    // Evaluate the final primitive read once (no destructor).
                    return Ok(TStmt::Expr(last_value));
                }
                let v = self.expr(e)?;
                if self.cleanup_depth > 0 && matches!(v.ty,
                    Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) |
                    Type::OptionResultIntStr | Type::Callable(_))
                {
                    return Err(Diagnostic::new(e.pos, "E_UNWIND_EFFECT",
                        "cleanup/recovery must handle fallible results and cannot discard callable values"));
                }
                // Direct statement disposal is distinct from path-sensitive
                // obligation tracking for stored/aggregate values.
                if matches!(v.ty, Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_)) {
                    return Err(Diagnostic::new(e.pos, "E_RESULT_DISPOSITION",
                        "fallible Result cannot be discarded as an expression statement; handle or propagate it explicitly"));
                }
                if v.ty == Type::GeneratorInt {
                    return Err(Diagnostic::new(e.pos, "E_GENERATOR_OWNERSHIP",
                        "discarding an unclosed generator handle is prohibited"));
                }
                TStmt::Expr(v)
            }
            Stmt::Throw(error, pos) => self.guest_throw(error, *pos)?,
            Stmt::Yield(_, pos) | Stmt::YieldFrom(_, pos) => {
                return Err(Diagnostic::new(*pos, "E_YIELD",
                    "yield and yield* require a compiled generator continuation"));
            }
            Stmt::ForIn { name, source, body, pos } => {
                if self.array_window(source) {
                    return self.window_loop(name, source, body, *pos);
                }
                let lent = self.lent_array(source)?;
                let named = lent.is_some();
                let gen = match lent { Some(array) => array, None => self.consume(source)? };
                if let Some(element) = scalar_arrays::is_array(self.g, gen.ty) {
                    return self.array_loop(name, source, (gen, element, named), body, *pos, None);
                }
                if gen.ty != Type::GeneratorInt {
                    return Err(type_err(source.pos,
                        format!("for-in expects an array or Generator<int>, found {}", self.tn(gen.ty))));
                }
                if !generator_forin_safe_body(body) {
                    return Err(Diagnostic::new(*pos, "E_UNSUPPORTED",
                        "generator for-in body has effects requiring exception/cancellation-safe unwinding"));
                }
                // This first slice owns a fresh handle produced by a direct
                // generator call. No aliasing or escaping local handles.
                if !matches!(gen.e, TExpr::Call(_, _)) {
                    return Err(Diagnostic::new(source.pos, "E_GENERATOR_OWNERSHIP",
                        "for-in currently requires a fresh generator call"));
                }
                let handle_slot = self.temp(Type::GeneratorInt, *pos)?;
                self.scopes.push(Vec::new());
                let checked = (|| {
                    let value_slot = self.declare(name, Type::Int, false, *pos)?;
                    let ix_g = self.ix_guard("for-in", Some(source), *pos, 0, &[]);
                    let before = self.enter_loop(body);
                    let (body, ()) = self.looped(body, true, before, *pos, |_| Ok(()))?;
                    self.ix_unguard(ix_g);
                    Ok(TStmt::ForIn { source: gen, handle_slot, value_slot, body })
                })();
                self.pop_scope();
                checked?
            }
            Stmt::Return(_, pos) if self.cleanup_depth > 0 && self.recover_cursor.is_none() => {
                return Err(Diagnostic::new(*pos, "E_UNSUPPORTED",
                    "a defer body cannot return: cleanup must not replace the pending outcome"));
            }
            Stmt::Return(v, pos) => match (v, self.ret) {
                (None, Type::Void) => {
                    if let Some(tr) = self.trace.as_mut() { tr.returned(*pos); }
                    TStmt::Return(None)
                }
                (None, t) => {
                    return Err(Diagnostic::new(
                        *pos,
                        "E_RETURN",
                        format!("return needs a value of type {}", self.tn(t)),
                    ))
                }
                (Some(e), Type::Void) => return Err(type_err(e.pos, "a void fnc cannot return a value")),
                (Some(e), t) => {
                    self.consuming_future = t == Type::FutureInt && matches!(e.kind, ExprKind::Var(_));
                    self.returned_variant = matches!(e.kind, ExprKind::New(..));
                    let v = self.consume_expected(e, t);
                    self.returned_variant = false;
                    self.consuming_future = false;
                    let v = v?;
                    if let (Type::FutureInt, TExpr::Local(slot)) = (v.ty, &v.e) { self.moved.insert(*slot, Some(e.pos)); }
                    if v.ty != t {
                        if matches!(&e.kind, ExprKind::Bool(_) | ExprKind::Int(Some(_)) | ExprKind::Float(_) | ExprKind::Str(_)) {
                            self.project_return_mismatch = Some(e.pos);
                        }
                        return Err(type_err(
                            e.pos,
                            format!("return value has type {} but expected {}", self.tn(v.ty), self.tn(t)),
                        ).type_mismatch(self.tn(t), self.tn(v.ty)));
                    }
                    if let Some(tr) = self.trace.as_mut() { tr.returned(*pos); }
                    TStmt::Return(Some(v))
                }
            },
            Stmt::If { arms, otherwise, pos: if_pos } => {
                // Ownership after the if is the union over arms that can
                // fall through; arms that always return or leave the
                // iteration do not contribute.
                let arm_loans = std::mem::take(&mut self.arm_loans);
                let ended: Vec<u32> = arm_loans.iter().map(|(slot, _)| *slot).collect();
                let mut out = Vec::new();
                let mut after = None;
                // L3 export: each condition runs in a test block; arms and the
                // false path rejoin in a join block (see borrow_export).
                let mut branch = self.trace.as_mut().map(|t| t.branch_begin());
                let mut ix_prior: Vec<u32> = Vec::new();
                for (arm_i, (c, b)) in arms.iter().enumerate() {
                    let c_src = c;
                    let c = self.cond(c, "if")?;
                    if let (Some(t), Some(f)) = (self.trace.as_mut(), branch.as_mut()) { t.arm_begin(f); }
                    let at_cond = self.ownership();
                    // Taken before the body: a nested if numbers its own guards.
                    let guard = self.guard_seq;
                    let ix_g = self.ix_guard(if arm_i == 0 { "if" } else { "elif" }, Some(c_src), *if_pos, arm_i as u32, &ix_prior);
                    let mut body = self.arm(b, &arm_loans)?;
                    if let Some(h) = self.cov_branch(&format!("arm{arm_i}"), c_src.pos, guard) { body.insert(0, h); }
                    self.ix_unguard(ix_g);
                    ix_prior.extend(ix_g);
                    if let (Some(t), Some(f)) = (self.trace.as_mut(), branch.as_mut()) { t.arm_end(f); }
                    if !leaves(&body) { paths::arrive(&mut after, self.ownership()); }
                    self.set_ownership(at_cond);
                    out.push((c, body));
                }
                let other = match otherwise {
                    Some(b) => {
                        let guard = self.guard_seq;
                        let ix_g = self.ix_guard("else", None, *if_pos, ix_prior.len() as u32, &ix_prior);
                        let mut body = self.arm(b, &arm_loans)?;
                        if let Some(h) = self.cov_branch("else", *if_pos, guard) { body.insert(0, h); }
                        self.ix_unguard(ix_g);
                        if !leaves(&body) { paths::arrive(&mut after, self.ownership()); }
                        Some(body)
                    }
                    None => {
                        paths::arrive(&mut after, self.ownership());
                        if let Some(t) = self.trace.as_mut() { t.loans_expired(&ended, *if_pos); }
                        // Coverage: the implicit empty else is its own outcome.
                        self.cov_hit("branch", "else-implicit", *if_pos).map(|h| vec![h])
                    }
                };
                if let (Some(t), Some(f)) = (self.trace.as_mut(), branch.take()) {
                    t.branch_end(f);
                    t.loans_ended_in_arms(&ended);
                }
                self.continue_from(after);
                for slot in &ended { self.loans.remove(slot); }
                TStmt::If(out, other)
            }
            Stmt::While { cond, body, pos } => {
                self.check_cooperative_loop_loan(*pos)?;
                let depth = self.scopes.len();
                if let Some(t) = self.trace.as_mut() { t.loop_begin(depth); }
                let before = self.enter_loop(body);
                let c = self.repeated_cond(cond, "while")?;
                self.check_cooperative_loop_loan(*pos)?;
                if let Some(t) = self.trace.as_mut() { t.loop_body_begin(true); }
                let ix_g = self.ix_guard("while", Some(cond), cond.pos, 0, &[]);
                let (body, ()) = self.looped(body, true, before, *pos, |_| Ok(()))?;
                self.ix_unguard(ix_g);
                if let Some(t) = self.trace.as_mut() { t.loop_end(); }
                TStmt::Loop {
                    cond: Some(c),
                    body,
                    update: Vec::new(),
                }
            }
            Stmt::Loop { body, pos } => {
                self.check_cooperative_loop_loan(*pos)?;
                let depth = self.scopes.len();
                if let Some(t) = self.trace.as_mut() {
                    t.loop_begin(depth);
                    t.loop_body_begin(false);
                }
                let before = self.enter_loop(body);
                let (body, ()) = self.looped(body, false, before, *pos, |_| Ok(()))?;
                if let Some(t) = self.trace.as_mut() { t.loop_end(); }
                TStmt::Loop {
                    cond: None,
                    body,
                    update: Vec::new(),
                }
            }
            Stmt::For {
                init, cond, update, body, pos
            } => {
                self.scopes.push(Vec::new());
                let r = (|| {
                    let mut out = Vec::new();
                    if let Some(i) = init {
                        let hit = self.cov_stmt(i);
                        let init = self.stmt(i)?;
                        out.extend(hit);
                        out.push(init);
                    }
                    self.check_cooperative_loop_loan(*pos)?;
                    // The initializer executes once. By contrast the
                    // condition and update are re-evaluated every iteration,
                    // including after continue; they must not transfer
                    // locals allocated before the loop's repeated region.
                    let repeated_floor = self.nparams + self.locals.len() as u32;
                    let depth = self.scopes.len();
                    if let Some(t) = self.trace.as_mut() { t.loop_begin(depth); }
                    let before = self.enter_loop(body);
                    let c = match cond {
                        Some(c) => Some(self.repeated_cond(c, "for")?),
                        None => None,
                    };
                    self.check_cooperative_loop_loan(*pos)?;
                    if let Some(t) = self.trace.as_mut() { t.loop_body_begin(c.is_some()); }
                    let ix_g = match cond { Some(cc) => self.ix_guard("for", Some(cc), cc.pos, 0, &[]), None => None };
                    let (b, u) = self.looped(body, c.is_some(), before, *pos, |cx| {
                        cx.ix_unguard(ix_g);
                        if let Some(t) = cx.trace.as_mut() {
                            // Back-edges run through the update block (also after continue).
                            t.loop_update_begin();
                        }
                        cx.loop_floors.push(repeated_floor);
                        let checked = match update {
                            Some(u) => {
                                let hit = cx.cov_stmt(u);
                                cx.stmt(u).map(|u| hit.into_iter().chain([u]).collect())
                            }
                            None => Ok(Vec::new()),
                        };
                        cx.loop_floors.pop();
                        checked
                    })?;
                    self.check_cooperative_loop_loan(*pos)?;
                    if let Some(t) = self.trace.as_mut() { t.loop_end(); }
                    out.push(TStmt::Loop {
                        cond: c,
                        body: b,
                        update: u,
                    });
                    Ok(TStmt::Block(out))
                })();
                self.pop_scope();
                r?
            }
            Stmt::Break(pos) | Stmt::Continue(pos) => {
                if self.loops == 0 {
                    let w = if matches!(s, Stmt::Break(_)) { "break" } else { "continue" };
                    return Err(Diagnostic::new(
                        *pos,
                        "E_LOOP",
                        format!("'{w}' may only appear inside loop, while or for"),
                    ));
                }
                if let Some(depth) = self.trace.as_ref().and_then(|t| t.loop_body_depth()) {
                    // Locals of the loop body still open at the jump are
                    // released on this edge, innermost last.
                    let locals: Vec<(u32, bool)> = self.scopes[depth.min(self.scopes.len())..]
                        .iter()
                        .flatten()
                        .map(|l| (l.slot, self.moved.contains_key(&l.slot)))
                        .collect();
                    if let Some(t) = self.trace.as_mut() {
                        t.loop_jump(matches!(s, Stmt::Break(_)), &locals, *pos);
                    }
                }
                // Owners made inside the loop are out of scope on this edge.
                let leaving = self.ownership_outside(self.loop_floors.last().copied().unwrap_or(0));
                let edges = self.loop_edges.last_mut().expect("the loop around this jump");
                if matches!(s, Stmt::Break(_)) {
                    paths::arrive(&mut edges.after, leaving);
                    TStmt::Break
                } else {
                    paths::arrive(&mut edges.next, leaving);
                    TStmt::Continue
                }
            }
            Stmt::Block(b) => TStmt::Block(self.scoped(b)?),
            Stmt::Match { subject, arms, pos } => self.match_stmt(subject, arms, *pos)?,
        })
    }

    fn telemetry_scope(&mut self, operation: &str, alias: &str, body: &[Stmt], pos: Pos) -> R<TStmt> {
        self.unwind_frame(pos, "using telemetry.span")?;
        if self.lookup(alias).is_some() || self.telemetry_aliases.iter().any(|a| a == alias)
            || alias == "self"
        {
            return Err(Diagnostic::new(pos, "E_TELEMETRY_ALIAS",
                format!("span alias '{alias}' shadows an active binding")));
        }

        let token = self.temp(Type::Int, pos)?;
        let saved = self.temp(Type::Bool, pos)?;
        let (offset, len) = self.string(operation, pos)?;
        self.imports.extend([Import::TraceSpanBegin, Import::TraceSpanEnd]);
        // The existing finally lowering cannot branch out of a protected
        // region to an enclosing loop. Loops inside the scope remain valid.
        let loops = std::mem::replace(&mut self.loops, 0);
        self.telemetry_aliases.push(alias.to_owned());
        let body = self.scoped(body);
        self.telemetry_aliases.pop();
        self.loops = loops;

        // Begin before entering the unwind region, then reuse the same
        // return/throw/raise cleanup path as an ordinary verified finally.
        Ok(TStmt::Block(vec![
            TStmt::Set(token, TE { e: TExpr::TraceSpanBegin { offset, len }, ty: Type::Int }),
            TStmt::Try {
                saved,
                body: body?,
                catch: None,
                finally: Some(vec![TStmt::Expr(TE {
                    e: TExpr::TraceSpanEnd { token }, ty: Type::Void,
                })]),
                pos,
            },
        ]))
    }

    /// `match`: the subject is evaluated once into a temp; arms are tried in
    /// source order; a guard runs only after its pattern matched. The checker
    /// rejects unreachable arms and requires exhaustiveness (Java reference:
    /// "unreachable match arm", "non-exhaustive match").
    fn match_stmt(&mut self, subject: &Expr, arms: &[MatchArm], pos: Pos) -> R<TStmt> {
        let arm_loans = std::mem::take(&mut self.arm_loans);
        let checked = self.match_arms(subject, arms, &arm_loans, pos);
        for (slot, _) in &arm_loans { self.loans.remove(slot); }
        checked
    }

    fn match_arms(&mut self, subject: &Expr, arms: &[MatchArm], arm_loans: &[(u32, String)], pos: Pos) -> R<TStmt> {
        let subj = self.value(subject)?;
        let sty = subj.ty;
        // Expand only the parser-owned approval arm before ordinary match
        // checking. The subject is already checked once, and the existing
        // match lowering evaluates it once into a temp. Ordinary Return
        // checking handles type compatibility, ownership and cleanup.
        let lowered;
        let arms = if let Some(MatchArm {
            pattern: Pattern::Approval { binding, selectors }, ..
        }) = arms.first() {
            let mut a = arms.to_vec();
            let (pattern, guard) = Self::conditional_approval(sty, binding, selectors.as_ref(), pos)?;
            a[0].pattern = pattern;
            a[0].guard = guard;
            lowered = a;
            lowered.as_slice()
        } else { arms };
        if matches!(sty, Type::OptionInt | Type::OptionStr | Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) | Type::OptionResultIntStr | Type::Data(_)) {
            return self.match_adt(subj, None, arms, arm_loans, pos);
        }
        if self.g.data.of(sty).is_some() {
            let lender = self.match_lender(subject, &subj)?;
            return self.match_adt(subj, lender, arms, arm_loans, pos);
        }
        if !matches!(sty, Type::Int | Type::Bool | Type::Enum(_) | Type::Float | Type::Str) {
            return Err(Diagnostic::new(
                subject.pos,
                "E_UNSUPPORTED",
                format!("matching a {} value is not supported by the browser compiler yet", self.tn(sty)),
            ));
        }
        let tmp = self.temp(sty, pos)?;
        let get = || TE {
            e: TExpr::Local(tmp),
            ty: sty,
        };
        let variants = match sty {
            Type::Enum(e) => self.g.enums[e as usize].variants.len(),
            Type::Bool => 2,
            _ => usize::MAX,
        };
        let mut seen: BTreeSet<i64> = BTreeSet::new();
        let mut covered = false;
        let mut out = Vec::new();
        // Pattern bindings used by guards must be initialized before the
        // guard condition executes. Pure scalar handles are copied from the
        // once-evaluated subject, and remain lexically scoped to their arms.
        // These initializations must precede TStmt::If, whose conditions
        // run before any branch body. Do not use this for ADT payloads:
        // their reads require a proven matching variant tag.
        let mut match_setup = vec![TStmt::Set(tmp, subj)];
        let preserve_origins = arms.iter().all(|arm| arm.guard.is_none());
        let mut after = None;
        for (i, arm) in arms.iter().enumerate() {
            if covered {
                return Err(Diagnostic::new(
                    arm.pos,
                    "E_MATCH",
                    format!("unreachable match arm {}: earlier arms already match every value", i + 1),
                ));
            }
            // (pattern test, literal key for reachability, binding name)
            let (test, keys, bind): (Option<TE>, Option<Vec<i64>>, Option<&str>) = match &arm.pattern {
                Pattern::Approval { .. } => return Err(Diagnostic::new(arm.pos, "E_MATCH",
                    "conditional return marker outside its checked match")),
                Pattern::Wild => (None, None, None),
                Pattern::Bind(n) => (None, None, Some(n.as_str())),
                Pattern::Int(v) => {
                    if sty != Type::Int {
                        return Err(type_err(arm.pos, format!("int pattern cannot match a {} value", self.tn(sty))));
                    }
                    let lit = TE {
                        e: TExpr::I64(*v),
                        ty: Type::Int,
                    };
                    (
                        Some(TE {
                            e: TExpr::Bin(BinOp::Eq, Box::new(get()), Box::new(lit)),
                            ty: Type::Bool,
                        }),
                        Some(vec![*v]),
                        None,
                    )
                }
                Pattern::ConstSet { ints, bools, types } => {
                    if types.contains(&sty) {
                        (None, None, None)
                    } else {
                        let literals: Vec<TE> = match sty {
                            Type::Int => ints.iter().map(|v| TE { e: TExpr::I64(*v), ty: sty }).collect(),
                            Type::Bool => bools.iter().map(|v| TE { e: TExpr::Bool(*v), ty: sty }).collect(),
                            _ => Vec::new(),
                        };
                        if literals.is_empty() {
                            return Err(Diagnostic::new(arm.pos, "E_MATCH", "stored pattern set has no alternative for subject"));
                        }
                        let keys = if sty == Type::Int { ints.clone() } else { bools.iter().map(|b| i64::from(*b)).collect() };
                        let mut test = TE { e: TExpr::Bool(false), ty: Type::Bool };
                        for lit in literals.into_iter().rev() {
                            let eq = TE { e: TExpr::Bin(BinOp::Eq, Box::new(get()), Box::new(lit)), ty: Type::Bool };
                            test = TE { e: TExpr::Ternary(Box::new(eq),
                                Box::new(TE { e: TExpr::Bool(true), ty: Type::Bool }), Box::new(test)), ty: Type::Bool };
                        }
                        (Some(test), Some(keys), None)
                    }
                }
                Pattern::StaticTypes(types) => {
                    if !types.contains(&sty) {
                        return Err(Diagnostic::new(arm.pos, "E_MATCH",
                            "unreachable type arm: subject has no listed static scalar type"));
                    }
                    // A proven static type test covers the whole subject domain,
                    // but a guard may still fail. No value conversion occurs.
                    (None, None, None)
                }
                Pattern::InInts(values) => {
                    if sty != Type::Int {
                        return Err(type_err(arm.pos, "int membership requires an int subject"));
                    }
                    if values.is_empty() || values.len() > 64 {
                        return Err(Diagnostic::new(arm.pos, "E_MATCH", "invalid membership list size"));
                    }
                    // Reuse the once-evaluated scrutinee. For sufficiently
                    // large bounded groups, encode membership by absolute
                    // residue modulo 128. Signed bounds make residues injective;
                    // no checked subtraction, guest array or allocation.
                    // Retain the original comparison chain for other groups.
                    let lo = *values.iter().min().unwrap();
                    let hi = *values.iter().max().unwrap();
                    let span = (hi as u64).wrapping_sub(lo as u64);
                    let test = if values.len() >= 8 && span < 128 {
                        let mut words = [0u64; 2];
                        for &value in values {
                            let residue = (value as u64 & 127) as usize;
                            words[residue >> 6] |= 1u64 << (residue & 63);
                        }
                        let lit = |v: i64| TE { e: TExpr::I64(v), ty: Type::Int };
                        let bin = |op, a: TE, b: TE, ty| TE {
                            e: TExpr::Bin(op, Box::new(a), Box::new(b)), ty
                        };
                        let choose = |c: TE, a: TE, b: TE, ty| TE {
                            e: TExpr::Ternary(Box::new(c), Box::new(a), Box::new(b)), ty
                        };
                        let miss = || TE { e: TExpr::Bool(false), ty: Type::Bool };
                        let low_word = bin(BinOp::Eq,
                            bin(BinOp::BitAnd, get(), lit(64), Type::Int),
                            lit(0), Type::Bool);
                        let word = choose(low_word, lit(words[0] as i64),
                            lit(words[1] as i64), Type::Int);
                        let distance = bin(BinOp::BitAnd, get(), lit(63), Type::Int);
                        let shifted = bin(BinOp::LShr, word, distance, Type::Int);
                        let hit = bin(BinOp::Eq,
                            bin(BinOp::BitAnd, shifted, lit(1), Type::Int),
                            lit(1), Type::Bool);
                        choose(bin(BinOp::Ge, get(), lit(lo), Type::Bool),
                            choose(bin(BinOp::Le, get(), lit(hi), Type::Bool),
                                hit, miss(), Type::Bool),
                            miss(), Type::Bool)
                    } else {
                        let mut test = TE { e: TExpr::Bool(false), ty: Type::Bool };
                        for v in values.iter().rev() {
                            let eq = TE {
                                e: TExpr::Bin(BinOp::Eq, Box::new(get()),
                                    Box::new(TE { e: TExpr::I64(*v), ty: Type::Int })),
                                ty: Type::Bool,
                            };
                            test = TE {
                                e: TExpr::Ternary(Box::new(eq),
                                    Box::new(TE { e: TExpr::Bool(true), ty: Type::Bool }),
                                    Box::new(test)),
                                ty: Type::Bool,
                            };
                        }
                        test
                    };
                    (Some(test), Some(values.clone()), None)
                }
                Pattern::Bool(b) => {
                    if sty != Type::Bool {
                        return Err(type_err(arm.pos, format!("bool pattern cannot match a {} value", self.tn(sty))));
                    }
                    let lit = TE {
                        e: TExpr::Bool(*b),
                        ty: Type::Bool,
                    };
                    (
                        Some(TE {
                            e: TExpr::Bin(BinOp::Eq, Box::new(get()), Box::new(lit)),
                            ty: Type::Bool,
                        }),
                        Some(vec![*b as i64]),
                        None,
                    )
                }
                Pattern::Adt(name, _) => return Err(type_err(arm.pos,
                    format!("ADT pattern '{name}' cannot match a {}", self.tn(sty)))),
                Pattern::Variant(..) | Pattern::Fields { .. } => {
                    let (en, var) = self.variant_of(&arm.pattern, sty, arm.pos)?;
                    let ev = self.enum_value(&en, &var, arm.pos, arm.pos)?;
                    if ev.ty != sty {
                        return Err(type_err(
                            arm.pos,
                            format!(
                                "pattern {en}.{var} has type {} but the subject has type {}",
                                self.tn(ev.ty),
                                self.tn(sty)
                            ),
                        ));
                    }
                    let ord = match ev.e {
                        TExpr::EnumVal(o) => o as i64,
                        _ => unreachable!("enum_value yields an ordinal"),
                    };
                    (
                        Some(TE {
                            e: TExpr::Bin(BinOp::Eq, Box::new(get()), Box::new(ev)),
                            ty: Type::Bool,
                        }),
                        Some(vec![ord]),
                        None,
                    )
                }
            };
            if let Some(keys) = &keys {
                if keys.iter().all(|k| seen.contains(k)) {
                    return Err(Diagnostic::new(
                        arm.pos,
                        "E_MATCH",
                        format!(
                            "unreachable match arm {}: an earlier arm already matches every value accepted by it",
                            i + 1
                        ),
                    ));
                }
            }
            self.scopes.push(Vec::new());
            let floor = self.next_slot();
            let r = (|| -> R<(TE, Vec<TStmt>)> {
                let mut body = Vec::new();
                if let Some(n) = bind {
                    let slot = self.declare(n, sty, false, arm.pos)?;
                    let assignment = TStmt::Set(slot, get());
                    if arm.guard.is_some() {
                        // A guard reads its arm-local binding in the If
                        // condition, before any arm body is reached.
                        match_setup.push(assignment);
                    } else {
                        body.push(assignment);
                    }
                }
                let guard = match &arm.guard {
                    Some(g) => Some(self.cond(g, "match guard")?),
                    None => None,
                };
                let at_arm = self.ownership();
                body.extend(self.arm_stmts(&arm.body, arm_loans)?);
                if !leaves(&body) { paths::arrive(&mut after, self.ownership_outside(floor)); }
                self.set_ownership(at_arm);
                let truth = TE {
                    e: TExpr::Bool(true),
                    ty: Type::Bool,
                };
                let cond = match (test, guard) {
                    (None, None) => truth,
                    (Some(t), None) => t,
                    (None, Some(g)) => g,
                    // the guard must not run when the pattern fails
                    (Some(t), Some(g)) => TE {
                        e: TExpr::Ternary(
                            Box::new(t),
                            Box::new(g),
                            Box::new(TE {
                                e: TExpr::Bool(false),
                                ty: Type::Bool,
                            }),
                        ),
                        ty: Type::Bool,
                    },
                };
                Ok((cond, body))
            })();
            self.pop_scope();
            let (cond, body) = r?;
            if arm.guard.is_none() {
                match keys {
                    Some(keys) => {
                        seen.extend(keys);
                        if seen.len() == variants {
                            covered = true;
                        }
                    }
                    None => covered = true,
                }
            }
            out.push((cond, body));
        }
        if !covered {
            return Err(Diagnostic::new(
                pos,
                "E_MATCH",
                format!(
                    "non-exhaustive match for {}; add an unguarded 'on _ -> {{ ... }}' arm or cover every provable case",
                    self.tn(sty)
                ),
            ));
        }
        self.continue_from(after);
        // Guard effects are conditional on pattern selection. Until their CFG
        // is independently qualified, retain denial without exact provenance.
        if !preserve_origins { self.moved.values_mut().for_each(|origin| *origin = None); }
        match_setup.push(TStmt::If(out, Some(vec![TStmt::Unreachable])));
        Ok(TStmt::Block(match_setup))
    }


    /// Resolve approval using the static carrier type, not payload
    /// truthiness or integer/boolean coercion. Use the ordinary match
    /// predicate and payload binding path, so inactive payloads are unread.
    fn conditional_approval(sty: Type, binding: &str,
        selectors: Option<&(Vec<i64>, Vec<bool>)>, pos: Pos) -> R<(Pattern, Option<Expr>)> {
        let var = || Expr { kind: ExprKind::Var(binding.to_owned()), pos };
        let int = |n: i64| {
            let magnitude = if n == i64::MIN { None } else { Some(n.unsigned_abs()) };
            let literal = Expr { kind: ExprKind::Int(magnitude), pos };
            if n < 0 {
                Expr { kind: ExprKind::Unary(UnOp::Neg, Box::new(literal)), pos }
            } else { literal }
        };
        let boolean = |b| Expr { kind: ExprKind::Bool(b), pos };
        let compare = |op, rhs| Expr {
            kind: ExprKind::Binary(op, Box::new(var()), Box::new(rhs)), pos
        };
        let scalar = |guard| Ok((Pattern::Bind(binding.to_owned()), Some(guard)));
        if let Some((ints, bools)) = selectors {
            let literals: Vec<Expr> = match sty {
                Type::Int if !ints.is_empty() && bools.is_empty() =>
                    ints.iter().map(|n| int(*n)).collect(),
                Type::Bool if !bools.is_empty() && ints.is_empty() =>
                    bools.iter().map(|b| boolean(*b)).collect(),
                _ => return Err(type_err(pos,
                    "conditional return selectors must match the exact static scalar operand type")),
            };
            // A balanced reduction is unnecessary at the bounded 64-item
            // selector limit; every comparison reads the same typed local.
            // Build the guard as a balanced tree to keep checker depth small.
            let mut layer: Vec<Expr> = literals.into_iter().map(|v| compare(BinOp::Eq, v)).collect();
            while layer.len() > 1 {
                let mut next = Vec::new();
                let mut items = layer.into_iter();
                while let Some(a) = items.next() {
                    next.push(if let Some(b) = items.next() {
                        Expr { kind: ExprKind::Binary(BinOp::Or, Box::new(a), Box::new(b)), pos }
                    } else { a });
                }
                layer = next;
            }
            return scalar(layer.pop().expect("nonempty checked selector set"));
        }
        match sty {
            Type::Bool => scalar(var()),
            Type::Int => scalar(compare(BinOp::Ne, int(0))),
            Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr =>
                Ok((Pattern::Adt("Some".into(), Some(binding.into())), None)),
            Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) =>
                Ok((Pattern::Adt("Ok".into(), Some(binding.into())), None)),
            _ => Err(type_err(pos, "conditional return requires bool, int or an admitted Option/Result carrier")),
        }
    }

    /// Check a concrete tagged ADT match. Only v1 profiles are admitted:
    /// Option<int> and Result<int,string>. Each variant has a unique tag;
    /// the payload read occurs only inside its matching guarded arm.
    fn match_adt(&mut self, subj: TE, lender: Option<u32>, arms: &[MatchArm], arm_loans: &[(u32, String)], pos: Pos) -> R<TStmt> {
        let sty = subj.ty;
        let tmp = self.temp(sty, pos)?;
        let get = || TE { e: TExpr::Local(tmp), ty: sty };
        let variants = self.g.data.of(sty).map_or(2, |made| made.fields().len());
        let mut seen: BTreeSet<i64> = BTreeSet::new();
        let mut covered = false;
        // A value-returning exhaustive match is a definite function exit.
        // Non-returning statement matches must retain normal continuation.
        let mut all_exiting = true;
        // A previous arm's successful body must suppress every later arm.
        // Keep dispatch linear in the number of cases; do not hoist payload
        // reads for later candidates ahead of first-match selection.
        let selected = self.temp(Type::Bool, pos)?;
        let not_selected = || TE {
            e: TExpr::Not(Box::new(TE {
                e: TExpr::Local(selected),
                ty: Type::Bool,
            })),
            ty: Type::Bool,
        };
        let mut out = vec![
            TStmt::Set(tmp, subj),
            TStmt::Set(selected, TE { e: TExpr::Bool(false), ty: Type::Bool }),
        ];
        let preserve_origins = arms.iter().all(|arm| arm.guard.is_none());
        let mut after = None;
        for (i, arm) in arms.iter().enumerate() {
            if covered {
                return Err(Diagnostic::new(arm.pos, "E_MATCH",
                    format!("unreachable match arm {}: prior arms cover every variant", i + 1)));
            }
            let mut fields: Vec<(&str, Type, u32)> = Vec::new();
            let (key, payload_name, payload_ty) = match &arm.pattern {
                Pattern::Wild => (None, None, None),
                Pattern::Bind(n) => (None, Some(n.as_str()), Some(sty)),
                Pattern::Variant(..) | Pattern::Fields { .. } if self.g.data.of(sty).is_some() => {
                    let (tag, bound) = self.variant_fields(&arm.pattern, sty, arm.pos)?;
                    fields = bound;
                    (Some(tag), None, None)
                }
                Pattern::Adt(name, bind) => {
                    let (tag, needed) = match (sty, name.as_str()) {
                        (Type::ResultIntStr, "Ok") => (0, Some(Type::Int)),
                        (Type::ResultIntStr, "Err") => (1, Some(Type::Str)),
                        (Type::ResultIntInt, "Ok") => (0, Some(Type::Int)),
                        (Type::ResultIntInt, "Err") => (1, Some(Type::Int)),
                        (Type::ResultError(ok), "Ok") => (0, Some(ok.ty()).filter(|ty| *ty != Type::Void)),
                        (Type::ResultError(_), "Err") => (1, Some(Type::Error)),
                        (Type::OptionInt | Type::OptionStr, "None") => (0, None),
                        (Type::OptionInt, "Some") => (1, Some(Type::Int)),
                        (Type::OptionStr, "Some") => (1, Some(Type::Str)),
                        (Type::OptionResultIntStr, "None") => (0, None),
                        (Type::OptionResultIntStr, "Some") => (1, Some(Type::ResultIntStr)),
                        _ => return Err(type_err(arm.pos,
                            format!("variant '{name}' is not part of {}", self.tn(sty)))),
                    };
                    // A tagged variant can be tested without extracting its
                    // payload: Ok() / Err() / Some() and their (_) spellings.
                    // Only *binding* a non-existent payload is an arity error.
                    // No implicit 'value' or 'error' local is manufactured.
                    if needed.is_none() && bind.is_some() {
                        return Err(Diagnostic::new(arm.pos, "E_ARITY",
                            format!("pattern '{name}' has no payload to bind")));
                    }
                    (Some(tag), bind.as_deref(), needed)
                }
                _ => return Err(type_err(arm.pos,
                    format!("pattern is not a variant of {}", self.tn(sty)))),
            };
            if key.is_some_and(|tag| seen.contains(&tag)) {
                return Err(Diagnostic::new(arm.pos, "E_MATCH",
                    format!("unreachable match arm {}: variant already covered", i + 1)));
            }
            let test = key.map(|tag| TE {
                e: TExpr::AdtIs { obj: Box::new(get()), tag: tag as u32 },
                ty: Type::Bool,
            });
            self.scopes.push(Vec::new());
            let floor = self.next_slot();
            let r = (|| -> R<(TE, Vec<TStmt>)> {
                let mut candidate_body = Vec::new();
                if let Some(name) = payload_name {
                    let ty = payload_ty.expect("the pattern binds a value");
                    let slot = self.declare(name, ty, false, arm.pos)?;
                    let value = if key.is_none() {
                        get()
                    } else {
                        TE { e: TExpr::AdtPayload(Box::new(get())), ty }
                    };
                    // Binding takes place only when this candidate is reached
                    // and its variant was confirmed by the outer If. Guarded
                    // values must be available *before* the guard is called.
                    candidate_body.push(TStmt::Set(slot, value));
                    if matches!(ty, Type::Class(_)) { self.bind_owned_field(slot, lender); }
                }
                for (name, ty, index) in &fields {
                    let slot = self.declare(name, *ty, false, arm.pos)?;
                    candidate_body.push(TStmt::Set(slot, TE { e: TExpr::DataField(Box::new(get()), *index), ty: *ty }));
                    if matches!(ty, Type::Class(_)) { self.bind_owned_field(slot, lender); }
                }
                let before_guard = self.moved.clone();
                let guard = match &arm.guard {
                    Some(g) => Some(self.cond(g, "match guard")?),
                    None => None,
                };
                if matches!(sty, Type::Class(_)) && self.moved != before_guard {
                    return Err(Diagnostic::new(arm.pos, "E_OWNERSHIP", "'when' cannot take a value, because a later arm may need it"));
                }
                let at_arm = self.ownership();
                let checked_body = self.arm_stmts(&arm.body, arm_loans)?;
                let exits = returns(&checked_body);
                all_exiting &= exits;
                if !leaves(&checked_body) { paths::arrive(&mut after, self.ownership_outside(floor)); }
                self.set_ownership(at_arm);
                let mut chosen_body = vec![TStmt::Set(selected, TE {
                    e: TExpr::Bool(true),
                    ty: Type::Bool,
                })];
                chosen_body.extend(checked_body);
                if let Some(g) = guard {
                    // A failed guard leaves 'selected' false so the next arm
                    // is tried. A successful guard selects before entering a
                    // possibly non-returning body.
                    candidate_body.push(TStmt::If(vec![(g, chosen_body)], None));
                } else {
                    candidate_body.extend(chosen_body);
                }
                let cond = match test {
                    None => not_selected(),
                    Some(tag_test) => TE {
                        e: TExpr::Ternary(
                            Box::new(not_selected()),
                            Box::new(tag_test),
                            Box::new(TE { e: TExpr::Bool(false), ty: Type::Bool }),
                        ),
                        ty: Type::Bool,
                    },
                };
                Ok((cond, candidate_body))
            })();
            self.pop_scope();
            let (cond, body) = r?;
            if arm.guard.is_none() {
                match key {
                    Some(k) => {
                        seen.insert(k);
                        if seen.len() == variants { covered = true; }
                    }
                    None => covered = true,
                }
            }
            out.push(TStmt::If(vec![(cond, body)], None));
        }
        if !covered {
            return Err(Diagnostic::new(pos, "E_MATCH",
                format!("non-exhaustive match for {}; cover {} or use on _", self.tn(sty),
                    if variants == 2 { "both variants" } else { "every variant" })));
        }
        self.continue_from(after);
        // Guard effects are conditional on pattern selection. Until their CFG
        // is independently qualified, retain denial without exact provenance.
        if !preserve_origins { self.moved.values_mut().for_each(|origin| *origin = None); }
        // The static exhaustiveness proof guarantees selection.  When
        // every chosen arm definitely exits, reaching the end is impossible,
        // and the unconditional trap also preserves the function-level
        // definite-return proof.  Otherwise, successful statement arms must
        // continue after the match; trap only if no arm was selected.
        if all_exiting {
            out.push(TStmt::Unreachable);
        } else {
            out.push(TStmt::If(
                vec![(not_selected(), vec![TStmt::Unreachable])],
                None,
            ));
        }
        Ok(TStmt::Block(out))
    }

    // The canonical wire can represent a root access for a scalar field only
    // when its authority comes from the owner or a whole-object loan. The
    // projected-loan producer already marks its whole function unavailable.
    fn can_export_field_write(&self, target: &Expr, field: &str) -> bool {
        let ExprKind::Var(name) = &target.kind else { return false; };
        let Some(local) = self.lookup(name) else { return false; };
        let Type::Class(class) = local.ty else { return false; };
        if self.borrowed_slots.contains(&local.slot)
            && self.loans.get(&local.slot).is_none_or(|loan| loan.field.is_some())
        {
            return false;
        }
        let class = &self.g.classes[class as usize];
        !class.name.starts_with("__atto_tuple_private_")
            && class.fields.iter().any(|candidate| {
                candidate.name == field
                    && candidate.visibility != FieldVisibility::Private
                    && candidate.mode != FieldMode::ActorState
                    && candidate.binding.rebindable()
                    && matches!(candidate.ty,
                        Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_))
            })
    }

    /// Why an assignment to `name` cannot be exported as one canonical
    /// `Write`, or `None` when it can: a scalar local that still holds its
    /// value and has no loan. Giving a moved, dropped or class binding a new
    /// value starts a new owner, which the exporter does not express yet.
    fn assign_outside_profile(&self, name: &str) -> Option<&'static str> {
        let local = self.lookup(name)?;
        let slot = local.slot;
        if !is_copy_scalar(local.ty) {
            return Some("reassignment of a binding that owns its value");
        }
        if self.moved.contains_key(&slot) {
            return Some("reassignment after the binding was moved or dropped");
        }
        if self.mutable_field_aliases.contains(&slot) || self.shared_handles.contains(&slot)
            || self.borrowed_slots.contains(&slot) || self.loans.contains_key(&slot)
            || self.loans.values().any(|loan| loan.owner == slot)
        {
            return Some("reassignment of a loaned binding or an alias");
        }
        None
    }

    fn field_assign(&mut self, target: &Expr, field: &str, value: &Expr, pos: Pos) -> R<TStmt> {
        if self.trace.as_ref().is_some_and(|trace| trace.active())
            && !self.can_export_field_write(target, field)
        {
            if let Some(tr) = self.trace.as_mut() {
                tr.unavailable("field assignment requires unsupported place provenance");
            }
        }
        if let ExprKind::Var(name) = &target.kind {
            if let Some(local) = self.lookup(name) {
                if self.shared_handles.contains(&local.slot) {
                    return Err(Diagnostic::new(pos, "E_SHARED_MUTATION",
                        "cannot write through a frozen shared handle"));
                }
                if self.borrowed_slots.contains(&local.slot) && !self.loans.contains_key(&local.slot) {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "cannot mutate through an expired borrowed class alias"));
                }
                if let Some(loan) = self.loans.get(&local.slot).copied() {
                    if !loan.mutable {
                        let slot = local.slot;
                        if let Some(tr) = self.trace.as_mut() {
                            tr.field_write(slot, true, pos);
                        }
                        return Err(Diagnostic::new(pos, "E_BORROW", "shared borrow cannot mutate a field"));
                    }
                    let Type::Class(c) = local.ty else { unreachable!("tracked loans must be class typed") };
                    let class = &self.g.classes[c as usize];
                    if class.name.starts_with("__atto_tuple_private_") {
                        return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                            "tuple root elements cannot be mutated through a class loan"));
                    }
                    let f = class.fields.iter().find(|f| f.name == field).ok_or_else(||
                        Diagnostic::new(pos, "E_UNBOUND", format!("class '{}' has no field '{field}'", class.name)))?;
                    if f.visibility == FieldVisibility::Private && self.inside_class() != Some(c) {
                        return Err(Diagnostic::new(pos, "E_PRIVATE", "cannot mutate private field outside its class"));
                    }
                    // A borrowed ordinary class handle is not a checked
                    // state-container lease: never lower protected state as
                    // an unrestricted FieldSet from this alternate path.
                    if f.mode == FieldMode::ActorState {
                        return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                            "protected state requires the checked critical-write lease"));
                    }
                    if !f.binding.rebindable() {
                        return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                            "cannot reassign val/final/const field through borrow! mut"));
                    }
                    let (slot, offset, fty) = (local.slot, f.slot, f.ty);
                    // A class-valued field write would install an untracked owned
                    // handle through an alias. Lower only copyable field storage.
                    if !matches!(fty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)) {
                        return Err(Diagnostic::new(pos, "E_BORROW",
                            "borrow! mut does not yet admit fields requiring owned-handle transfer"));
                    }
                    let checked = self.consume_expected(value, fty)?;
                    if checked.ty != fty { return Err(type_err(value.pos, "borrowed field assignment type mismatch")); }
                    if let Some(tr) = self.trace.as_mut() {
                        tr.field_write(slot, true, pos);
                    }
                    return Ok(TStmt::FieldSet { obj: TE { e: TExpr::Local(slot), ty: Type::Class(c) },
                        offset, ty: fty, value: checked });
                }
            }
        }
        // Unique, directly created class owners may mutate an independent
        // scalar let-field without invalidating a live loan of a sibling.
        // General aliases, protected state and reference-valued fields are
        // not admitted by this bounded browser/guest implementation.
        if let ExprKind::Var(name) = &target.kind {
            if let Some((slot, Type::Class(c), writable_referent)) =
                self.lookup(name).map(|l| (l.slot, l.ty, l.permissions.can_write_referent())) {
                if self.loans.contains_key(&slot) {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "cannot mutate a field through a readonly borrowed handle"));
                }
                if self.moved.contains_key(&slot) {
                    if let Some(tr) = self.trace.as_mut() { tr.field_write(slot, false, pos); }
                    return Err(Diagnostic::new(pos, "E_MOVED",
                        "cannot mutate a field of a moved owner"));
                }
                // A live whole-owner loan independently denies every field write.
                // Keep specific borrow diagnostics ahead of write authority checks.
                if self.loans.values().any(|loan| loan.owner == slot && loan.field.is_none()) {
                    // Export the attempted write before the rejection (#968).
                    if let Some(tr) = self.trace.as_mut() { tr.field_write(slot, false, pos); }
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "cannot write a field overlapping an active whole-owner loan"));
                }
                if self.read_only_params.contains(&slot) {
                    return Err(receives::read_only_param(pos));
                }
                // Parameter modes have separate ownership diagnostics. A parameter
                // that is both retained and written must still fail the check below.
                if slot >= self.nparams && cfg!(feature = "local-owner-permissions") && !writable_referent {
                    return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                        "direct class field writes require a 'val', 'const mut' or 'let mut' binding"));
                }
                if !writable_referent || !self.fresh_class_roots.contains(&slot) {
                    return Err(Diagnostic::new(pos, "E_OWNERSHIP",
                        "direct class writes require a mutable binding of a proven-unique direct-new class owner"));
                }
                let class = &self.g.classes[c as usize];
                if class.name.starts_with("__atto_tuple_private_") {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "tuple root fields require separate provenance"));
                }
                let f = class.fields.iter().find(|f| f.name == field).ok_or_else(||
                    Diagnostic::new(pos, "E_UNBOUND",
                        format!("class '{}' has no field '{field}'", class.name)))?;
                if f.visibility == FieldVisibility::Private && self.inside_class() != Some(c) {
                    return Err(Diagnostic::new(pos, "E_PRIVATE",
                        "cannot mutate a private class field outside its class"));
                }
                if f.mode == FieldMode::ActorState {
                    return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                        "protected state requires the checked critical-write lease"));
                }
                if !f.binding.rebindable() {
                    return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                        "cannot reassign val/final/const field"));
                }
                let (offset, fty) = (f.slot, f.ty);
                let fresh_immutable = match fty {
                    Type::Class(child) => {
                        let leaf = &self.g.classes[child as usize];
                        !f.referent_mutable && leaf.immutable_copy_leaf &&
                            matches!(&value.kind, ExprKind::New(name, args) if name == &leaf.name && args.is_empty())
                    }
                    _ => false,
                };
                if !fresh_immutable && !matches!(fty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)) {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "reference-valued class field assignment requires a fresh verified immutable leaf"));
                }
                if self.loans.values().any(|loan| loan.owner == slot &&
                    (loan.field.is_none() || loan.field == Some(offset))) {
                    if let Some(tr) = self.trace.as_mut() { tr.field_write(slot, false, pos); }
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "cannot write a field overlapping an active loan"));
                }
                let checked = self.consume_expected(value, fty)?;
                // RHS may execute nested calls and take! the owner, or
                // introduce an overlapping loan. Revalidate AFTER effects.
                if let Some(tr) = self.trace.as_mut() { tr.field_write(slot, false, pos); }
                if self.moved.contains_key(&slot) {
                    return Err(Diagnostic::new(pos, "E_MOVED",
                        "class field assignment RHS moved its owner"));
                }
                if self.loans.values().any(|loan| loan.owner == slot &&
                    (loan.field.is_none() || loan.field == Some(offset))) {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "class field assignment RHS created an overlapping loan"));
                }
                if checked.ty != fty {
                    return Err(type_err(value.pos, "class scalar field assignment type mismatch"));
                }
                return Ok(TStmt::FieldSet {
                    obj: TE { e: TExpr::Local(slot), ty: Type::Class(c) },
                    offset, ty: fty, value: checked,
                });
            }
        }
        if !matches!(target.kind, ExprKind::SelfRef) {
            return Err(Diagnostic::new(
                pos,
                "E_OWNERSHIP",
                "fields are assigned only through 'self' in a constructor or an actor method",
            ));
        }
        match self.owner {
            Owner::Class { c, ctor, is_static } => {
                if is_static {
                    return Err(Diagnostic::new(target.pos, "E_UNBOUND", "unknown name 'self'"));
                }
                let class = &self.g.classes[c as usize];
                let f = match class.fields.iter().find(|f| f.name == field) {
                    Some(f) => f,
                    None => {
                        return Err(Diagnostic::new(
                            pos,
                            "E_UNBOUND",
                            format!("class '{}' has no field '{field}'", class.name),
                        ))
                    }
                };
                let (offset, fty, mode) = (f.slot, f.ty, f.mode);
                // Fields without an initializer are the sole immutable
                // exception: the separate flow-sensitive AST gate proved
                // exactly one constructor write on all successful paths.
                // Initialized final/val/const fields remain non-rebindable.
                if !(f.binding.rebindable() || ctor && f.deferred) {
                    return Err(Diagnostic::new(
                        pos,
                        "E_IMMUTABLE",
                        format!(
                            "field '{}.{field}' is immutable/final; cannot reassign fixed class field",
                            class.name
                        ),
                    ));
                }
                // Never grant mutable state authority from a field mode alone.
                // The declaration must be a protected state container AND the
                // typed checker must be inside the lexical critical-write AST.
                if mode == FieldMode::ActorState {
                    if !class.state_container || !self.state_write_scope {
                        return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                            "mutable state requires a checked critical-write scope"));
                    }
                } else if !ctor && !self.lookup("self").is_some_and(|local|
                    local.slot == 0 && local.permissions.can_write_referent()) {
                    return Err(Diagnostic::new(pos, "E_OWNERSHIP",
                        format!("cannot mutate field '{field}' through read-only binding 'self'")));
                } else if !ctor && f.implicit_binding {
                    return Err(Diagnostic::new(pos, "E_OWNERSHIP", format!(
                        "a method cannot change field '{field}' because it is not declared with 'let'")));
                } else if !ctor && !matches!(fty, Type::Int | Type::Bool | Type::Float | Type::Enum(_)) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE", format!(
                        "a method can change only int, bool, float and enum fields so far, not '{field}'")));
                }
                let v = self.value(value)?;
                if v.ty != fty {
                    return Err(type_err(
                        value.pos,
                        format!("cannot assign {} to field '{field}' of type {}", self.tn(v.ty), self.tn(fty)),
                    ));
                }
                let obj = TE {
                    e: TExpr::Local(0),
                    ty: Type::Class(c),
                };
                if mode == FieldMode::ActorState && class.state_container {
                    Ok(TStmt::StateFieldWrite { obj, offset, ty: fty, value: v })
                } else {
                    Ok(TStmt::FieldSet { obj, offset, ty: fty, value: v })
                }
            }
            Owner::Actor { a } => {
                let actor = &self.g.actors[a as usize];
                let f = match actor.fields.iter().find(|f| f.name == field) {
                    Some(f) => f,
                    None => {
                        return Err(Diagnostic::new(
                            pos,
                            "E_UNBOUND",
                            format!("actor '{}' has no field '{field}'", actor.name),
                        ))
                    }
                };
                if !self.state_write_scope {
                    return Err(sealed_actor_state(actor, field, pos));
                }
                let (global, fty, mode) = (f.slot, f.ty, f.mode);
                if mode != FieldMode::ActorState {
                    return Err(Diagnostic::new(
                        pos,
                        "E_IMMUTABLE",
                        format!(
                            "field '{}.{field}' is immutable/final; cannot reassign fixed class field",
                            actor.name
                        ),
                    ));
                }
                let v = self.value(value)?;
                if v.ty != fty {
                    return Err(type_err(
                        value.pos,
                        format!("cannot assign {} to field '{field}' of type {}", self.tn(v.ty), self.tn(fty)),
                    ));
                }
                Ok(TStmt::GlobalSet(global, v))
            }
            _ => Err(Diagnostic::new(target.pos, "E_UNBOUND", "unknown name 'self'")),
        }
    }

    /// Construct an ADT only where the full expected type is unambiguous.
    /// Neither Null nor a bare payload implicitly converts to an ADT.
    fn width_operand(value: TE, width: Narrow, pos: Pos) -> R<TE> {
        let ty = Type::Narrow(width);
        if value.ty == ty { return Ok(value); }
        if let (Type::Int, TExpr::I64(n)) = (value.ty, &value.e) {
            let (min, max) = width.bounds();
            if !(min..=max).contains(n) {
                return Err(Diagnostic::new(pos, "E_INTEGER_RANGE",
                    format!("integer literal does not fit {}", ty.name())));
            }
            return Ok(TE { ty, e: value.e });
        }
        Err(type_err(pos, format!("expected {} or a fitting integer literal", ty.name())))
    }

    fn checked_width(&mut self, width: Narrow, expr: TExpr, pos: Pos) -> TE {
        if let Some(ix) = self.ix.as_mut() {
            ix.overflow_sites.insert((pos.line, pos.col));
        }
        let (min, max) = width.bounds();
        let carrier = TE { ty: Type::Int, e: expr };
        TE {
            ty: Type::Narrow(width),
            e: TExpr::RefinementCheck(Box::new(carrier), min, max, crate::wasm::PANIC_OVERFLOW),
        }
    }

    fn consume_expected(&mut self, e: &Expr, want: Type) -> R<TE> {
        if let Type::Narrow(width) = want {
            return Self::width_operand(self.consume(e)?, width, e.pos);
        }
        if let ExprKind::Array(items) = &e.kind { return self.array_literal(items, Some(want), e.pos); }
        let (variant, argument): (&str, Option<&Expr>) = match &e.kind {
            ExprKind::Call(name, args) if crate::prelude::core_constructor(name) && name != "None" => {
                if args.len() != 1 {
                    return Err(Diagnostic::new(e.pos, "E_ARITY",
                        format!("{name} requires one payload argument, got {}", args.len())));
                }
                (name.as_str(), Some(&args[0]))
            }
            ExprKind::Var(name) if name == "None" => ("None", None),
            _ => return self.consume_as(e, want),
        };
        let (tag, payload_type) = match (want, variant) {
            (Type::ResultIntStr, "Ok") => (0, Some(Type::Int)),
            (Type::ResultIntStr, "Err") => (1, Some(Type::Str)),
            (Type::ResultIntInt, "Ok") => (0, Some(Type::Int)),
            (Type::ResultIntInt, "Err") => (1, Some(Type::Int)),
            (Type::ResultError(ok), "Ok") => (0, Some(ok.ty()).filter(|ty| *ty != Type::Void)),
            (Type::ResultError(_), "Err") => (1, Some(Type::Error)),
            (Type::OptionInt | Type::OptionStr, "None") => (0, None),
            (Type::OptionInt, "Some") => (1, Some(Type::Int)),
            (Type::OptionStr, "Some") => (1, Some(Type::Str)),
            (Type::OptionResultIntStr, "None") => (0, None),
            (Type::OptionResultIntStr, "Some") => (1, Some(Type::ResultIntStr)),
            _ => return Err(type_err(e.pos,
                format!("variant '{variant}' is not valid for {}", self.tn(want)))),
        };
        let payload = match (argument, payload_type) {
            (Some(arg), Some(ty)) => {
                // A nested Some(Ok(...)) or Some(Err(...)) carries the
                // expected inner Result type; constructors are contextual.
                let value = if ty == Type::Error {
                    self.guest_error_handle(arg, "Err", arg.pos)?.into_expr()
                } else {
                    self.consume_expected(arg, ty)?
                };
                if value.ty != ty {
                    return Err(type_err(arg.pos,
                        format!("'{variant}' payload must be {}, found {}", self.tn(ty), self.tn(value.ty))));
                }
                Some(Box::new(value))
            }
            (None, None) => None,
            _ => unreachable!("variant arity checked above"),
        };
        let tmp = self.temp(want, e.pos)?;
        Ok(TE { e: TExpr::AdtNew { tag, payload, tmp }, ty: want })
    }

    /// An expression used as a value (not void).
    fn value(&mut self, e: &Expr) -> R<TE> {
        let v = self.expr(e)?;
        if v.ty == Type::Void {
            return Err(type_err(e.pos, "a void call has no value"));
        }
        Ok(v)
    }

    /// First executable sharing slice: readonly leaf-class handles in a
    /// single guest Wasm allocation domain. No heap/refcount change is made:
    /// the existing bump-allocated class instance is intentionally never freed.
    /// A future Shared<T> implementation must add tracked retain/release/drop,
    /// deep graph freezing, checked runtime identity, and actor domain gates.
    fn share_leaf_class_binding(&mut self, kind: BindKind, name: &str,
        annotation: Option<Type>, inner: &Expr, pos: Pos) -> R<TStmt> {
        let ExprKind::Var(source) = &inner.kind else {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "first frozen-class share! profile requires a named local"));
        };
        let (source_slot, source_ty) = match self.lookup(source) {
            Some(l) => (l.slot, l.ty),
            None => return Err(Diagnostic::new(pos, "E_UNBOUND",
                format!("unknown share! owner '{source}'"))),
        };
        let Type::Class(c) = source_ty else {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "frozen-class share! needs a class-typed owned local"));
        };
        let class = &self.g.classes[c as usize];
        // No reachable nested mutable graph or external method that could
        // manufacture/retain a writable alias. Scalars, enums and immutable
        // strings can be safely read from the frozen object.
        if class.state_container || !class.methods.is_empty() || data_enums::is_owning_class(&class.name)
            || class.fields.iter().any(|f| !matches!(f.ty,
                Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)))
        {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "frozen-class share! currently admits only leaf classes with scalar fields and no instance methods"));
        }
        if self.borrowed_slots.contains(&source_slot)
            || self.loans.values().any(|loan| loan.owner == source_slot)
        {
            return Err(Diagnostic::new(pos, "E_SHARE_ALIAS",
                "cannot freeze or duplicate a handle with outstanding lexical loans"));
        }
        if let Some(tr) = self.trace.as_mut() { tr.unavailable("shared handles require frozen provenance"); }
        let existing_shared = self.shared_handles.contains(&source_slot);
        if !existing_shared
            && self.loop_floors.last().is_some_and(|floor| source_slot < *floor)
        {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "cannot repeatedly freeze an owner declared outside a loop"));
        }
        let value = self.value(inner)?;
        if let Some(t) = annotation {
            let expected = self.resolve(t, pos)?;
            if expected != value.ty {
                return Err(type_err(pos, format!(
                    "frozen shared binding '{name}' expects {}, found {}",
                    self.tn(expected), self.tn(value.ty))));
            }
        }
        // Only the already-tracked shared handle may be duplicated. A fresh
        // freeze consumes the original exclusive ownership capability.
        let slot = self.declare(name, value.ty, kind.can_rebind(), pos)?;
        if !existing_shared {
            self.moved.insert(source_slot, Some(inner.pos));
        }
        // A frozen alias cannot be certified as an exclusive class loan.
        if let Some(r) = self.loan_census.as_mut() { r.valid = false; }
        self.shared_handles.insert(slot);
        Ok(TStmt::Set(slot, value))
    }

    /// The owner object and field offset behind a live mutable field alias.
    fn live_field_alias(&self, slot: u32, pos: Pos) -> R<(TE, u32)> {
        let ended = || Diagnostic::new(pos, "E_BORROW",
            "mutable field loan has ended; the alias has no value of its own");
        let loan = self.loans.get(&slot).copied().filter(|loan| loan.mutable).ok_or_else(ended)?;
        let offset = loan.field.ok_or_else(ended)?;
        let ty = self.scopes.iter().flatten().find(|local| local.slot == loan.owner)
            .map(|local| local.ty).filter(|ty| matches!(ty, Type::Class(_))).ok_or_else(ended)?;
        if self.moved.contains_key(&loan.owner) { return Err(ended()); }
        Ok((TE { e: TExpr::Local(loan.owner), ty }, offset))
    }

    /// Type of a plain name or a field path, without reading it.
    fn place_type(&self, e: &Expr) -> Option<Type> {
        match &e.kind {
            ExprKind::Var(name) => self.lookup(name).filter(|l| l.mail.is_none()).map(|l| l.ty),
            ExprKind::SelfRef => match self.owner {
                Owner::Class { c, is_static: false, .. } => Some(Type::Class(c)),
                _ => None,
            },
            ExprKind::Member(base, field) => match self.place_type(base)? {
                Type::Class(c) => self.g.classes[c as usize].fields.iter()
                    .find(|f| f.name == *field).map(|f| f.ty),
                _ => None,
            },
            _ => None,
        }
    }

    /// What the right side of `let a <- ..` or `set a <- ..` does, by its type:
    /// a plain name lends an object and copies a value; everything that makes
    /// or gives up a value moves it in.
    fn arrow_source<'e>(&self, rhs: &'e Expr) -> ArrowSource<'e> {
        let (place, lends) = match &rhs.kind {
            ExprKind::Ownership(OwnershipOp::Borrow, false, inner) => (&**inner, true),
            _ => (rhs, false),
        };
        match self.place_type(place) {
            Some(Type::Class(_)) => ArrowSource::Loan(place),
            Some(ty) if is_value(ty) => ArrowSource::Owned(place),
            None if !lends && matches!(rhs.kind, ExprKind::New(..) | ExprKind::Array(_) | ExprKind::Call(..)
                | ExprKind::MethodCall(..)
                | ExprKind::Ownership(OwnershipOp::Take | OwnershipOp::Copy | OwnershipOp::DeepCopy, ..)) =>
                ArrowSource::Owned(rhs),
            _ => ArrowSource::Checked,
        }
    }

    /// `let a <- b;` on an object: the read-only loan of `val a = borrow! b;`,
    /// in a binding that may get another value later.
    fn arrow_let_loan(&mut self, kind: BindKind, name: &str, annotation: Option<Type>,
                      place: &Expr, pos: Pos) -> R<TStmt> {
        if !matches!(place.kind, ExprKind::Var(_)) {
            return Err(arrow_field_loan(place.pos));
        }
        let checked = self.borrow_binding(kind, name, annotation, place, false, pos)?;
        // The live loan still denies every write through the borrower.
        let local = self.scopes.last_mut().and_then(|s| s.last_mut()).expect("the new borrower");
        debug_assert!(local.name == name);
        local.permissions = BindingPermissions::local(kind, true);
        Ok(checked)
    }

    /// `set a <- b;` on an object: `a` stops holding its old value and borrows.
    ///
    /// Where paths join, `a` may borrow on one of them only: see `paths`.
    fn arrow_set_loan(&mut self, slot: u32, name: &str, ty: Type, place: &Expr, pos: Pos) -> R<TStmt> {
        let ExprKind::Var(source) = &place.kind else { return Err(arrow_field_loan(place.pos)) };
        let Some((owner, owner_ty)) = self.lookup(source).map(|l| (l.slot, l.ty)) else {
            return Err(self.not_a_local(source, place.pos));
        };
        if owner_ty != ty {
            return Err(type_err(place.pos,
                format!("cannot assign {} to '{name}' of type {}", self.tn(owner_ty), self.tn(ty))));
        }
        if self.suspending || slot < self.nparams {
            return Err(Diagnostic::new(pos, "E_BORROW", format!(
                "only a local outside a suspending function can borrow with set; write take! {source} to move the value")));
        }
        if self.shared_handles.contains(&owner) {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "loaning a frozen shared class handle needs typed shared-borrow provenance (not yet supported)"));
        }
        if self.borrowed_slots.contains(&owner) {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "reborrowing a borrowed handle requires a verified lifetime contract"));
        }
        if self.loans.values().any(|loan| loan.owner == owner && loan.mutable) {
            return Err(Diagnostic::new(pos, "E_BORROW", "conflicting loans of overlapping class places"));
        }
        let value = self.value(place)?;
        self.arrow_loan_unproved();
        self.moved.remove(&slot);
        self.fresh_class_roots.remove(&slot);
        self.loans.insert(slot, ScopedLoan { owner, field: None, mutable: false });
        self.borrowed_slots.insert(slot);
        Ok(TStmt::Set(slot, value))
    }

    /// The exporters model a loan as a new binder, not as a change of one.
    fn arrow_loan_unproved(&mut self) {
        if let Some(tr) = self.trace.as_mut() { tr.unavailable("loan held by a binding that is set again"); }
        if let Some(r) = self.loan_census.as_mut() { r.valid = false; }
    }

    fn scope_of(&self, slot: u32) -> Option<usize> {
        self.scopes.iter().position(|s| s.iter().any(|l| l.slot == slot))
    }

    /// The current statement is in the block that declares `slot`, and no loop
    /// repeats it while `slot` lives.
    fn set_runs_once_here(&self, slot: u32) -> bool {
        slot >= self.nparams
            && self.scope_of(slot) == self.scopes.len().checked_sub(1)
            && self.loop_floors.last().is_none_or(|floor| slot >= *floor)
    }

    /// Class loans are bound to lexical locals; no owner transfer or escape.
    fn borrow_binding(&mut self, kind: BindKind, name: &str, annotation: Option<Type>,
                      inner: &Expr, mutable: bool, pos: Pos) -> R<TStmt> {
        let (owner_name, requested_field) = match &inner.kind {
            ExprKind::Var(n) => (n.as_str(), None),
            ExprKind::Member(base, f) => match &base.kind {
                ExprKind::Var(n) => (n.as_str(), Some(f.as_str())),
                _ => return Err(Diagnostic::new(inner.pos, "E_BORROW",
                    "scalar field loans require a named class owner")),
            },
            _ => {
                let predicted = self.nparams + self.locals.len() as u32;
                if let Some(tr) = self.trace.as_mut() { tr.borrow_temporary(predicted, mutable, pos); }
                return Err(Diagnostic::new(inner.pos, "E_BORROW",
                    "borrow! requires a named owner or checked scalar field"));
            }
        };
        let (owner, owner_ty, writable) = match self.lookup(owner_name) {
            Some(l) => (l.slot, l.ty, l.permissions.can_write_referent()),
            None => return Err(self.not_a_local(owner_name, inner.pos)),
        };
        if self.shared_handles.contains(&owner) {
            return Err(Diagnostic::new(pos, "E_SHARE",
                "loaning a frozen shared class handle needs typed shared-borrow provenance (not yet supported)"));
        }
        // The whole-owner straight-line exporter cannot represent projected
        // places. Never emit a whole-root graph as proof of field authority.
        let predicted_loan_slot = self.nparams + self.locals.len() as u32;
        let traced_class_loan = requested_field.is_none() && self.trace.is_some()
            && (matches!(owner_ty, Type::Class(_)) || mutable);
        if let Some(tr) = self.trace.as_mut() {
            if requested_field.is_some() {
                tr.unavailable("field projection requires canonical place provenance");
            } else if tr.is_loan_binder(owner) || self.borrowed_slots.contains(&owner) {
                tr.unavailable("reborrow of a loan binder (no canonical reborrow op)");
            }
        }
        if traced_class_loan {
            if let Some(tr) = self.trace.as_mut() { tr.borrow(owner, predicted_loan_slot, mutable, pos); }
        }
        if self.borrowed_slots.contains(&owner) {
            return Err(Diagnostic::new(pos, "E_BORROW", "reborrowing a borrowed handle requires a verified lifetime contract"));
        }
        if mutable && self.read_only_params.contains(&owner) {
            return Err(receives::read_only_param(pos));
        }
        // Tuple roots are value-aggregate anchors. Their non-Copy storage
        // is a private implementation detail, not a writable user class.
        // Mutable loans could bypass as-val/as-const guarantees and mutate
        // projected fields behind independently copied element binders.
        if mutable {
            if let Type::Class(c) = owner_ty {
                if self.g.classes[c as usize].name.starts_with("__atto_tuple_private_") {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "mutable borrowing of a tuple root is not supported; use explicit element binding modes"));
                }
            }
        }
        if mutable && owner >= self.nparams
            && matches!(owner_ty, Type::Class(_)) && !writable
        {
            return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                "a mutable class loan requires a writable owner"));
        }
        // A field offset is a declaration-checked projection, not an index
        // or caller-supplied alias root. For now, only direct-new class roots
        // and immutable snapshots of scalar fields have a guest representation.
        let projected_field = if let Some(field_name) = requested_field {
            if mutable && (!kind.can_rebind() || !writable) {
                return Err(Diagnostic::new(pos, "E_BORROW",
                    "a mutable field loan requires a writable owner and a 'let' alias"));
            }
            if !self.fresh_class_roots.contains(&owner) {
                return Err(Diagnostic::new(pos, "E_BORROW",
                    "field borrowing requires a proven-unique direct-new class root"));
            }
            let Type::Class(c) = owner_ty else {
                return Err(Diagnostic::new(pos, "E_BORROW", "field owner is not a class"));
            };
            let class = &self.g.classes[c as usize];
            if class.name.starts_with("__atto_tuple_private_") {
                return Err(Diagnostic::new(pos, "E_BORROW",
                    "tuple roots require a distinct field-loan provenance proof"));
            }
            let f = class.fields.iter().find(|f| f.name == field_name).ok_or_else(||
                Diagnostic::new(pos, "E_UNBOUND",
                    format!("class '{}' has no field '{field_name}'", class.name)))?;
            if f.visibility == FieldVisibility::Private && self.inside_class() != Some(c) {
                return Err(Diagnostic::new(pos, "E_PRIVATE",
                    "cannot borrow a private field outside the owning class"));
            }
            if f.mode == FieldMode::ActorState {
                return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                    "protected state requires a critical-read lease"));
            }
            if !matches!(f.ty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)) {
                return Err(Diagnostic::new(pos, "E_BORROW",
                    "field loans of class/resource handles need nested-loan provenance"));
            }
            if mutable && !f.binding.rebindable() {
                return Err(Diagnostic::new(pos, "E_IMMUTABLE",
                    "a mutable field loan requires a writable 'let' class field"));
            }
            Some(f.slot)
        } else { None };
        if self.loans.values().any(|loan| loan.owner == owner
            && (loan.field.is_none() || projected_field.is_none() || loan.field == projected_field)
            && (mutable || loan.mutable)) {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "conflicting loans of overlapping class places"));
        }
        let value = self.value(inner)?;
        if let Some(annotation) = annotation {
            let expected = self.resolve(annotation, pos)?;
            if expected != value.ty {
                return Err(type_err(pos, format!("borrowed binding '{name}' expects {}, found {}", self.tn(expected), self.tn(value.ty))));
            }
        }
        if let Some(field) = projected_field {
            if mutable {
                // Reads and writes of the alias go straight to the owner's
                // field. The slot only keeps the type and the lexical scope.
                let slot = self.declare(name, value.ty, true, pos)?;
                self.loans.insert(slot, ScopedLoan { owner, field: Some(field), mutable: true });
                self.mutable_field_aliases.insert(slot);
                // The loan census models snapshots and whole-class loans only.
                if let Some(r)=self.loan_census.as_mut(){r.valid=false;}
                return Ok(TStmt::Set(slot, value));
            }
            // Snapshot-backed, read-only scalar loan: the stored value is
            // independent, while the field's original storage remains protected.
            let slot = self.declare(name, value.ty, false, pos)?;
            self.loans.insert(slot, ScopedLoan { owner, field: Some(field), mutable: false });
            if let Some(r)=self.loan_census.as_mut(){r.issue(slot,owner,Some(field),crate::loan_binding_census::Kind::FieldSnapshot);}
            return Ok(TStmt::Set(slot, value));
        }
        if !matches!(owner_ty, Type::Class(_)) {
            if mutable {
                return Err(Diagnostic::new(pos, "E_BORROW", "mutable scalar loans require reference storage lowering; not yet supported"));
            }
            if !matches!(owner_ty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)) {
                return Err(Diagnostic::new(pos, "E_BORROW", "borrowing this type is not supported by the guest Wasm backend"));
            }
            let slot = self.declare(name, value.ty, kind.can_rebind(), pos)?;
            if let Some(tr) = self.trace.as_mut() { tr.bind(slot, true, false, pos); }
            if let Some(r)=self.loan_census.as_mut(){r.issue(slot,owner,None,crate::loan_binding_census::Kind::ScalarSnapshot);}
            return Ok(TStmt::Set(slot, value));
        }
        let slot = self.declare(name, value.ty, false, pos)?;
        if traced_class_loan && slot != predicted_loan_slot {
            if let Some(tr) = self.trace.as_mut() {
                tr.unavailable("loan binder slot prediction mismatch");
            }
        }
        self.loans.insert(slot, ScopedLoan { owner, field: None, mutable });
        if let Some(r)=self.loan_census.as_mut(){r.issue(slot,owner,None,if mutable{crate::loan_binding_census::Kind::MutableClass}else{crate::loan_binding_census::Kind::SharedClass});}
        self.borrowed_slots.insert(slot);
        Ok(TStmt::Set(slot, value))
    }

    // These operations can become simple local reads in typed IR. Check
    // ownership changes before that information is erased, even on dead edges.
    fn check_owner_change(&self, pos: Pos) -> R<()> {
        if self.value_region || self.declared_pure {
            let code = if self.declared_pure { "E_PURE" } else { "E_IF_EFFECT" };
            return Err(Diagnostic::new(pos, code, "ownership change in pure context"));
        }
        Ok(())
    }

    fn explicit_ownership(&mut self, action: OwnershipOp, mutable: bool, inner: &Expr, pos: Pos) -> R<TE> {
        if mutable && action != OwnershipOp::Borrow {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "mut is only valid after borrow!"));
        }
        match action {
            OwnershipOp::Borrow => {
                // A loan outside a lexical binding has no lexical end: export
                // it as an escaping loan before the checker rejects it.
                if mutable {
                    if self.trace.is_some() {
                        let owner = match &inner.kind {
                            ExprKind::Var(n) => self.lookup(n).map(|l| l.slot),
                            _ => None,
                        };
                        if let Some(tr) = self.trace.as_mut() {
                            match owner {
                                Some(slot) => tr.borrow_escaping(slot, true, pos),
                                None => tr.unavailable("borrow! mut of a temporary expression"),
                            }
                        }
                    }
                    return Err(Diagnostic::new(pos, "E_BORROW", "borrow! mut must initialize a scoped class loan"));
                }
                // Borrowed concrete ADTs are only legal in checked call
                // argument position (see args()). A standalone borrow! must
                // never become an owned return or a stored carrier handle.
                let value = self.value(inner)?;
                // A concrete Copy carrier can be read from a named owner,
                // not borrowed from a temporary. Do not turn borrow! into
                // a general expression-copy operator for ADT temporaries.
                if matches!(value.ty, Type::OptionInt | Type::OptionStr | Type::ResultIntStr
                    | Type::ResultIntInt | Type::ResultError(_) | Type::OptionResultIntStr)
                    && !matches!(&inner.kind, ExprKind::Var(_))
                {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "borrow! of a concrete ADT requires a named owner"));
                }
                if !is_copy_scalar(value.ty) {
                    if let (Some(tr), TExpr::Local(slot)) = (self.trace.as_mut(), &value.e) {
                        tr.borrow_escaping(*slot, false, pos);
                    }
                }
                if !is_copy_scalar(value.ty) {
                    return Err(Diagnostic::new(pos, "E_BORROW", "borrow! on objects must initialize a lexical binding; unproved ADT payload loans are forbidden"));
                }
                Ok(value)
            }
            OwnershipOp::Copy | OwnershipOp::DeepCopy | OwnershipOp::Share => {
                // Identity-free admitted scalars have no mutable descendants:
                // shallow and deep copies are the same guest value operation.
                // Both copy modes can use a mode-specific *compiler-emitted* AOT copier for an
                // ordinary flat class whose full stored field layout was
                // independently checked before this expression was lowered.
                let value = self.value(inner)?;
                if matches!(action, OwnershipOp::Copy | OwnershipOp::DeepCopy) {
                    if let Type::Class(ci) = value.ty {
                        let shallow = action == OwnershipOp::Copy;
                        if self.g.classes[ci as usize].fields.iter().any(|f| matches!(f.ty, Type::Class(_))) {
                            if let Some(tr) = self.trace.as_mut() {
                                tr.unavailable("nested immutable copy witness not represented in L3");
                            }
                        }
                        // Existing L3 wire format has no distinct shallow-class event.
                        // Do not mislabel it as DeepCopy or export a partial proof.
                        if shallow {
                            if let Some(tr) = self.trace.as_mut() {
                                tr.unavailable("mode-specific shallow class copy witness not in L3 wire profile");
                            }
                        }
                        if let ExprKind::Var(name) = &inner.kind {
                            if let Some(owner_slot) = self.lookup(name).map(|l| l.slot) {
                                #[cfg(test)]
                                if matches!(&value.e, TExpr::Local(slot) if *slot == owner_slot) {
                                    COPY_LOCAL_OBSERVATIONS.with(|records| {
                                        if let Some(records) = records.borrow_mut().as_mut() {
                                            assert!(records.len() < 16, "copy observation budget");
                                            records.push(CopyLocalObservation {
                                                slot: owner_slot, concrete_class: ci,
                                                fresh_root_marker: self.fresh_class_roots.contains(&owner_slot),
                                                moved: self.moved.contains_key(&owner_slot),
                                                borrowed_binder: self.borrowed_slots.contains(&owner_slot),
                                                shared_loans: self.loans.values().filter(|l| l.owner == owner_slot && !l.mutable).count(),
                                                exclusive_loans: self.loans.values().filter(|l| l.owner == owner_slot && l.mutable).count(),
                                            });
                                        }
                                    });
                                }
                                if !shallow {
                                    if let Some(tr) = self.trace.as_mut() {
                                        // L3 copies owners only; do not report a loan as one.
                                        if self.loans.contains_key(&owner_slot) {
                                            tr.unavailable("deep copy through a loan not represented in L3");
                                        } else {
                                            tr.deep_copied(owner_slot, pos);
                                        }
                                    }
                                }
                                // Reading through a shared loan is fine; the copy is new.
                                if self.loans.get(&owner_slot).is_some_and(|l| l.mutable)
                                    || self.loans.values().any(|l| l.owner == owner_slot && l.mutable)
                                {
                                    return Err(Diagnostic::new(pos, "E_BORROW",
                                        "copy cannot read a mutable/exclusive borrowed class owner"));
                                }
                            }
                        }
                        let class = &self.g.classes[ci as usize];
                        let method = if shallow { "copy" } else { "copy_deep" };
                        if class.methods.iter().any(|m| m.name == method) {
                            return Err(Diagnostic::new(pos, "E_COPY_OVERRIDE",
                                "custom copy overrides need verified complete-plan/hook support"));
                        }
                        let index = if shallow { class.shallow_copy_idx } else { class.deep_copy_idx };
                        let Some(copy_idx) = index else {
                            return Err(Diagnostic::new(pos, if shallow { "E_COPY_SHALLOW_ALIAS" } else { "E_COPY_DEEP_UNSUPPORTED" },
                                "class graph contains unproved mutable/reference slots or protected actor state"));
                        };
                        let mode = if shallow { crate::copy_graph_v1::CopyMode::Shallow } else { crate::copy_graph_v1::CopyMode::Deep };
                        authenticate_flat_copy_aot(&self.g.classes, ci, pos, mode)?;
                        return Ok(TE { e: TExpr::Call(copy_idx, vec![value]), ty: Type::Class(ci) });
                    }
                }
                // share! gives Shared<T>, so it can never stand for the plain value
                // (atto-spec chapter 27). Values need no operator at all.
                if action == OwnershipOp::Share && matches!(value.ty, Type::Int | Type::Bool | Type::Float | Type::Str) {
                    return Err(Diagnostic::new(pos, "E_SHARE",
                        "share! gives Shared<T>, not a plain number, bool or string; use the value itself"));
                }
                if !matches!(value.ty, Type::Int | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)) {
                    if action == OwnershipOp::DeepCopy {
                        return Err(Diagnostic::new(pos, "E_COPY_DEEP_UNSUPPORTED",
                            "copy!! requires a verified concrete graph copier; class, actor, collection and resource handles are not yet admitted by the Rust/Wasm backend"));
                    }
                    let name = if action == OwnershipOp::Copy { "copy!" } else { "share!" };
                    return Err(Diagnostic::new(pos, if action == OwnershipOp::Copy { "E_COPY" } else { "E_SHARE" },
                        format!("{name} requires a verified immutable copyable scalar; class, actor and generator handles are not shareable")));
                }
                Ok(value)
            }
            OwnershipOp::Drop => Err(Diagnostic::new(pos, "E_DROP_CONTEXT",
                "drop! must be a standalone statement with a named owned local")),
            OwnershipOp::Freeze => {
                // Immutable primitive values have no mutable reachable object graph:
                // freeze! is observationally the identity for this *proven*
                // subset. Never extend this rule to class/actor/generator handles
                // without a transitive freeze witness and alias invalidation.
                let value = self.value(inner)?;
                if !matches!(value.ty, Type::Int | Type::Bool | Type::Float | Type::Str) {
                    return Err(Diagnostic::new(pos, "E_FREEZE_PROOF",
                        "freeze! requires verified deep immutability; this Wasm subset only admits immutable scalars"));
                }
                Ok(value)
            }
            OwnershipOp::Weak => {
                // A weak handle requires generation-fenced allocation identity,
                // a nullable upgrade result, and ownership-neutral cleanup.
                // Returning the source value would silently create a strong alias.
                Err(Diagnostic::new(pos, "E_WEAK_UNSUPPORTED",
                    "weak! requires a generation-checked weak handle and Option<Shared<T>> upgrade; not lowered by this Wasm backend"))
            }
            OwnershipOp::Pin => {
                // Pinning is stable *pointee storage*, not an OS-thread affinity
                // hint. Ordinary guest locals/handles cannot promise it yet.
                Err(Diagnostic::new(pos, "E_PIN_UNSUPPORTED",
                    "pin! requires stable-address storage and verified cleanup; not lowered by this Wasm backend"))
            }
            OwnershipOp::BindingTransfer => {
                // The statement resolved loans and moves (arrow_source), so
                // only an expression without an owner may reach this point.
                let value = self.value(inner)?;
                if !is_value(value.ty) {
                    return Err(Diagnostic::new(pos, "E_OWNERSHIP", format!(
                        "'<-' does not support this source of type {} yet", self.tn(value.ty))));
                }
                Ok(value)
            }
            OwnershipOp::Take => {
                self.check_owner_change(pos)?;
                let ExprKind::Var(name) = &inner.kind else {
                    return Err(Diagnostic::new(pos, "E_OWNERSHIP", "take! requires a named owned local"));
                };
                let value = self.value(inner)?;
                let TExpr::Local(slot_ref) = &value.e else {
                    return Err(Diagnostic::new(pos, "E_OWNERSHIP", "take! requires a local, not a computed value"));
                };
                let slot = *slot_ref;
                if self.shared_handles.contains(&slot) {
                    return Err(Diagnostic::new(pos, "E_SHARE",
                        "take! of a shared class handle requires verified unique-owner recovery"));
                }
                if let Some(tr) = self.trace.as_mut() {
                    if tr.is_loan_binder(slot) { tr.escape_binder(slot); } else { tr.moved(slot, pos); }
                }
                if self.borrowed_slots.contains(&slot) || self.loans.values().any(|loan| loan.owner == slot) {
                    return Err(Diagnostic::new(pos, "E_BORROW", "take! cannot move a borrowed class alias or owner with live loans"));
                }
                self.check_move_in_loop(slot, name, pos)?;
                self.moved.insert(slot, Some(pos));
                Ok(value)
            }
        }
    }

    /// A value in an ownership-transferring position (binding initializer,
    /// assignment, argument, return): naming an object local moves it.
    fn consume(&mut self, e: &Expr) -> R<TE> {
        let v = self.value(e)?;
        if let (ExprKind::Var(name), TExpr::Local(slot), Type::Class(_)) = (&e.kind, &v.e, v.ty) {
            let slot = *slot;
            self.check_owner_change(e.pos)?;
            if self.shared_handles.contains(&slot) {
                return Err(Diagnostic::new(e.pos, "E_SHARE",
                    format!("frozen shared handle '{name}' cannot be moved, returned, or passed as an owned class; use a verified shared formal")));
            }
            if let Some(tr) = self.trace.as_mut() {
                if tr.is_loan_binder(slot) { tr.escape_binder(slot); } else { tr.moved(slot, e.pos); }
            }
            if self.borrowed_slots.contains(&slot) || self.loans.values().any(|loan| loan.owner == slot) {
                return Err(Diagnostic::new(e.pos, "E_BORROW", "cannot transfer a borrowed class alias or owner while a loan is live"));
            }
            self.check_move_in_loop(slot, name, e.pos)?;
            self.moved.insert(slot, Some(e.pos));
        }
        self.owned_array(&v, e.pos)?;
        Ok(v)
    }

    fn adt(&mut self, ty: Type, tag: u32, payload: Option<TE>, pos: Pos) -> R<TE> {
        let tmp = self.temp(ty, pos)?;
        Ok(TE { e: TExpr::AdtNew { tag, payload: payload.map(Box::new), tmp }, ty })
    }

    /// `trap!` and `trap` (atto-spec chapter 07 and trap-option-normalization-v2): a plain
    /// value or Some becomes Ok, None becomes Err, and an existing
    /// Result<T,Error> is the outcome itself. A throw becomes Err with the
    /// original Error. Raise, panic and machine failures pass through.
    ///
    /// Not inlined: the expression checker is recursive, and its stack frame
    /// has to stay small in the browser.
    #[inline(never)]
    fn trap_result(&mut self, inner: &Expr, pos: Pos) -> R<TE> {
        if self.owner != Owner::TopLevel {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "caller-side trap inside class/actor requires lifecycle integration"));
        }
        let value = match &inner.kind {
            // Only a call can be void.
            ExprKind::Call(..) | ExprKind::MethodCall(..) => self.expr(inner)?,
            _ => self.consume(inner)?,
        };
        let source = value.ty;
        let ok_kind = match source {
            Type::OptionInt => ErrorOk::Int,
            Type::OptionStr => ErrorOk::Str,
            Type::ResultError(ok) => ok,
            Type::ResultIntStr | Type::ResultIntInt => return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                format!("trap! of {} needs an error type that holds both errors, which this compiler does not have yet", self.tn(source)))),
            _ => ErrorOk::of(source).ok_or_else(|| Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                format!("trap! supports int, bool, float, string, void and their Option or Result<T,Error> here, found {}", self.tn(source))))?,
        };
        let ty = Type::ResultError(ok_kind);
        let value_tmp = if source == Type::Void { None } else { Some(self.temp(source, pos)?) };
        let read = || TE { e: TExpr::Local(value_tmp.expect("only void has no value")), ty: source };
        let ok = match source {
            Type::ResultError(_) => read(),
            Type::OptionInt | Type::OptionStr => {
                let payload = TE { e: TExpr::AdtPayload(Box::new(read())), ty: ok_kind.ty() };
                let some = self.adt(ty, 0, Some(payload), pos)?;
                let absent = self.literal_error("value is None", pos)?.into_expr();
                let none = self.adt(ty, 1, Some(absent), pos)?;
                let present = TE { e: TExpr::AdtIs { obj: Box::new(read()), tag: 1 }, ty: Type::Bool };
                TE { e: TExpr::Ternary(Box::new(present), Box::new(some), Box::new(none)), ty }
            }
            Type::Void => self.adt(ty, 0, None, pos)?,
            _ => self.adt(ty, 0, Some(read()), pos)?,
        };
        let caught = ErrorHandleSlot(self.temp(Type::Error, pos)?);
        let err = self.adt(ty, 1, Some(TE { e: TExpr::ErrorHandle(caught), ty: Type::Error }), pos)?;
        Ok(TE {
            e: TExpr::Trap { value: Box::new(value), value_tmp, ok: Box::new(ok), caught: Some(caught), err: Box::new(err) },
            ty,
        })
    }

    /// A new Error with a fixed message, made by the compiler itself.
    fn literal_error(&mut self, message: &str, pos: Pos) -> R<CheckedErrorOperand> {
        let (offset, len) = self.string(message, pos)?;
        let message_tmp = self.temp(Type::Str, pos)?;
        let handle_tmp = self.temp(Type::Error, pos)?;
        Ok(CheckedErrorOperand::literal_message(offset, len, message_tmp, handle_tmp))
    }

    /// `unwrap()` returns the value or throws an ordinary Error. `unwrap_or(d)`
    /// returns the value or `d`, which is always evaluated, like any argument.
    fn unwrap_value(&mut self, recv: TE, args: &[Expr], or: bool, pos: Pos) -> R<Option<TE>> {
        let (success, ty, message) = match recv.ty {
            Type::OptionInt => (1, Type::Int, "called Option::unwrap() on a None value"),
            Type::OptionStr => (1, Type::Str, "called Option::unwrap() on a None value"),
            Type::ResultIntStr | Type::ResultIntInt => (0, Type::Int, "called Result::unwrap() on an Err value"),
            Type::ResultError(ok) => (0, ok.ty(), "called Result::unwrap() on an Err value"),
            _ => return Ok(None),
        };
        self.arity(if or { "unwrap_or" } else { "unwrap" }, usize::from(or), args.len(), pos)?;
        if ty == Type::Void {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                "Result<void,Error> has no value to unwrap; use is_ok(), is_err() or match"));
        }
        let source = recv.ty;
        let tmp = self.temp(source, pos)?;
        let read = || Box::new(TE { e: TExpr::Local(tmp), ty: source });
        let has_value = TE { e: TExpr::AdtIs { obj: read(), tag: success }, ty: Type::Bool };
        let payload = TE { e: TExpr::AdtPayload(read()), ty };
        let mut steps = vec![TStmt::Set(tmp, recv)];
        let tail = if or {
            let other = self.value(&args[0])?;
            if other.ty != ty {
                return Err(type_err(args[0].pos,
                    format!("unwrap_or needs {}, found {}", self.tn(ty), self.tn(other.ty))));
            }
            let slot = self.temp(ty, pos)?;
            steps.push(TStmt::Set(slot, other));
            let other = TE { e: TExpr::Local(slot), ty };
            TE { e: TExpr::Ternary(Box::new(has_value), Box::new(payload), Box::new(other)), ty }
        } else {
            if self.cleanup_depth > 0 {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                    "'unwrap' inside a defer/recover body could replace the pending failure"));
            }
            if !self.may_throw() {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                    "unwrap() can throw, which actors, protected state and field initializers do not support here yet; use match"));
            }
            let failure = TStmt::Throw(self.literal_error(message, pos)?);
            let missing = TE { e: TExpr::Not(Box::new(has_value)), ty: Type::Bool };
            steps.push(TStmt::If(vec![(missing, vec![failure])], None));
            payload
        };
        Ok(Some(TE { e: TExpr::Sequence(steps, Box::new(tail)), ty }))
    }

    #[inline(never)]
    fn guest_throw(&mut self, error: &Expr, pos: Pos) -> R<TStmt> {
        Ok(TStmt::Throw(self.guest_error_handle(error, "throw", pos)?))
    }



    /// Check a comma sequence as a proper lexical scope. Discarded expression
    /// steps still run all effect, generator and ownership admission checks.
    /// The tail is consumed before the temporary bindings leave scope.
    #[inline(never)]
    fn sequence(&mut self, steps: &[Stmt], tail: &Expr, pos: Pos) -> R<TE> {
        self.scopes.push(Vec::new());
        let result = (|| -> R<TE> {
            let mut checked = Vec::with_capacity(steps.len());
            let mut locals = BTreeSet::new();
            for step in steps {
                match step {
                    Stmt::Bind { name, pos, .. } if !locals.insert(name) =>
                        return Err(Diagnostic::new(*pos, "E_DUPLICATE", "duplicate sequence local")),
                    Stmt::Bind { .. } | Stmt::Assign { .. } | Stmt::Expr(_) => {}
                    _ => return Err(Diagnostic::new(pos, "E_SYNTAX", "invalid sequence prefix")),
                }
                let coverage_hit = self.cov_stmt(step);
                let typed = self.stmt(step)?;
                checked.extend(coverage_hit);
                checked.push(typed);
            }
            let value = self.consume(tail)?;
            // Initial browser admission is scalar and immutable-string only.
            // Object/actor/resource tails need owned cleanup and escape proofs.
            if !matches!(value.ty, Type::Int | Type::Bool | Type::Float | Type::Str) {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                    "sequence result needs owned, escape-safe lowering for this type"));
            }
            Ok(TE { ty: value.ty, e: TExpr::Sequence(checked, Box::new(value)) })
        })();
        self.pop_scope();
        result
    }

    fn expr(&mut self, e: &Expr) -> R<TE> {
        if self.ix.is_none() { return self.expr_checked(e); }
        self.ix_expr(e)
    }

    fn expr_checked(&mut self, e: &Expr) -> R<TE> {
        let reference = match &e.kind {
            ExprKind::Var(name) | ExprKind::Call(name, _) => Some(name),
            ExprKind::Member(base, _) | ExprKind::MethodCall(base, _, _) => match &base.kind {
                ExprKind::Var(name) => Some(name),
                _ => None,
            },
            _ => None,
        };
        if let Some(name) = reference {
            if self.telemetry_aliases.iter().any(|alias| alias == name) {
                return Err(Diagnostic::new(e.pos, "E_TELEMETRY_ALIAS",
                    format!("opaque span alias '{name}' cannot be used as a guest value")));
            }
        }
        // A declared file function is a static callable, not a runtime
        // receiver. Resolve here (after local lambda rewriting and lexical
        // telemetry checks), then reuse the checked ordinary invocation.
        // Keep nominal methods, locals and isolated scopes on their existing
        // paths. In particular, do not resolve a hidden outer local to a
        // global homonym during cleanup lowering.
        if let ExprKind::MethodCall(base, member, args) = &e.kind {
            let signed = member == crate::parser::SIGNED_BARE_CALL;
            if signed || matches!(member.as_str(), "call" | "$atto_bare_call") {
                // The alternate AST is syntax only, never an evaluated call
                // operand. Reject malformed internal marker before indexing.
                if signed && args.len() < 2 {
                    return Err(Diagnostic::new(e.pos, "E_SYNTAX", "invalid signed call candidate"));
                }
                if let ExprKind::Var(target) = &base.kind {
                    if self.owner == Owner::TopLevel && self.cleanup_depth == 0
                        && self.lookup(target).is_none()
                        && !self.catch_views.iter().any(|(binder, _)| binder == target)
                        && self.recover_cursor.as_deref() != Some(target.as_str())
                        && self.recover_error.as_deref() != Some(target.as_str())
                        && self.g.class(target).is_none()
                        && self.g.actor(target).is_none()
                        && self.g.enum_(target).is_none()
                        && self.g.names.contains_key(target)
                    {
                        return self.call(target, if signed { &args[1..] } else { args }, e.pos);
                    }
                    // A resolved ordinary local retains the independently
                    // parsed member arithmetic. Do not attempt it after a
                    // callable argument/arity/type failure.
                    if signed && self.lookup(target).is_some() {
                        return self.expr(&args[0]);
                    }
                }
                if signed || member == "$atto_bare_call" {
                    return Err(Diagnostic::new(e.pos, "E_UNSUPPORTED",
                        "bare call requires an admitted statically resolved callable"));
                }
            }
        }
        if let Some(tr) = self.trace.as_mut() {
            // structured-cfg-v1 allowlist: every other expression form has
            // ownership effects (receivers, captures, branches, actors) that
            // this exporter does not yet represent, so it fails closed.
            let outside = match &e.kind {
                ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_)
                | ExprKind::Var(_) | ExprKind::Unary(..) | ExprKind::Binary(..)
                | ExprKind::Ascribe(..) | ExprKind::Call(..) | ExprKind::New(..)
                | ExprKind::Member(..) | ExprKind::Ownership(..) => None,
                ExprKind::Ternary(..) => Some("conditional expression (needs canonical joins)"),
                ExprKind::MethodCall(..) => Some("method call (receiver effect summary not exported)"),
                ExprKind::Lambda { .. } => Some("closure capture"),
                ExprKind::Spawn(..) | ExprKind::SelfRef | ExprKind::StateRead(_) =>
                    Some("actor, self or protected state access"),
                _ => Some("expression form outside structured-cfg-v1"),
            };
            if let Some(reason) = outside {
                tr.unavailable(reason);
            }
        }
        match &e.kind {
            ExprKind::Unary(UnOp::Neg, inner) if matches!(inner.kind, ExprKind::Int(None)) => Ok(TE {
                e: TExpr::I64(i64::MIN),
                ty: Type::Int,
            }),
            ExprKind::Unary(op, inner) => self.unary(*op, inner, e.pos),
            ExprKind::Trap(inner) => self.trap_result(inner, e.pos),
            ExprKind::Ownership(action, mutable, inner) => self.explicit_ownership(*action, *mutable, inner, e.pos),
            ExprKind::Binary(..) => self.binary_tree(e),
            ExprKind::Sequence(s, tail) => self.sequence(s, tail, e.pos),
            ExprKind::Ternary(c, a, b) => self.ternary(c, a, b, e.pos, e.is_short_circuit()),
            ExprKind::Ascribe(inner, target, explicit_cast) => {
                let want = self.resolve(*target, e.pos)?;
                // A contextual constructor (Some/Ok/Err/None) needs the
                // expected type before it can be checked and guest-lowered.
                let result = self.consume_expected(inner, want)?;
                if *explicit_cast && result.ty == Type::Int && want == Type::Float {
                    // The backend already lowers IntToFloat to
                    // f64.convert_i64_s. Explicit as admits binary64
                    // rounding; : float must not introduce this conversion.
                    return Ok(TE {
                        e: TExpr::IntToFloat(Box::new(result)),
                        ty: Type::Float,
                    });
                }
                if result.ty != want {
                    let action = if *explicit_cast { "convert" } else { "ascribe" };
                    let code = if *explicit_cast { "E_UNSUPPORTED_CAST" } else { "E_TYPE" };
                    return Err(Diagnostic::new(e.pos, code, format!(
                        "cannot {action} {} to {} in the browser compiler",
                        self.tn(result.ty), self.tn(want))));
                }
                Ok(result)
            },
            ExprKind::Propagate(inner) => {
                let value = self.consume(inner)?;
                let success_tag = match value.ty {
                    Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) => 0,
                    Type::OptionInt | Type::OptionStr => 1,
                    _ => return Err(type_err(e.pos,
                        format!("postfix '?' requires Option<int> or Result<int,string>, found {}", self.tn(value.ty)))),
                };
                if self.ret != value.ty {
                    return Err(type_err(e.pos,
                        format!("postfix '?' can propagate {} only from a function returning the same type; found {}", self.tn(value.ty), self.tn(self.ret))));
                }
                let payload_ty = match value.ty {
                    Type::OptionStr => Type::Str,
                    Type::ResultError(ErrorOk::Void) => return Err(Diagnostic::new(e.pos, "E_UNSUPPORTED_TYPE",
                        "postfix '?' on Result<void,Error> is not supported yet; use match")),
                    Type::ResultError(ok) => ok.ty(),
                    _ => Type::Int,
                };
                let tmp = self.temp(value.ty, e.pos)?;
                Ok(TE { e: TExpr::AdtPropagate {
                    source: Box::new(value), tmp, success_tag
                }, ty: payload_ty })
            }
            // A named root's nested field is a projection, not an owned
            // intermediate value. Reuse member's checked projection path.
            ExprKind::Member(base, name) if matches!(&base.kind,
                ExprKind::Member(root, _) if matches!(&root.kind, ExprKind::Var(_))) => {
                let projected = self.member(base, name, e.pos)?;
                if matches!(projected.ty, Type::Class(_)) && !matches!(projected.e, TExpr::DataNew { .. }) {
                    return Err(Diagnostic::new(e.pos, "E_BORROW",
                        "nested leaf reference is projection-only; owned extraction requires a lifetime witness"));
                }
                Ok(projected)
            }
            // receivers that are not names recurse; keep that path thin.
            ExprKind::Member(base, name) if !matches!(base.kind, ExprKind::Var(_) | ExprKind::SelfRef) => {
                let obj = self.value(base)?;
                self.member_on(obj, name, e.pos)
            }
            ExprKind::MethodCall(base, name, args) if name == "is_empty" && args.is_empty()
                && (self.named_array(base) || self.array_window(base)) => self.window_empty(base, e.pos),
            ExprKind::MethodCall(base, name, args) if name == "len" && args.is_empty() && self.named_array(base) =>
                self.slice_read(base, None, e.pos),
            ExprKind::Index(base, index) if self.tuple_window(base).is_some() =>
                self.tuple_read(base, Some(index), e.pos),
            ExprKind::MethodCall(base, name, args) if name == "len" && args.is_empty() && self.tuple_window(base).is_some() =>
                self.tuple_read(base, None, e.pos),
            ExprKind::Index(base, index) if self.array_window(base) =>
                self.slice_read(base, Some(index), e.pos),
            ExprKind::MethodCall(base, name, args) if self.array_window(base) =>
                match (name.as_str(), args.as_slice()) {
                    ("len", []) => self.slice_read(base, None, e.pos),
                    ("get" | "get_copy", [index]) => self.window_option(base, Some(index), false, e.pos),
                    ("first" | "last", []) => self.window_option(base, None, name == "last", e.pos),
                    ("to_array", []) => self.copy_window(base, e.pos),
                    ("set" | crate::scalar_array::STORE, [index, value]) =>
                        self.window_store(base, index, value, e.pos),
                    _ => Err(type_err(e.pos, "unknown slice method or invalid argument count")),
                },
            ExprKind::MethodCall(base, name, args) if !matches!(base.kind, ExprKind::Var(_) | ExprKind::SelfRef) => {
                let recv = self.value(base)?;
                self.method_on(base, recv, name, args, e.pos)
            }
            _ => self.expr_cold(e),
        }
    }

    #[inline(never)]
    fn unary(&mut self, op: UnOp, inner: &Expr, pos: Pos) -> R<TE> {
        let op = &op;
        Ok({
            let v = self.value(inner)?;
            match op {
                UnOp::Neg | UnOp::Plus if matches!(v.ty, Type::Narrow(_)) => {
                    let Type::Narrow(width) = v.ty else { unreachable!() };
                    if *op == UnOp::Plus { v }
                    else { self.checked_width(width, TExpr::Neg(Box::new(v)), pos) }
                }
                UnOp::Neg | UnOp::Plus if v.ty == Type::Float => {
                    if *op == UnOp::Plus {
                        v
                    } else {
                        TE {
                            e: TExpr::FNeg(Box::new(v)),
                            ty: Type::Float,
                        }
                    }
                }
                UnOp::Neg | UnOp::Plus => {
                    if v.ty != Type::Int {
                        return Err(type_err(
                            pos,
                            format!(
                                "unary '{}' needs an int or float operand, found {}",
                                if *op == UnOp::Neg { "-" } else { "+" },
                                self.tn(v.ty)
                            ),
                        ));
                    }
                    if *op == UnOp::Plus {
                        v
                    } else if let TExpr::I64(n) = &v.e {
                        // A representable literal negation has no checked-runtime
                        // effect. Preserve the checked operation on overflow.
                        if let Some(n) = n.checked_neg() {
                            TE { e: TExpr::I64(n), ty: Type::Int }
                        } else {
                            TE { e: TExpr::Neg(Box::new(v)), ty: Type::Int }
                        }
                    } else {
                        if let Some(ix) = self.ix.as_mut() {
                            ix.overflow_sites.insert((pos.line, pos.col));
                        }
                        TE {
                            e: TExpr::Neg(Box::new(v)),
                            ty: Type::Int,
                        }
                    }
                }
                UnOp::BitNot => {
                    if v.ty != Type::Int {
                        return Err(type_err(pos, format!("'~' needs an int operand, found {}", self.tn(v.ty))));
                    }
                    TE {
                        e: TExpr::Bin(BinOp::BitXor, Box::new(v),
                            Box::new(TE { e: TExpr::I64(-1), ty: Type::Int })),
                        ty: Type::Int,
                    }
                }
                UnOp::Not => {
                    if v.ty != Type::Bool {
                        return Err(type_err(pos, format!("'!' needs a bool operand, found {}", self.tn(v.ty))));
                    }
                    TE {
                        e: TExpr::Not(Box::new(v)),
                        ty: Type::Bool,
                    }
                }
            }
        })
    }

    #[inline(never)]
    // Visit operands left to right without keeping an expr/value/binary
    // stack frame for every operator. Combine at the original AST node so
    // grouping, source positions, type conversions and error order survive.
    fn binary_tree(&mut self, root: &Expr) -> R<TE> {
        enum Work<'a> {
            Visit(&'a Expr),
            Combine(BinOp, Pos),
        }
        let mut work = vec![Work::Visit(root)];
        let mut values = Vec::new();
        while let Some(step) = work.pop() {
            match step {
                Work::Visit(node) => match &node.kind {
                    ExprKind::Binary(op, left, right) => {
                        work.push(Work::Combine(*op, node.pos));
                        work.push(Work::Visit(right));
                        work.push(Work::Visit(left));
                    }
                    // `p eq Poll.Pending`: the left side says what T is.
                    _ => values.push(match (work.last(), values.last().map(|left: &TE| left.ty)) {
                        (Some(Work::Combine(BinOp::Eq | BinOp::Ne, _)), Some(left @ Type::Data(_))) => self.consume_as(node, left)?,
                        _ => self.value(node)?,
                    }),
                },
                Work::Combine(op, pos) => {
                    // Both children completed or the visitor already returned Err.
                    let right = values.pop().expect("checked right operand");
                    let left = values.pop().expect("checked left operand");
                    if matches!(op, BinOp::And | BinOp::Or) {
                        self.moved.values_mut().for_each(|origin| *origin = None);
                    }
                    values.push(self.binary_values(op, left, right, pos)?);
                }
            }
        }
        Ok(values.pop().expect("checked binary root"))
    }

    fn binary_values(&mut self, op: BinOp, a: TE, b: TE, pos: Pos) -> R<TE> {
        if let (Type::Narrow(width), _) | (_, Type::Narrow(width)) = (a.ty, b.ty) {
            let left = Self::width_operand(a, width, pos)?;
            let right = Self::width_operand(b, width, pos)?;
            let expression = TExpr::Bin(op, Box::new(left), Box::new(right));
            return match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul => Ok(self.checked_width(width, expression, pos)),
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge =>
                    Ok(TE { ty: Type::Bool, e: expression }),
                _ => Err(type_err(pos, "unsupported sized integer operation")),
            };
        }
        let op = &op;
        Ok({
            // `xor` and `^^` on two bools are the eager Xor(bool,bool) builtin.
            if matches!(op, BinOp::Xor | BinOp::BitXor) && a.ty == Type::Bool && b.ty == Type::Bool {
                return Ok(TE { e: TExpr::Builtin(Builtin::Xor, Box::new(a), Box::new(b)), ty: Type::Bool });
            }
            if *op == BinOp::Xor {
                return Err(type_err(pos, format!(
                    "'xor' requires two bool operands, found {} and {}; use ^^ for integer XOR",
                    self.tn(a.ty), self.tn(b.ty))));
            }
            if *op == BinOp::BitXor && (a.ty != Type::Int || b.ty != Type::Int) {
                return Err(type_err(pos, format!(
                    "'^^' requires two int or two bool operands, found {} and {}",
                    self.tn(a.ty), self.tn(b.ty))));
            }
            if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                BinOp::Shl | BinOp::LShr | BinOp::AShr) {
                if a.ty != Type::Int || b.ty != Type::Int {
                    return Err(type_err(pos, format!(
                        "bitwise operator '{}' requires two int operands, found {} and {}",
                        op.symbol(), self.tn(a.ty), self.tn(b.ty))));
                }
                if matches!(op, BinOp::Shl | BinOp::LShr | BinOp::AShr) {
                    let literal = match &b.e {
                        TExpr::I64(n) => Some(*n),
                        TExpr::Neg(inner) => match &inner.e {
                            TExpr::I64(n) => n.checked_neg(),
                            _ => None,
                        },
                        _ => None,
                    };
                    if literal.is_some_and(|n| !(0..64).contains(&n)) {
                        return Err(Diagnostic::new(pos, "E_SHIFT_DISTANCE",
                            "shift distance must be in 0..63"));
                    }
                }
                return Ok(TE {
                    e: TExpr::Bin(*op, Box::new(a), Box::new(b)),
                    ty: Type::Int,
                });
            }
            if (a.ty == Type::Str || b.ty == Type::Str) && !matches!(op, BinOp::Eq | BinOp::Ne) {
                let both = a.ty == Type::Str && b.ty == Type::Str;
                return match op {
                    // Java: '+' joins two strings; it never converts other operands
                    BinOp::Add if both => {
                        if let Some(ix) = self.ix.as_mut() {
                            ix.heap_sites.insert((pos.line, pos.col));
                        }
                        Ok(TE {
                            e: TExpr::Str(StrOp::Concat, Box::new(a), Some(Box::new(b))),
                            ty: Type::Str,
                        })
                    }
                    // Java String.compareTo order
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge if both => Ok(TE {
                        e: TExpr::Bin(
                            *op,
                            Box::new(TE {
                                e: TExpr::Str(StrOp::Cmp, Box::new(a), Some(Box::new(b))),
                                ty: Type::Int,
                            }),
                            Box::new(TE {
                                e: TExpr::I64(0),
                                ty: Type::Int,
                            }),
                        ),
                        ty: Type::Bool,
                    }),
                    _ => Err(type_err(
                        pos,
                        format!(
                            "operator '{}' needs numeric operands (or two strings for '+' and comparisons), found {} and {}",
                            op.symbol(),
                            self.tn(a.ty),
                            self.tn(b.ty)
                        ),
                    )),
                };
            }
            let numeric = |t: Type| matches!(t, Type::Int | Type::Float);
            // Preserve both operand types for comparison. Widening an i64
            // before comparing silently loses precision beyond 2^53.
            if numeric(a.ty) && numeric(b.ty) && a.ty != b.ty
                && matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
            {
                return Ok(TE { e: TExpr::Bin(*op, Box::new(a), Box::new(b)), ty: Type::Bool });
            }
            if matches!(
                op,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
            ) {
                if !numeric(a.ty) || !numeric(b.ty) {
                    return Err(type_err(
                        pos,
                        format!(
                            "operator '{}' needs int or float operands, found {} and {}",
                            op.symbol(),
                            self.tn(a.ty),
                            self.tn(b.ty)
                        ),
                    ));
                }
                // `/` is always a double, so two ints widen as well.
                if a.ty != Type::Int || b.ty != Type::Int || *op == BinOp::Div {
                    // Binary numeric promotion: an int operand widens to float.
                    let widen = |v: TE| -> TE {
                        if v.ty == Type::Int {
                            TE {
                                e: TExpr::IntToFloat(Box::new(v)),
                                ty: Type::Float,
                            }
                        } else {
                            v
                        }
                    };
                    let ty = if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div) {
                        Type::Float
                    } else {
                        Type::Bool
                    };
                    return Ok(TE {
                        e: TExpr::Bin(*op, Box::new(widen(a)), Box::new(widen(b))),
                        ty,
                    });
                }
            }
            // A site says that the operation can overflow, not that it does.
            if a.ty == Type::Int && b.ty == Type::Int && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                if let Some(ix) = self.ix.as_mut() {
                    ix.overflow_sites.insert((pos.line, pos.col));
                }
            }
            let ty = match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => Type::Int,
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                BinOp::Shl | BinOp::LShr | BinOp::AShr | BinOp::Xor =>
                    unreachable!("bitwise and xor operations handled before numeric promotion"),
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => Type::Bool,
                BinOp::Eq | BinOp::Ne => {
                    if a.ty != b.ty {
                        return Err(type_err(
                            pos,
                            format!(
                                "'{}' operands must have the same type, found {} and {}",
                                op.symbol(),
                                self.tn(a.ty),
                                self.tn(b.ty)
                            ),
                        ));
                    }
                    if matches!(a.ty, Type::Data(_)) {
                        let equal = self.data_equal(a, b, pos)?;
                        return Ok(if *op == BinOp::Ne {
                            TE { e: TExpr::Not(Box::new(equal)), ty: Type::Bool }
                        } else { equal });
                    }
                    if matches!(a.ty, Type::Class(_) | Type::ActorRef(_) | Type::OptionInt | Type::OptionStr | Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) | Type::OptionResultIntStr) {
                        return Err(Diagnostic::new(
                            pos,
                            "E_UNSUPPORTED",
                            "comparing object, actor or tagged ADT references is unsupported; pointer equality is not structural equality",
                        ));
                    }
                    if a.ty == Type::Str {
                        // strings compare by content (spec 17), never by reference
                        let eq = TE {
                            e: TExpr::Str(StrOp::Eq, Box::new(a), Some(Box::new(b))),
                            ty: Type::Bool,
                        };
                        return Ok(if *op == BinOp::Ne {
                            TE {
                                e: TExpr::Not(Box::new(eq)),
                                ty: Type::Bool,
                            }
                        } else {
                            eq
                        });
                    }
                    Type::Bool
                }
                BinOp::And | BinOp::Or => {
                    if a.ty != Type::Bool || b.ty != Type::Bool {
                        return Err(type_err(pos, format!("condition operator '{}' needs bool operands", op.symbol())));
                    }
                    Type::Bool
                }
            };
            TE {
                e: TExpr::Bin(*op, Box::new(a), Box::new(b)),
                ty,
            }
        })
    }

    #[inline(never)]
    fn ternary_arm(&mut self, e: &Expr, want: Option<Type>, untaken: bool) -> R<TE> {
        let previous = self.dead_division_arm;
        self.dead_division_arm = previous || untaken;
        let result = match want { Some(want) => self.consume_expected(e, want), None => self.value(e) };
        self.dead_division_arm = previous;
        result
    }

    #[inline(never)]
    fn ternary(&mut self, c: &Expr, a: &Expr, b: &Expr, pos: Pos, short_circuit: bool) -> R<TE> {
        // Short-circuit operands are not value arms, so they add no purity
        // rule; inside a value conditional or pure fnc the outer rule applies.
        if short_circuit { return self.check_value_region(c, a, b, pos, false); }
        let previous = std::mem::replace(&mut self.value_region, true);
        let result = self.check_value_region(c, a, b, pos, true);
        self.value_region = previous;
        result
    }

    #[inline(never)]
    fn check_value_region(&mut self, c: &Expr, a: &Expr, b: &Expr, pos: Pos, pure: bool) -> R<TE> {
        let want = self.expected_data.take();
        Ok({
            let c = self.cond(c, "ternary")?;
            let a = self.ternary_arm(a, want, matches!(&c.e, TExpr::Bool(false)))?;
            self.moved.values_mut().for_each(|origin| *origin = None);
            let b = self.ternary_arm(b, want, matches!(&c.e, TExpr::Bool(true)))?;
            // Check resolved operands before folding. Compiler-generated joins
            // for unrelated control flow do not enter this source checker.
            if pure && ![&c, &a, &b].into_iter().all(|e| pure_expr(e, &self.g.pure_indices)) {
                let code = if self.declared_pure { "E_PURE" } else { "E_IF_EFFECT" };
                return Err(Diagnostic::new(pos, code,
                    "value conditions and branches require verified pure expressions"));
            }
            self.moved.values_mut().for_each(|origin| *origin = None);
            if a.ty != b.ty {
                return Err(type_err(
                    pos,
                    format!(
                        "ternary branches must have the same type, found {} and {}",
                        self.tn(a.ty),
                        self.tn(b.ty)
                    ),
                ));
            }
            if matches!(a.ty, Type::Class(_)) {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    "a ternary choosing between objects is not supported by the browser compiler yet",
                ));
            }
            let ty = a.ty;
            TE {
                e: TExpr::Ternary(Box::new(c), Box::new(a), Box::new(b)),
                ty,
            }
        })
    }

    /// Non-recursive and rarely deep expression forms, kept out of line so
    /// the recursive path through `expr` has a small stack frame (see
    /// parser::MAX_TREE_HEIGHT and examples/stackprobe.rs).
    #[inline(never)]
    fn expr_cold(&mut self, e: &Expr) -> R<TE> {
        let pos = e.pos;
        if let Owner::FieldInit { .. } = self.owner {
            if let ExprKind::Member(base, variant) = &e.kind {
                if let ExprKind::Var(n) = &base.kind {
                    return self.enum_value(n, variant, base.pos, pos);
                }
            }
        }
        Ok(match &e.kind {
            ExprKind::Sequence(..) => return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "sequence requires a checked scalar value")),
            ExprKind::Await(_) => return Err(Diagnostic::new(pos, "E_SUSPEND",
                "await is only valid inside a susp/suspends callable, as a statement-level operand")),
            ExprKind::SuspLambda { .. } => return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "a suspending lambda must be bound with val and only called directly under await")),
            ExprKind::Task { .. } | ExprKind::SpawnTask { .. } => return Err(Diagnostic::new(pos, "E_SUSPEND",
                "task { } is only valid inside a susp/suspends callable, bound with val/let or started with do task")),
            ExprKind::Duration(_) => return Err(Diagnostic::new(pos, "E_TYPE",
                "duration literals are only admitted as the sleeper(..) argument")),
            ExprKind::Int(Some(v)) => TE {
                e: TExpr::I64(*v as i64),
                ty: Type::Int,
            },
            ExprKind::Int(None) => {
                return Err(Diagnostic::new(
                    pos,
                    "E_INTEGER_RANGE",
                    "integer literal does not fit in a signed 64-bit int",
                ))
            }
            ExprKind::Bool(b) => TE {
                e: TExpr::Bool(*b),
                ty: Type::Bool,
            },
            ExprKind::Float(bits) => TE {
                e: TExpr::F64(f64::from_bits(*bits)),
                ty: Type::Float,
            },
            ExprKind::Str(text) => {
                let (offset, len) = self.string(text, pos)?;
                TE {
                    e: TExpr::StrConst(offset, len),
                    ty: Type::Str,
                }
            }
            ExprKind::Var(name) if self.catch_views.iter().any(|(binder, _)| binder == name) => {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "caught Error is a scoped view; read its message"));
            }
            ExprKind::Var(name) if name == "None" => {
                return Err(type_err(pos, "None requires a contextual Option<int> type"))
            }
            ExprKind::Var(name) if self.constant(name, pos).is_some() => {
                let literal = self.constant(name, pos).expect("just found");
                self.value(&literal)?
            }
            ExprKind::Var(name) => match self.lookup(name) {
                Some(l) if self.windows.contains_key(&l.slot) =>
                    return Err(Diagnostic::new(pos, "E_BORROW", "a slice cannot escape as an owned array")),
                Some(l) if l.ty == Type::Error => {
                    self.reject_moved_error(name, pos)?;
                    return Err(Diagnostic::new(pos, "E_ERROR_ESCAPE",
                        "Error local permits message/identity observation and lexical throw, not general value transfer"));
                }
                Some(l) if l.mail.is_some() => {
                    return Err(Diagnostic::new(
                        pos,
                        "E_UNSUPPORTED",
                        format!("the ActorMail envelope '{name}' as a value; read {name}.value or {name}.sequence"),
                    ))
                }
                Some(l) => {
                    let (slot, ty) = (l.slot, l.ty);
                    if self.borrowed_slots.contains(&slot) && !self.loans.contains_key(&slot) {
                        if let Some(tr) = self.trace.as_mut() { tr.unavailable("expired class borrow"); }
                        return Err(Diagnostic::new(pos, "E_BORROW",
                            format!("'{name}' may borrow an object that is gone or no longer lent here; set it again first")));
                    }
                    if let Some(tr) = self.trace.as_mut() { tr.read(slot, pos); }
                    let Some(l) = self.lookup(name) else { unreachable!("local '{name}' vanished") };
                    debug_assert!(l.slot == slot && l.ty == ty);
                    if self.moved.contains_key(&l.slot) {
                        if l.ty == Type::FutureInt {
                            return Err(Diagnostic::new(pos, "E_MOVED", format!(
                                "Future '{name}' is affine and was already awaited")));
                        }
                        return Err(Diagnostic::new(pos, "E_MOVED", format!("use of moved value '{name}'")).moved_value_access().with_checked_move_origin(self.moved.get(&slot).copied().flatten()));
                    }
                    if l.ty == Type::FutureInt && !self.consuming_future {
                        let what = if name.starts_with("__await") { "this Future".into() } else { format!("Future '{name}'") };
                        return Err(Diagnostic::new(pos, "E_OWNERSHIP", format!(
                            "{what} is affine: it can only be awaited or returned")));
                    }
                    if self.mutable_field_aliases.contains(&slot) {
                        let (obj, offset) = self.live_field_alias(slot, pos)?;
                        return Ok(TE { e: TExpr::FieldGet { obj: Box::new(obj), offset }, ty });
                    }
                    // A field read checks its own field against field loans.
                    let projecting = self.projecting_owner;
                    if self.loans.values().any(|loan| loan.owner == l.slot && loan.mutable
                        && !(projecting && loan.field.is_some())) {
                        return Err(Diagnostic::new(pos, "E_BORROW", format!("owner '{name}' is exclusively mutably borrowed")));
                    }
                    TE {
                        e: TExpr::Local(l.slot),
                        ty: l.ty,
                    }
                }
                None if self.g.names.contains_key(name) => {
                    return Err(Diagnostic::new(
                        pos,
                        "E_UNSUPPORTED",
                        "functions as values are not supported by the browser compiler yet",
                    ))
                }
                None if self.g.class(name).is_some() || self.g.enum_(name).is_some() || self.g.actor(name).is_some() => {
                    return Err(Diagnostic::new(
                        pos,
                        "E_TYPE_NOT_VALUE",
                        format!("the type name '{name}' is not a value"),
                    ))
                }
                None => return Err(Diagnostic::unresolved_value(pos, name)),
            },
            ExprKind::Unary(..) | ExprKind::Trap(..) | ExprKind::Ownership(..) | ExprKind::Binary(..) | ExprKind::Ternary(..)
            | ExprKind::Propagate(..) | ExprKind::Ascribe(..) => unreachable!("handled by expr"),
            ExprKind::Call(name, _) if crate::prelude::core_constructor(name) =>
                return Err(type_err(pos, format!("'{name}' requires a contextual Result/Option type"))),
            ExprKind::Call(name, args) => self.call(name, args, pos)?,
            ExprKind::StateRead(field) if matches!(self.owner, Owner::Actor { .. }) => {
                if self.state_read_scope || self.state_write_scope {
                    return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                        "protected state read cannot nest with another active lease"));
                }
                self.state_read_scope = true;
                let checked = self.member(&Expr { kind: ExprKind::SelfRef, pos }, field, pos);
                self.state_read_scope = false;
                checked?
            }
            ExprKind::StateRead(field) => {
                let c = match self.owner {
                    Owner::Class { c, ctor: false, is_static: false }
                        if self.g.classes[c as usize].state_container => c,
                    _ => return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                        "critical-read requires a protected instance state container")),
                };
                if self.state_read_scope || self.state_write_scope {
                    return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                        "protected state read cannot nest with another active lease"));
                }
                self.state_read_scope = true;
                let checked = self.field_get(TE {
                    e: TExpr::Local(0),
                    ty: Type::Class(c),
                }, field, pos);
                self.state_read_scope = false;
                checked?
            }
            ExprKind::SelfRef => {
                return Err(match self.owner {
                    Owner::Class { is_static: false, .. } | Owner::Actor { .. } => Diagnostic::new(
                        pos,
                        "E_UNSUPPORTED",
                        "'self' as a value is not supported by the browser compiler yet; use self.field or self.method()",
                    ),
                    _ => Diagnostic::new(pos, "E_UNBOUND", "unknown name 'self'"),
                })
            }
            ExprKind::New(name, args) if crate::ast::variant_parts(name).is_some() => self.new_variant(name, args, pos)?,
            ExprKind::New(class, args) => self.new_object(class, args, pos)?,
            ExprKind::Spawn(actor, selected) => {
                if *selected && self.lookup("workers").is_some() {
                    return Err(Diagnostic::new(pos, "E_SUPERVISOR_SELECTION",
                        "a variable called 'workers' hides the supervisor; rename the variable"));
                }
                if let Some(me) = self.actor_name() {
                    return Err(Diagnostic::new(
                        pos,
                        "E_UNSUPPORTED",
                        format!("spawning from inside actor '{me}' is not supported by the browser compiler yet"),
                    ));
                }
                if matches!(self.owner, Owner::FieldInit { .. }) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "spawn in a field initializer"));
                }
                let a = match self.g.actor(actor) {
                    Some(a) => a,
                    None if self.g.class(actor).is_some() => {
                        return Err(type_err(
                            pos,
                            format!("'{actor}' is a class; create instances with new {actor}(...)"),
                        ))
                    }
                    None => return Err(Diagnostic::new(pos, "E_UNBOUND", format!("unknown actor '{actor}'"))),
                };
                self.imports.push(Import::ActorSpawn);
                TE {
                    e: TExpr::Spawn(a),
                    ty: Type::ActorRef(a),
                }
            }
            ExprKind::Member(base, name) => {
                let projected = self.member(base, name, pos)?;
                if matches!(projected.ty, Type::Class(_)) && !matches!(projected.e, TExpr::DataNew { .. }) {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "nested leaf reference is projection-only; owned extraction requires a lifetime witness"));
                }
                projected
            },
            ExprKind::MethodCall(base, name, args) => self.method_call(base, name, args, pos)?,
            ExprKind::Array(elements) => {
                self.array_literal(elements, None, pos)?
            },
            ExprKind::Index(base, index) => self.array_element(base, std::slice::from_ref(index), pos)?,
            ExprKind::Slice { .. } =>
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                    "collection slicing is parsed but not yet lowered to browser Wasm")),
            ExprKind::Spread(..) =>
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                    "spread arguments and collection spread are parsed but not yet lowered to browser Wasm")),
            ExprKind::Lambda { .. } => return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "lambdas are parsed but closure typing, captures, and browser Wasm lowering are not implemented")),
        })
    }

    fn enum_value(&mut self, enum_name: &str, variant: &str, base_pos: Pos, pos: Pos) -> R<TE> {
        let ei = match self.g.enum_(enum_name) {
            Some(e) => e,
            None => {
                return Err(Diagnostic::new(
                    base_pos,
                    "E_UNSUPPORTED",
                    format!("field initializers may only read enum variants; '{enum_name}' is not an enum"),
                ))
            }
        };
        let decl = &self.g.enums[ei as usize];
        match decl.variants.iter().position(|(v, _)| v == variant) {
            Some(_) if decl.is_data() => self.new_variant(&crate::ast::variant_name(enum_name, variant, &[]), &[], pos),
            Some(i) => Ok(TE {
                e: TExpr::EnumVal(i as u32),
                ty: Type::Enum(ei),
            }),
            None => Err(Diagnostic::new(
                pos,
                "E_UNBOUND",
                format!("enum '{}' has no variant '{variant}'", decl.name),
            )),
        }
    }

    fn new_object(&mut self, class: &str, args: &[Expr], pos: Pos) -> R<TE> {
        if crate::scalar_array::element(class).is_some() { return self.new_array(class, pos); }
        if class == crate::pair_value::ANY || crate::pair_value::value(class).is_some() { return self.new_pair(class, args, pos); }
        if let Some(me) = self.actor_name() {
            return Err(isolation(pos, me, "sibling class", class));
        }
        if matches!(self.owner, Owner::FieldInit { .. }) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "'new' in a field initializer"));
        }
        let ci = match self.g.class(class) {
            Some(c) => c,
            None if self.g.actor(class).is_some() => {
                return Err(type_err(pos, format!("'{class}' is an actor; start it with spawn {class}()")))
            }
            None => return Err(Diagnostic::new(pos, "E_UNBOUND", format!("unknown class '{class}'"))),
        };
        let info = &self.g.classes[ci as usize];
        if args.len() != info.ctor_params.len() {
            return Err(Diagnostic::new(
                pos,
                "E_ARITY",
                format!(
                    "constructor for {class} expects {} argument(s), got {}",
                    info.ctor_params.len(),
                    args.len()
                ),
            ));
        }
        let (idx, params) = (info.new_idx, info.ctor_params.clone());
        if info.fields.iter().any(|f| matches!(f.ty, Type::Class(_))) {
            if let Some(tr) = self.trace.as_mut() {
                tr.unavailable("nested immutable allocation layout not represented in L3");
            }
        }
        let targs = self.args_of(idx, None, &format!("{class} constructor"), args, &params)?;
        Ok(TE {
            e: TExpr::Call(idx, targs),
            ty: Type::Class(ci),
        })
    }

    /// Check arguments against parameter types; object arguments move.
    /// Statement-level `await` / task start forms (after task_desugar).
    fn suspension_stmt(&mut self, s: &Stmt) -> R<Option<TStmt>> {
        let is_suspension = |e: &Expr| matches!(e.kind, ExprKind::Await(_) | ExprKind::SpawnTask { .. });
        match s {
            Stmt::Bind { kind, name, ty, init, pos } if is_suspension(init) => {
                if *kind == BindKind::Const {
                    return Err(Diagnostic::new(*pos, "E_CONST", "const cannot bind a suspension result"));
                }
                let (op, got) = self.suspend_op(init)?;
                if got == Type::Void {
                    return Err(type_err(init.pos, format!("'{name}' cannot bind a void suspension")));
                }
                if let Some(t) = ty {
                    let want = self.resolve(*t, *pos)?;
                    if want != got {
                        return Err(type_err(init.pos, format!(
                            "binding '{name}' has type {} but its initializer has type {}",
                            self.tn(want), self.tn(got))));
                    }
                }
                let slot = self.declare(name, got, kind.can_rebind(), *pos)?;
                Ok(Some(op.into_stmt(Some(slot))))
            }
            Stmt::Assign { name, value, pos } if is_suspension(value) => {
                let (op, got) = self.suspend_op(value)?;
                let local = self.lookup(name).ok_or_else(|| Diagnostic::new(*pos, "E_UNBOUND",
                    format!("assignment to unknown '{name}'")))?;
                let (slot, ty, mutable) = (local.slot, local.ty, local.permissions.can_rebind());
                if !mutable {
                    return Err(Diagnostic::new(*pos, "E_IMMUTABLE", format!("'{name}' cannot be reassigned")));
                }
                if self.mutable_field_aliases.contains(&slot) {
                    return Err(Diagnostic::new(*pos, "E_BORROW",
                        "a mutable field loan cannot be written across a suspension"));
                }
                if ty != got {
                    return Err(type_err(value.pos, format!(
                        "cannot assign {} to '{name}' of type {}", self.tn(got), self.tn(ty))));
                }
                Ok(Some(op.into_stmt(Some(slot))))
            }
            Stmt::Expr(e) if is_suspension(e) => {
                let (op, _) = self.suspend_op(e)?;
                Ok(Some(op.into_stmt(None)))
            }
            Stmt::Return(Some(e), pos) if is_suspension(e) => {
                let (op, got) = self.suspend_op(e)?;
                if got != self.ret {
                    return Err(type_err(e.pos, format!(
                        "return of {} from a callable returning {}", self.tn(got), self.tn(self.ret))));
                }
                if got == Type::Void {
                    return Ok(Some(TStmt::Block(vec![op.into_stmt(None), TStmt::Return(None)])));
                }
                let tmp = self.temp(got, *pos)?;
                Ok(Some(TStmt::Block(vec![
                    op.into_stmt(Some(tmp)),
                    TStmt::Return(Some(TE { e: TExpr::Local(tmp), ty: got })),
                ])))
            }
            _ => Ok(None),
        }
    }

    // Budgeted ordinary loops may now yield without a source await.
    // Conservative lexical admission: a loan from an enclosing scope (or
    // the for initializer/update) cannot survive that implicit turn boundary.
    fn check_cooperative_loop_loan(&self, pos: Pos) -> R<()> {
        if self.suspending && !self.loans.is_empty() {
            return Err(Diagnostic::new(pos, "E_LOAN_SUSPEND",
                "live lexical loan crosses a potential cooperative loop suspension without pinned-frame and cleanup proof"));
        }
        Ok(())
    }

    fn timer_suspend(&mut self, name: &str, args: &[Expr], pos: Pos) -> R<(CheckedSuspension, Type)> {
        self.arity(name, 1, args.len(), pos)?;
        let duration = &args[0];
        let ms = match &duration.kind {
            ExprKind::Duration(ms) => TE { e: TExpr::I64(*ms as i64), ty: Type::Int },
            _ if name == "sleeper" => {
                let value = self.value(duration)?;
                if value.ty != Type::Int {
                    return Err(type_err(duration.pos, "sleeper expects a duration such as 100ms"));
                }
                value
            }
            _ => return Err(Diagnostic::new(duration.pos, "E_DURATION_TYPE",
                "sleep expects a duration literal such as 100ms")),
        };
        Ok((CheckedSuspension::Pending(TSuspend::Sleep(ms)), Type::Void))
    }

    fn suspend_op(&mut self, e: &Expr) -> R<(CheckedSuspension, Type)> {
        if !self.suspending || self.cleanup_depth > 0 || self.state_write_scope || self.state_read_scope {
            return Err(Diagnostic::new(e.pos, "E_SUSPEND",
                "await and task { } are only valid in a susp/suspends callable, outside cleanup and critical scopes"));
        }
        // Operand checking may consume a future or evaluate a scalar, but
        // cannot establish a pinned-frame/cancellation proof for an active
        // lexical loan. Preserve the entry state as well as the checked state.
        let live_at_entry = !self.loans.is_empty();
        let timer_namespace = |base: &Expr| match &base.kind {
            ExprKind::Var(name) => name == "time" && self.lookup(name).is_none(),
            ExprKind::Member(root, name) if name == "time" =>
                matches!(&root.kind, ExprKind::Var(root) if root == "std" && self.lookup(root).is_none()),
            _ => false,
        };
        let checked: R<(CheckedSuspension, Type)> = match &e.kind {
            ExprKind::Await(op) => match &op.kind {
                ExprKind::Call(name, args) if name == "sleeper"
                    && !self.g.sigs.contains_key(&(name.clone(), args.len())) =>
                    self.timer_suspend(name, args, op.pos),
                ExprKind::Call(name, args) if name == "sleep"
                    && self.lookup(name).is_none()
                    && !self.g.sigs.keys().any(|(candidate, _)| candidate == name) =>
                    self.timer_suspend(name, args, op.pos),
                ExprKind::MethodCall(base, name, args) if name == "sleep" && timer_namespace(base) =>
                    self.timer_suspend(name, args, op.pos),
                ExprKind::Call(name, args) if self.g.suspending.contains(&(name.clone(), args.len())) => {
                    let (idx, params, ret) = self.g.sigs[&(name.clone(), args.len())].clone();
                    let targs = self.args_of(idx, None, name, args, &params)?;
                    Ok((CheckedSuspension::Pending(TSuspend::Call { function: idx, args: targs }), ret))
                }
                _ => {
                    self.consuming_future = matches!(op.kind, ExprKind::Var(_));
                    let v = self.value(op);
                    self.consuming_future = false;
                    let v = v?;
                    // The normative suspension-alias contract admits await
                    // of an immediately-ready int. Evaluate once in place;
                    // retain all static effect/cleanup/critical checks above.
                    if v.ty == Type::Int {
                        return Ok((CheckedSuspension::Ready(v), Type::Int));
                    }
                    if v.ty != Type::FutureInt {
                        return Err(type_err(op.pos, format!(
                            "await needs an int, Future<int>, a susp call or sleeper(..), not {}", self.tn(v.ty))));
                    }
                    // Affine receipt (core_future_ownership): consumed exactly once.
                    if let TExpr::Local(slot) = v.e {
                        if self.loop_floors.last().is_some_and(|floor| slot < *floor) {
                            return Err(Diagnostic::new(op.pos, "E_MOVED",
                                "a Future declared outside a loop cannot be awaited inside it (it could be awaited twice)"));
                        }
                        self.moved.insert(slot, None);
                    }
                    Ok((CheckedSuspension::Pending(TSuspend::Await(v)), Type::Int))
                }
            },
            ExprKind::SpawnTask { func, args, detached } => {
                let (idx, params, _) = self.g.sigs.get(&(func.clone(), args.len())).cloned()
                    .ok_or_else(|| Diagnostic::new(e.pos, "E_UNBOUND", "unknown task body"))?;
                let targs = self.args_of(idx, None, func, args, &params)?;
                let ty = if *detached { Type::Void } else { Type::FutureInt };
                Ok((CheckedSuspension::Pending(TSuspend::Spawn { function: idx, args: targs, detached: *detached }), ty))
            }
            _ => unreachable!("caller checked the suspension form"),
        };
        let checked = checked?;
        if matches!(&checked.0, CheckedSuspension::Pending(_)) {
            // The L3 event-stream profile has no suspension/resume/cancel
            // edges. Never export a partial ownership graph for this effect.
            if let Some(tr) = self.trace.as_mut() {
                tr.unavailable("pending suspension requires continuation ownership proof");
            }
            if let Some(census) = self.loan_census.as_mut() {
                census.valid = false;
            }
            if live_at_entry || !self.loans.is_empty() {
                return Err(Diagnostic::new(e.pos, "E_LOAN_SUSPEND",
                    "live lexical loan crosses a pending suspension without pinned-frame and cleanup proof"));
            }
        }
        Ok(checked)
    }

    fn args(&mut self, callee: &str, args: &[Expr], params: &[Type]) -> R<Vec<TE>> {
        let mut out = Vec::new();
        for (i, (a, want)) in args.iter().zip(params).enumerate() {
            // Option<int> and Result<int,string> are concrete Copy carriers
            // (their active payload types are themselves Copy). Their normal
            // consume path therefore preserves a reusable local. This is
            // deliberately not generic borrowing or affine ownership.
            let v = self.consume_expected(a, *want)?;
            if v.ty != *want {
                // A call of a function value passes the value itself first.
                let (i, callee) = if function_values::is_dispatcher(callee) { (i.saturating_sub(1), "function value") } else { (i, callee) };
                return Err(type_err(
                    a.pos,
                    format!(
                        "argument {} of '{callee}' has type {} but expected {}",
                        i + 1,
                        self.tn(v.ty),
                        self.tn(*want)
                    ),
                ));
            }
            out.push(v);
        }
        Ok(out)
    }

    fn arity(&self, callee: &str, want: usize, got: usize, pos: Pos) -> R<()> {
        if want != got {
            return Err(Diagnostic::new(
                pos,
                "E_ARITY",
                format!("call arity mismatch: '{callee}' takes {want} argument(s), found {got}"),
            ));
        }
        Ok(())
    }

    /// The class whose private members the current code may use.
    fn inside_class(&self) -> Option<u32> {
        match self.owner {
            Owner::Class { c, .. } => Some(c),
            _ => None,
        }
    }

    fn member(&mut self, base: &Expr, name: &str, pos: Pos) -> R<TE> {
        // Decode only mail.value.<declared field>. This does not construct a
        // class handle, authorize sibling class access or expose a raw word.
        if let ExprKind::Member(root, projection) = &base.kind {
            if let ExprKind::Var(n) = &root.kind {
                if let Some(payload) = self.lookup(n).and_then(|l| l.mail) {
                    if let Some(field) = integer_mail_field(&self.g.classes, payload) {
                        if projection == "value" && name == field.name {
                            return Ok(TE { e: TExpr::Local(0), ty: Type::Int });
                        }
                        return Err(type_err(pos, "invalid nominal mailbox field projection"));
                    }
                }
            }
        }
        if let ExprKind::Var(n) = &base.kind {
            self.reject_moved_error(n, base.pos)?;
            if let Some(slot) = self.lexical_error_slot(n) {
                return match name {
                    "message" => Ok(TE { e: TExpr::ErrorMessage(slot), ty: Type::Str }),
                    _ => Err(Diagnostic::new(pos, "E_UNBOUND", format!("unknown caught Error property '{name}'"))),
                };
            }
            if self.recover_error.as_deref() == Some(n) {
                let (_, _, msg, kind, _) = self.unwind.expect("recovery needs unwind slots");
                // ErrorView is an ephemeral compiler-issued view, never a
                // first-class object or a transferable/returnable handle.
                return match name {
                    "message" => Ok(TE { e: TExpr::ErrorMessage(ErrorHandleSlot(msg)), ty: Type::Str }),
                    "is_raise" => Ok(TE { e: TExpr::Local(kind), ty: Type::Bool }),
                    _ => Err(Diagnostic::new(pos, "E_UNBOUND",
                        format!("unknown ErrorView property '{name}'"))),
                };
            }
            if let Some(l) = self.lookup(n) {
                if let Some(payload) = l.mail {
                    return match name {
                        "value" if matches!(payload, Type::Class(_)) => Err(type_err(pos,
                            "read the declared integer field of the mailbox payload")),
                        "value" if payload == Type::Bool => Ok(TE {
                            e: TExpr::Bin(
                                BinOp::Ne,
                                Box::new(TE {
                                    e: TExpr::Local(0),
                                    ty: Type::Int,
                                }),
                                Box::new(TE {
                                    e: TExpr::I64(0),
                                    ty: Type::Int,
                                }),
                            ),
                            ty: Type::Bool,
                        }),
                        "value" if matches!(payload, Type::Enum(_)) => {
                            let Type::Enum(e) = payload else { unreachable!() };
                            Ok(mailed_variant(0..self.g.enums[e as usize].variants.len() as u32, payload))
                        }
                        "value" => Ok(TE {
                            e: TExpr::Local(0),
                            ty: Type::Int,
                        }),
                        "sequence" => Ok(TE {
                            e: TExpr::Local(1),
                            ty: Type::Int,
                        }),
                        "recipient" | "sender" => Err(Diagnostic::new(
                            pos,
                            "E_UNSUPPORTED_TYPE",
                            format!("ActorMail.{name} (ActorId values) is not supported by the browser compiler yet"),
                        )),
                        _ => Err(Diagnostic::new(pos, "E_UNBOUND", format!("ActorMail has no member '{name}'"))),
                    };
                }
            } else if self.g.enum_(n).is_some() {
                return self.enum_value(n, name, base.pos, pos);
            } else if self.g.class(n).is_some() {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    "static fields are not supported by the browser compiler yet",
                ));
            }
        }
        if let ExprKind::SelfRef = base.kind {
            match self.owner {
                Owner::Class { c, is_static: false, .. } => {
                    return self.field_get(
                        TE {
                            e: TExpr::Local(0),
                            ty: Type::Class(c),
                        },
                        name,
                        pos,
                    )
                }
                Owner::Actor { a } => {
                    let actor = &self.g.actors[a as usize];
                    let guarded = self.state_read_scope || self.state_write_scope;
                    return match actor.fields.iter().find(|f| f.name == name) {
                        Some(_) if !guarded =>
                            Err(sealed_actor_state(actor, name, pos)),
                        Some(f) => Ok(TE {
                            e: TExpr::GlobalGet(f.slot),
                            ty: f.ty,
                        }),
                        None => Err(Diagnostic::new(
                            pos,
                            "E_UNBOUND",
                            format!("actor '{}' has no field '{name}'", actor.name),
                        )),
                    };
                }
                _ => return Err(Diagnostic::new(base.pos, "E_UNBOUND", "unknown name 'self'")),
            }
        }
        // A class-valued field is not an owned expression. Only a scalar
        // projection through a named root can read this shared immutable
        // leaf; the ordinary expression arm rejects extraction.
        let obj = if let ExprKind::Member(root, field) = &base.kind {
            if !matches!(&root.kind, ExprKind::Var(_)) {
                return Err(Diagnostic::new(pos, "E_BORROW",
                    "nested projection requires a named root"));
            }
            let projected = self.member(root, field, base.pos)?;
            if matches!(projected.ty, Type::Class(_)) && !matches!(projected.e, TExpr::DataNew { .. }) {
                if let Some(tr) = self.trace.as_mut() {
                    tr.unavailable("nested immutable field projection not represented in L3");
                }
            }
            projected
        } else {
            let outer = std::mem::replace(&mut self.projecting_owner,
                matches!(base.kind, ExprKind::Var(_)));
            let obj = self.value(base);
            self.projecting_owner = outer;
            obj?
        };
        self.member_on(obj, name, pos)
    }

    #[inline(never)]
    fn member_on(&mut self, obj: TE, name: &str, pos: Pos) -> R<TE> {
        if obj.ty == Type::Str && self.extension(obj.ty, name).is_none() {
            return Err(string_member_err(name, pos));
        }
        if let (true, Ok(index)) = (self.g.is_tuple(obj.ty), name.parse()) {
            return self.tuple_element(obj, index, pos);
        }
        match obj.ty {
            Type::Class(_) => self.field_get(obj, name, pos),
            Type::ActorRef(_) => Err(Diagnostic::new(
                pos,
                "E_PRIVATE",
                "actor fields are private mailbox-owned state; communicate with send(...)",
            )),
            t if self.extension(t, name).is_some() => Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                format!("'{name}' is an extension method; call it with ()"))),
            t => Err(type_err(pos, format!("{} has no member '{name}'", self.tn(t)))),
        }
    }

    fn field_get(&mut self, obj: TE, name: &str, pos: Pos) -> R<TE> {
        let Type::Class(c) = obj.ty else {
            unreachable!("field_get on a class")
        };
        let name = pairs::member(self.g, obj.ty, name).unwrap_or(name);
        let class = &self.g.classes[c as usize];
        let f = match class.fields.iter().find(|f| f.name == name) {
            Some(f) => f,
            None => {
                let what = if class.methods.iter().any(|m| m.name == name) {
                    format!("'{}.{name}' is a method; call it with ()", class.name)
                } else {
                    format!("class '{}' has no field '{name}'", class.name)
                };
                return Err(Diagnostic::new(pos, "E_UNBOUND", what));
            }
        };
        if f.visibility == FieldVisibility::Private && self.inside_class() != Some(c) {
            return Err(Diagnostic::new(
                pos,
                "E_PRIVATE",
                format!(
                    "private field '{}.{name}' is accessible only from code declared in class {}",
                    class.name, class.name
                ),
            ));
        }
        // An exclusive loan of an owner prohibits reading even a scalar
        // field through the original owner's name until that loan ends.
        // This is particularly important for compiler-generated tuple roots:
        // their scalar projections must not bypass an existing mutable loan.
        if matches!(&obj.e, TExpr::Local(slot) if
            self.loans.values().any(|loan| loan.owner == *slot && loan.mutable
                && (loan.field.is_none() || loan.field == Some(f.slot))))
        {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "cannot read a field overlapping an exclusive mutable loan"));
        }
        // A borrowed aggregate cannot yield an independently owned handle.
        // Without a nested-loan provenance IR, such a field could escape
        // the original owner's lifetime by ordinary binding or return.
        if matches!(&obj.e, TExpr::Local(slot) if self.loans.contains_key(slot))
            && matches!(f.ty, Type::Class(_) | Type::ActorRef(_) | Type::GeneratorInt)
        {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "borrowed object field cannot yield an owned handle without nested-loan provenance"));
        }
        // Nested class handles may alias unverified memory. Do not permit a
        // detached owned handle to escape from a field-borrowed root.
        if matches!(&obj.e, TExpr::Local(slot) if
            self.loans.values().any(|loan| loan.owner == *slot && loan.field.is_some()))
            && matches!(f.ty, Type::Class(_) | Type::ActorRef(_) | Type::GeneratorInt)
        {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "nested class/resource fields need separate loan provenance"));
        }
        // Class privacy does not grant sealed state access: require a
        // compiler-recognized lease on the exact receiver instance.
        let protected = f.mode == FieldMode::ActorState && class.state_container;
        if protected {
            let same_receiver = matches!(&obj.e, TExpr::Local(0))
                && matches!(self.owner,
                    Owner::Class { c: owner, ctor: false, is_static: false } if owner == c);
            if !same_receiver || !(self.state_read_scope || self.state_write_scope) {
                return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                    "protected state read requires critical-read or critical-write on this receiver"));
            }
        }
        Ok(TE {
            e: if protected {
                TExpr::StateFieldRead { obj: Box::new(obj), offset: f.slot }
            } else {
                TExpr::FieldGet { obj: Box::new(obj), offset: f.slot }
            },
            ty: f.ty,
        })
    }

    fn alias_constructor_supported(&self, ci: u32) -> bool {
        let class = &self.g.classes[ci as usize];
        let scalar = |ty: Type| matches!(ty, Type::Int | Type::Bool | Type::Float | Type::Enum(_));
        !class.state_container && !class.name.starts_with("__atto_")
            && class.ctor_idx.is_some()
            && class.fields.iter().all(|f| scalar(f.ty))
            && class.ctor_params.iter().all(|t| scalar(*t))
    }

    /// Truncating i64 division: `Integer.div_trunc`. Int `/` is a double.
    /// A divisor that is proven safe uses the plain Wasm instruction. Any other
    /// division is checked while it runs and throws DivisionByZeroError or
    /// ArithmeticOverflowError, which are ordinary errors that guest code can
    /// catch. The plain instruction would trap instead, so it needs the proof.
    /// A small closed, effect-free typed expression is as safe as a literal
    /// when every intermediate operation is checked. This does not fold the
    /// executable expression.
    fn checked_int_division(&self, a: TE, b: TE) -> TE {
        let safe = match proven_closed_i64(&b, &mut 64) {
            Some(0) => false,
            None => matches!(&b.e, TExpr::Local(slot) if self.positive_divisor_params.contains(slot)),
            Some(-1) => proven_closed_i64(&a, &mut 64).is_some_and(|n| n != i64::MIN),
            Some(_) => true,
        };
        if !safe {
            // Both operands have already been checked for types, names and
            // ownership. An unreachable arm cannot execute this division.
            if self.dead_division_arm {
                return TE { e: TExpr::I64(0), ty: Type::Int };
            }
            return TE { e: TExpr::Builtin(Builtin::IntDiv, Box::new(a), Box::new(b)), ty: Type::Int };
        }
        TE { e: TExpr::Bin(BinOp::Div, Box::new(a), Box::new(b)), ty: Type::Int }
    }

    fn method_call(&mut self, base: &Expr, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        if name == crate::scalar_array::STORE { return self.array_element(base, args, pos); }
        // The sealed named integer operations are not infix operators or
        // arbitrary static dispatch. A shadowed receiver cannot grant access.
        if matches!(&base.kind, ExprKind::Var(n) if n == "Integer") && matches!(name, "rem" | "mod" | "div_trunc") {
            if self.lookup("Integer").is_some() || self.cleanup_io_shadow[2]
                || self.catch_views.iter().any(|(binder, _)| binder == "Integer")
                || self.g.names.contains_key("Integer") || self.g.class("Integer").is_some()
                || self.g.actor("Integer").is_some() || self.g.enum_("Integer").is_some()
                || self.g.type_names.iter().any(|(n, _)| n == "Integer")
                || self.g.suspending.iter().any(|(n, _)| n == "Integer") {
                return Err(Diagnostic::new(pos, "E_INTEGER_SHADOW", "Integer intrinsic is shadowed"));
            }
            if matches!(self.owner, Owner::FieldInit { .. }) {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "named integer operation in a field initializer"));
            }
            self.arity(name, 2, args.len(), pos)?;
            let left = self.value(&args[0])?;
            if left.ty != Type::Int {
                return Err(type_err(args[0].pos, format!("Integer.{name} requires exact int operands")));
            }
            let right = self.value(&args[1])?;
            if right.ty != Type::Int {
                return Err(type_err(args[1].pos, format!("Integer.{name} requires exact int operands")));
            }
            if let Some(tr) = self.trace.as_mut() {
                tr.unavailable("named checked remainder requires a dedicated scalar proof rule");
            }
            if name == "div_trunc" {
                return Ok(self.checked_int_division(left, right));
            }
            let op = if name == "rem" { Builtin::IntRem } else { Builtin::IntMod };
            return Ok(TE { e: TExpr::Builtin(op, Box::new(left), Box::new(right)), ty: Type::Int });
        }
        // Bounded class-qualified construction. The reserved contextual
        // member cannot dispatch on a value, actor, enum or shadowed type.
        // Reuse the normal constructor checker (arity, nominal types, effects
        // and isolation); no separate allocation or static-function ABI.
        if name == "new" {
            if let ExprKind::Var(n) = &base.kind {
                if self.lookup(n).is_none() {
                    if let Some(ci) = self.g.class(n) {
                        let class = &self.g.classes[ci as usize];
                        if self.alias_constructor_supported(ci)
                            && !class.methods.iter().any(|m| m.name == "new" || m.name == "make") {
                            return self.new_object(n, args, pos);
                        }
                    }
                }
            }
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "qualified .new requires an unshadowed ordinary class with an explicit scalar constructor"));
        }
        // Class.static(args)
        if let ExprKind::Var(n) = &base.kind {
            self.reject_moved_error(n, base.pos)?;
            if let Some(slot) = self.lexical_error_slot(n) {
                if name != "is_same_instance" {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "only caught Error.is_same_instance is admitted"));
                }
                if args.len() != 1 {
                    return Err(Diagnostic::new(pos, "E_ARITY", "Error.is_same_instance requires one caught Error"));
                }
                let ExprKind::Var(other) = &args[0].kind else {
                    return Err(type_err(args[0].pos, "Error.is_same_instance requires a lexically caught Error"));
                };
                self.reject_moved_error(other, args[0].pos)?;
                let Some(other_slot) = self.lexical_error_slot(other) else {
                    return Err(type_err(args[0].pos, "Error.is_same_instance requires a lexically caught Error"));
                };
                return Ok(TE { e: TExpr::ErrorSameIdentity(slot, other_slot), ty: Type::Bool });
            }
            // std.async Future composition (atto-spec language/std-async-composition-v1).
            // The browser task ABI (atto.task.v1) has one Future<int> token per AWAIT
            // and no list values, cancellation or wait-any step, so none of these can
            // be lowered. Reject with the exact operation before emitting any Wasm,
            // instead of misreporting the language namespace as an unknown name.
            if n == "Future" && self.lookup("Future").is_none()
                && !self.g.names.contains_key("Future") && self.g.class("Future").is_none()
                && self.g.actor("Future").is_none() && self.g.enum_("Future").is_none() {
                return Err(match name {
                    "all" | "race" | "first" | "all_settled" | "any"
                    | "map_limit" | "parallel_limit" => Diagnostic::new(pos, "E_UNSUPPORTED", format!(
                        "Future.{name} (std.async composition v1) is not lowered by the browser compiler: \
                         atto.task.v1 has no list values, task cancellation or wait-any step")),
                    _ => Diagnostic::new(pos, "E_UNBOUND", format!("unknown Future member '{name}'")),
                });
            }
            // The sealed named integer operations are not infix operators or
            // arbitrary static dispatch. A shadowed receiver cannot grant access.
            if matches!(&base.kind, ExprKind::Var(n) if n == "Integer") && matches!(name, "rem" | "mod") {
                if self.lookup("Integer").is_some() || self.cleanup_io_shadow[2]
                    || self.catch_views.iter().any(|(binder, _)| binder == "Integer")
                    || self.recover_cursor.as_deref() == Some("Integer") || self.recover_error.as_deref() == Some("Integer")
                    || self.g.names.contains_key("Integer") || self.g.class("Integer").is_some()
                    || self.g.actor("Integer").is_some() || self.g.enum_("Integer").is_some()
                    || self.g.type_names.iter().any(|(n, _)| n == "Integer")
                    || self.g.suspending.iter().any(|(n, _)| n == "Integer") {
                    return Err(Diagnostic::new(pos, "E_INTEGER_SHADOW", "Integer remainder intrinsic is shadowed"));
                }
                if matches!(self.owner, Owner::FieldInit { .. }) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "named remainder in a field initializer"));
                }
                self.arity(name, 2, args.len(), pos)?;
                let left = self.value(&args[0])?;
                if left.ty != Type::Int {
                    return Err(type_err(args[0].pos, "Integer.rem/mod requires exact int operands"));
                }
                let right = self.value(&args[1])?;
                if right.ty != Type::Int {
                    return Err(type_err(args[1].pos, "Integer.rem/mod requires exact int operands"));
                }
                if let Some(tr) = self.trace.as_mut() {
                    tr.unavailable("named checked remainder requires a dedicated scalar proof rule");
                }
                let op = if name == "rem" { Builtin::IntRem } else { Builtin::IntMod };
                return Ok(TE { e: TExpr::Builtin(op, Box::new(left), Box::new(right)), ty: Type::Int });
            }
            if self.lookup(n).is_none() {
                if let Some(c) = self.g.class(n) {
                    if let Some(me) = self.actor_name() {
                        return Err(isolation(base.pos, me, "sibling class", n));
                    }
                    let class = &self.g.classes[c as usize];
                    // Preserve existing authored make methods, including private
                    // visibility and arity errors; only an absent member may
                    // denote the new bounded constructor alias.
                    if name == "make" && !class.methods.iter().any(|m| m.name == "make" || m.name == "new")
                        && self.alias_constructor_supported(c) {
                        return self.new_object(n, args, pos);
                    }
                    let m = match class.methods.iter().find(|m| m.name == name) {
                        Some(m) => m.clone(),
                        None => {
                            return Err(Diagnostic::new(
                                pos,
                                "E_UNBOUND",
                                format!("class '{n}' has no static function '{name}'"),
                            ))
                        }
                    };
                    if !m.is_static {
                        return Err(type_err(pos, format!("'{n}.{name}' is an instance method; call it on an instance")));
                    }
                    if !m.public && self.inside_class() != Some(c) {
                        return Err(Diagnostic::new(
                            pos,
                            "E_PRIVATE",
                            format!("private static function '{n}.{name}' is accessible only from code declared in class {n}"),
                        ));
                    }
                    let label = format!("{n}.{name}");
                    self.arity(&label, m.params.len(), args.len(), pos)?;
                    let targs = self.args_of(m.idx, None, &label, args, &m.params)?;
                    return Ok(TE {
                        e: TExpr::Call(m.idx, targs),
                        ty: m.ret,
                    });
                }
                if self.g.enum_(n).is_some() || self.g.actor(n).is_some() {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", format!("'{n}' has no callable members")));
                }
                // Local and nominal resolution takes precedence over the
                // compiler-owned factory. Validate int operands with the
                // ordinary expression checker; never grant guest allocation.
                if n == "Set" && name == "of" {
                    if args.is_empty() {
                        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                            "empty Set.of requires contextual element type inference"));
                    }
                    for arg in args {
                        let checked = self.expr(arg)?;
                        if checked.ty != Type::Int {
                            return Err(Diagnostic::new(arg.pos, "E_UNSUPPORTED",
                                "checked Set.of admission currently supports only int operands"));
                        }
                    }
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                        "typed Set<int>.of requires checked guest storage and ownership lowering"));
                }
            }
        }
        // self.method(args)
        if let ExprKind::SelfRef = base.kind {
            match self.owner {
                Owner::Class { c, is_static: false, .. } => {
                    let recv = TE {
                        e: TExpr::Local(0),
                        ty: Type::Class(c),
                    };
                    return self.instance_call(recv, c, name, args, pos);
                }
                Owner::Actor { a } => {
                    let actor = &self.g.actors[a as usize];
                    if name == "receive" {
                        return Err(Diagnostic::new(
                            pos,
                            "E_ACTOR",
                            "receive runs only for delivered mail; it cannot be called directly",
                        ));
                    }
                    let m = match actor.methods.iter().find(|m| m.name == name) {
                        Some(m) => m.clone(),
                        None => {
                            return Err(Diagnostic::new(
                                pos,
                                "E_UNBOUND",
                                format!("actor '{}' has no method '{name}'", actor.name),
                            ))
                        }
                    };
                    let label = format!("{}.{name}", actor.name);
                    self.arity(&label, m.params.len(), args.len(), pos)?;
                    let targs = self.args_of(m.idx, None, &label, args, &m.params)?;
                    return Ok(TE {
                        e: TExpr::Call(m.idx, targs),
                        ty: m.ret,
                    });
                }
                _ => return Err(Diagnostic::new(base.pos, "E_UNBOUND", "unknown name 'self'")),
            }
        }
        // Receiver effects are not certified to a field footprint in this
        // compiler. Treat methods as whole-receiver accesses while any
        // field loan is live rather than guessing their read/write sets.
        if let ExprKind::Var(owner_name) = &base.kind {
            if let Some(local) = self.lookup(owner_name) {
                if self.loans.values().any(|loan| loan.owner == local.slot && loan.field.is_some()) {
                    return Err(Diagnostic::new(pos, "E_BORROW",
                        "method call on a field-borrowed owner requires verified effect metadata"));
                }
            }
        }
        let recv = self.value(base)?;
        self.method_on(base, recv, name, args, pos)
    }

    #[inline(never)]
    fn method_on(&mut self, base: &Expr, recv: TE, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        let predicate = match (recv.ty, name) {
            (Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr, "is_none") => Some(0),
            (Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr, "is_some") => Some(1),
            (Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_), "is_ok") => Some(0),
            (Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_), "is_err") => Some(1),
            _ => None,
        };
        if let Some(tag) = predicate {
            self.arity(name, 0, args.len(), pos)?;
            return Ok(TE { e: TExpr::AdtIs { obj: Box::new(recv), tag }, ty: Type::Bool });
        }
        if matches!(name, "unwrap" | "unwrap_or") {
            if let Some(value) = self.unwrap_value(recv.clone(), args, name == "unwrap_or", pos)? { return Ok(value); }
        }
        if name == "expect" {
            let carrier = match recv.ty {
                Type::OptionInt => Some((1, Type::Int)),
                Type::OptionStr => Some((1, Type::Str)),
                Type::OptionResultIntStr => Some((1, Type::ResultIntStr)),
                Type::ResultIntStr | Type::ResultIntInt => Some((0, Type::Int)),
                Type::ResultError(ok) if ok != ErrorOk::Void => Some((0, ok.ty())),
                _ => None,
            };
            if let Some((success_tag, ty)) = carrier {
                self.arity("Option/Result.expect", 1, args.len(), pos)?;
                // Restricted profile: dynamic messages would require a new runtime
                // panic-message ABI. Preserve the terminal-vs-ordinary distinction.
                if !matches!(&args[0].kind, ExprKind::Str(_)) {
                    return Err(type_err(args[0].pos, "expect requires a literal String message in this profile"));
                }
                let tmp = self.temp(recv.ty, pos)?;
                return Ok(TE { e: TExpr::AdtExpect { source: Box::new(recv), tmp, success_tag }, ty });
            }
        }
        // Declarations and imports cannot reuse a string member's name.
        if recv.ty == Type::Str && self.extension(recv.ty, name).is_none() {
            return self.string_method(recv, name, args, pos);
        }
        match recv.ty {
            Type::Class(c) if self.class_member(c, name).is_some() || self.extension(recv.ty, name).is_none() => {
                if matches!(&recv.e, TExpr::Local(slot) if self.shared_handles.contains(slot)) {
                    return Err(Diagnostic::new(pos, "E_SHARED_MUTATION",
                        "method dispatch through a frozen shared handle is not yet effect-proven"));
                }
                // A call on a loan may return copyable values, or an object that
                // the method made itself. Any other object could be the lender's.
                if matches!(&recv.e, TExpr::Local(slot) if self.loans.contains_key(slot)) {
                    if let Some(m) = self.g.classes[c as usize].methods.iter().find(|m| m.name == name && m.params.len() == args.len()) {
                        if matches!(m.ret, Type::Class(_) | Type::ActorRef(_) | Type::GeneratorInt)
                            && !(m.returns_new && matches!(m.ret, Type::Class(_)))
                        {
                            return Err(Diagnostic::new(pos, "E_BORROW",
                                "borrowed receiver cannot return an owned handle without result provenance"));
                        }
                    }
                }
                self.instance_call(recv, c, name, args, pos)
            }
            Type::ActorRef(a) => {
                let actor = &self.g.actors[a as usize];
                if name != "send" {
                    return Err(Diagnostic::new(
                        pos,
                        "E_UNSUPPORTED",
                        format!(
                            "calling actor methods directly ('{}.{name}') is not supported; send a message with send(...)",
                            actor.name
                        ),
                    ));
                }
                if actor.receive_idx.is_none() {
                    return Err(type_err(
                        pos,
                        format!(
                            "actor '{}' has no typed receive handler, so it cannot accept send",
                            actor.name
                        ),
                    ));
                }
                let (payload, actor_name) = (actor.payload, actor.name.clone());
                self.arity("ActorRef.send", 1, args.len(), pos)?;
                let v = self.value(&args[0])?;
                if v.ty != payload {
                    return Err(type_err(
                        args[0].pos,
                        format!(
                            "ActorRef.send mailbox value has type {} but '{actor_name}' receives {}",
                            self.tn(v.ty),
                            self.tn(payload)
                        ),
                    ));
                }
                let v = if let Some(field) = integer_mail_field(&self.g.classes, payload) {
                    // self.value above checked the explicit move, including
                    // live loans, shared handles, loop fences and later reuse.
                    if !matches!(args[0].kind, ExprKind::Ownership(OwnershipOp::Take, false, _)) {
                        return Err(Diagnostic::new(args[0].pos, "E_OWNERSHIP",
                            "nominal actor mail requires move! or take! of an owned local"));
                    }
                    self.field_get(v, &field.name, args[0].pos)?
                } else { v };
                self.imports.push(Import::ActorSend);
                Ok(TE {
                    e: TExpr::Send {
                        target: Box::new(recv),
                        value: Box::new(v),
                    },
                    ty: Type::Void,
                })
            }
            t => match self.extension(t, name) {
                Some(target) => self.extension_call(base, recv, target, name, args, pos),
                None => Err(type_err(pos, format!("{} has no method '{name}'", self.tn(t)))),
            },
        }
    }

    /// The field or method of this name that the current code may use.
    fn class_member(&self, c: u32, name: &str) -> Option<()> {
        accessible_member(&self.g.classes[c as usize], name, self.inside_class() == Some(c)).then_some(())
    }

    /// The extension active in this file for exactly this static receiver type and name.
    fn extension(&self, receiver: Type, name: &str) -> Option<(u32, Vec<Type>, Type)> {
        let class = match receiver { Type::Class(c) => Some(self.g.classes[c as usize].name.as_str()), _ => None };
        let generated = crate::extension_methods::callable_name(receiver, class, name)?;
        let scope = self.extension_scope.as_deref()?;
        let symbol = match self.g.extension_imports.iter().find(|a| a.scope == scope && a.name == generated) {
            Some(import) => import.symbol.clone(),
            None if scope.is_empty() => generated,
            None => crate::module_lower::member_name(scope, &generated),
        };
        let arity = *self.g.names.get(&symbol)?.first()?;
        self.g.sigs.get(&(symbol, arity)).cloned()
    }

    /// Lower `recv.name(args)` to a direct call; `recv` is evaluated first.
    fn extension_call(&mut self, base: &Expr, recv: TE, (idx, params, ret): (u32, Vec<Type>, Type),
        name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        if matches!(self.owner, Owner::FieldInit { .. }) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "calls in a field initializer"));
        }
        self.actor_call(idx, name, &params, ret, pos)?;
        self.arity(name, params.len() - 1, args.len(), pos)?;
        // A class receiver is lent until the last argument is evaluated.
        let g = self.g;
        let floor = self.call_loans;
        let recv = match g.receives.get(&idx).and_then(|passing| passing[0]) {
            Some(passing) => self.lend_receiver(name, base, recv, passing)?,
            None => recv,
        };
        let checked = self.args_of(idx, None, name, args, &params[1..]);
        while self.call_loans > floor { self.release(); }
        let mut targs = vec![recv];
        targs.extend(checked?);
        Ok(TE { e: TExpr::Call(idx, targs), ty: ret })
    }

    fn instance_call(&mut self, recv: TE, c: u32, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        let class = &self.g.classes[c as usize];
        let m = match class.methods.iter().find(|m| m.name == name && m.params.len() == args.len()) {
            Some(m) => m.clone(),
            None if class.methods.iter().any(|m| m.name == name) => {
                return Err(Diagnostic::new(pos, "E_ARITY",
                    format!("no matching arity for '{}.{name}' with {} argument(s)", class.name, args.len())));
            }
            None => {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNBOUND",
                    format!("class '{}' has no method '{name}'", class.name),
                ))
            }
        };
        let cname = class.name.clone();
        if m.is_static {
            return Err(type_err(
                pos,
                format!("'{cname}.{name}' is a static function; call it as {cname}.{name}(...)"),
            ));
        }
        if !m.public && self.inside_class() != Some(c) {
            return Err(Diagnostic::new(
                pos,
                "E_PRIVATE",
                format!("private method '{cname}.{name}' is accessible only from code declared in class {cname}"),
            ));
        }
        let label = format!("{cname}.{name}");
        self.arity(&label, m.params.len(), args.len(), pos)?;
        // Lowering evaluates the receiver before the arguments, and the
        // method uses it after all arguments have evaluated. A live local
        // receiver must therefore survive their evaluation. A receiver
        // already transferred into a temporary (`(take! x).method(...)`)
        // owns that value independently of the source local's moved state.
        let live_receiver = match &recv.e {
            TExpr::Local(slot) if !self.moved.contains_key(slot) => Some(*slot),
            _ => None,
        };
        let mut targs = vec![recv];
        targs.extend(self.args_of(m.idx, live_receiver, &label, args, &m.params)?);
        if live_receiver.is_some_and(|slot| self.moved.contains_key(&slot)) {
            return Err(Diagnostic::new(pos, "E_BORROW",
                "cannot move a method receiver while evaluating its arguments"));
        }
        if m.mutable_receiver {
            if live_receiver.is_some_and(|slot| self.read_only_params.contains(&slot)) {
                return Err(receives::read_only_param(pos));
            }
            let is_array = scalar_arrays::is_array(self.g, Type::Class(c)).is_some();
            // A mutable loan of the whole object is exclusive while it lives.
            let loan = live_receiver.and_then(|slot| self.loans.get(&slot));
            let lent_to_write = loan.is_some_and(|loan| loan.mutable && loan.field.is_none());
            if lent_to_write {
                if let Some(tr) = self.trace.as_mut() { tr.unavailable("a method that changes a lent object"); }
            }
            if (loan.is_some() && !lent_to_write) || live_receiver.is_some_and(|slot|
                self.loans.values().any(|loan| loan.owner == slot)) {
                return Err(Diagnostic::new(pos, "E_BORROW", if is_array {
                    "cannot change this array while it is lent, for example to a loop over it"
                } else { "mutable class method conflicts with an active receiver loan" }));
            }
            // Inside a method that changes the object, `self` is already the
            // exclusive owner its caller proved.
            let own = live_receiver == Some(0)
                && matches!(self.owner, Owner::Class { c: here, ctor: false, is_static: false } if here == c);
            let exclusive = live_receiver.is_some_and(|slot| {
                (own || self.fresh_class_roots.contains(&slot))
                    && self.scopes.iter().flatten().any(|local|
                        local.slot == slot && local.permissions.can_write_referent())
            });
            if !exclusive && !lent_to_write {
                return Err(Diagnostic::new(pos, "E_OWNERSHIP", if is_array {
                    "cannot change this array through this name; declare the array with let mut or val"
                } else { "mutable class method requires a fresh mutable owner without an active loan" }));
            }
        }
        Ok(TE {
            e: TExpr::Call(m.idx, targs),
            ty: m.ret,
        })
    }

    /// Read only syntactically stable argument types before selecting a
    /// target. No speculative consumption, effect execution or AST rewriting.
    /// More complex expressions need an explicitly typed local in this slice.
    fn overload_item(&self, arg: &Expr) -> R<crate::call_presence_v2::Item> {
        use crate::call_presence_v2::Item;
        let ty = match &arg.kind {
            ExprKind::Int(_) => Type::Int,
            ExprKind::Bool(_) => Type::Bool,
            ExprKind::Float(_) => Type::Float,
            ExprKind::Str(_) => Type::Str,
            ExprKind::Var(name) if name == "None" => return Ok(Item::UntypedNone),
            ExprKind::Var(name) if self.constant(name, arg.pos).is_some() => {
                let literal = self.constant(name, arg.pos).expect("just found");
                return self.overload_item(&literal);
            }
            ExprKind::Var(name) => self.lookup(name)
                .filter(|l| l.mail.is_none())
                .map(|l| l.ty)
                .ok_or_else(|| Diagnostic::new(arg.pos, "E_UNBOUND",
                    format!("unknown or unsupported overload argument '{name}'")))?,
            ExprKind::Call(name, args) if name == "Some" && args.len() == 1 => {
                match self.overload_item(&args[0])? {
                    Item::Typed(Type::Int) => Type::OptionInt,
                    Item::Typed(Type::Str) => Type::OptionStr,
                    Item::Typed(Type::ResultIntStr) => Type::OptionResultIntStr,
                    _ => return Err(type_err(arg.pos, "unsupported Some payload for typed overload")),
                }
            }
            _ => return Err(Diagnostic::new(arg.pos, "E_UNSUPPORTED",
                "typed overload argument needs a literal, typed binding, or supported Some payload")),
        };
        Ok(Item::Typed(ty))
    }

    /// `CELL(i, shift, mul, mask, add, rows [, value])` inside a generated accessor.
    fn layout_cell(&mut self, args: &[Expr], pos: Pos) -> R<TE> {
        let denied = || Diagnostic::new(pos, "E_INTERNAL", "malformed layout array accessor");
        let Owner::Class { c, ctor: false, is_static: false } = self.owner else { return Err(denied()) };
        if !self.g.classes[c as usize].name.starts_with(crate::layout_array_lower::CLASS_PREFIX) || args.len() < 6 {
            return Err(denied());
        }
        let TExpr::Local(index) = self.expr(&args[0])?.e else { return Err(denied()) };
        let mut part = [0u32; 5];
        for (slot, arg) in part.iter_mut().zip(&args[1..6]) {
            let TExpr::I64(n) = self.expr(arg)?.e else { return Err(denied()) };
            *slot = u32::try_from(n).map_err(|_| denied())?;
        }
        let map = crate::layout_array_lower::CellMap { shift: part[0], mul: part[1], mask: part[2], add: part[3] };
        let store = match args.get(6) { Some(v) => Some(Box::new(self.expr(v)?)), None => None };
        if store.as_ref().is_some_and(|v| v.ty != Type::Int) { return Err(denied()); }
        let ty = if store.is_some() { Type::Void } else { Type::Int };
        Ok(TE { e: TExpr::LayoutCell {
            obj: Box::new(TE { e: TExpr::Local(0), ty: Type::Class(c) }), index, rows: part[4], map, store }, ty })
    }

    fn call(&mut self, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        let named = crate::parser::Parser::has_named_arguments(args);
        if named && (!self.g.names.contains_key(name)
            || self.g.overloads.contains_key(&(name.to_string(), args.len()))
            || self.g.presence_families.contains_key(name))
        {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "named arguments require a direct function with an unambiguous signature"));
        }
        if crate::bounded_sequence_guest::is_marker(name) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "expected a bounded local collection with valid static keys and persistent operations"));
        }
        if name == crate::layout_array_lower::CELL { return self.layout_cell(args, pos); }
        self.reject_moved_error(name, pos)?;
        if self.lexical_error_slot(name).is_some() {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "lexical Error is not callable"));
        }
        if name == "\0is_omitted" {
            if self.owner != Owner::TopLevel || args.len() != 1 {
                return Err(Diagnostic::new(pos, "E_OMISSION_PROVENANCE", "is omitted requires an omittable formal"));
            }
            if let ExprKind::Var(n) = &args[0].kind {
                if let Some(local) = self.lookup(n) {
                    let hidden = format!("\0omitted:{}", local.slot);
                    if let Some(bit) = self.lookup(&hidden) {
                        return Ok(TE { e: TExpr::Local(bit.slot), ty: Type::Bool });
                    }
                }
            }
            return Err(Diagnostic::new(pos, "E_OMISSION_PROVENANCE", "is omitted requires an original omittable formal binding"));
        }
        if matches!(self.owner, Owner::FieldInit { .. }) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "calls in a field initializer"));
        }
        // Resolve a direct lexical instance call before considering *any*
        // file callable, including a same-name suspending function. Select
        // the family first so a bad argument list cannot escape to a global.
        if let Owner::Class { c, ctor: false, is_static: false } = self.owner {
            let class = &self.g.classes[c as usize];
            if !class.state_container
                && !matches!(name, "init" | "receive" | "And" | "Or" | "Xor" | "print"
                    | "task_context" | "task_cancel_requested" | "sleeper")
                && class.methods.iter().any(|m| !m.is_static && m.name == name)
            {
                if self.lookup(name).is_some()
                    || self.catch_views.iter().any(|(binder, _)| binder == name)
                    || self.recover_cursor.as_deref() == Some(name)
                    || self.recover_error.as_deref() == Some(name)
                {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                        format!("'{name}' is a local value, not a function")));
                }
                if self.cleanup_depth != 0 {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                        "implicit receiver capture in cleanup is not supported"));
                }
                if let Some(tr) = self.trace.as_mut() {
                    tr.unavailable("method call (receiver effect summary not exported)");
                }
                let receiver = Expr { kind: ExprKind::SelfRef, pos };
                return self.method_call(&receiver, name, args, pos);
            }
        }
        if self.g.starters.contains(&(name.to_string(), args.len())) {
            return Err(Diagnostic::new(pos, "E_SUSPEND", format!(
                "'{name}' starts a task: for now it can only be called from a susp fnc, or from an ordinary top-level fnc other than main")));
        }
        if self.g.suspending.contains(&(name.to_string(), args.len())) {
            return Err(Diagnostic::new(pos, "E_SUSPEND", format!(
                "'{name}' is a susp callable: call it with await inside a susp callable")));
        }
        if name == "sleeper" && !self.g.sigs.contains_key(&(name.to_string(), args.len())) {
            return Err(Diagnostic::new(pos, "E_SUSPEND",
                "sleeper(..) suspends: use 'await sleeper(..)' inside a susp callable"));
        }
        if name == "remote_actor" && self.lookup(name).is_none() {
            // First remote-send profile: only signed int actors and explicit,
            // constant, host-bound route slots. No dynamic tokens in Wasm.
            self.arity("remote_actor", 2, args.len(), pos)?;
            let actor_name=match &args[0].kind {
                ExprKind::Var(s) => s,
                _ => return Err(Diagnostic::new(args[0].pos,"E_ROUTE_ACTOR",
                    "remote_actor first argument must be an actor type name")),
            };
            let actor_idx=self.g.actor(actor_name).ok_or_else(||Diagnostic::new(
                args[0].pos,"E_ROUTE_ACTOR",format!("unknown actor type '{actor_name}'")))?;
            let actor=&self.g.actors[actor_idx as usize];
            if actor.receive_idx.is_none() || actor.payload != Type::Int {
                return Err(Diagnostic::new(pos,"E_ROUTE_TYPE",
                    "remote_actor v1 requires an actor receiving ActorMail<int>"));
            }
            let slot=match &args[1].kind {
                ExprKind::Int(Some(x)) if (1..=16).contains(x) => *x as u32,
                _ => return Err(Diagnostic::new(args[1].pos,"E_ROUTE_SLOT",
                    "remote_actor requires a literal route slot from 1 to 16")),
            };
            return Ok(TE{e:TExpr::RemoteActor(slot),ty:Type::ActorRef(actor_idx)});
        }
        if let Some(b) = match name {
            "And" => Some(Builtin::And),
            "Or" => Some(Builtin::Or),
            "Xor" => Some(Builtin::Xor),
            _ => None,
        } {
            if self.lookup(name).is_none() {
                // Array syntax is a bounded temporary pack in this profile,
                // not a general Array<bool> allocation or ownership claim.
                let pack = args.len() == 1 && matches!(&args[0].kind, ExprKind::Array(_));
                let values: &[Expr] = if pack {
                    let ExprKind::Array(items) = &args[0].kind else { unreachable!() };
                    // A directly supplied literal pack is reduced using pure
                    // Boolean operations after checking all its elements. The
                    // eager typed fold evaluates every reached element exactly
                    // once in source order, including after a decisive value.
                    // No observable array identity or storage escapes this call.
                    items
                } else { args };
                if !pack && values.len() < 2 {
                    return Err(Diagnostic::new(pos, "E_ARITY",
                        format!("{name} expects at least 2 bool arguments or one array literal")));
                }
                if values.len() > crate::parser::MAX_PARAMS {
                    return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT",
                        format!("{name} has too many boolean operands")));
                }
                // Check every source operand before emitting control flow,
                // including operands that will be skipped at runtime.
                let mut checked = Vec::with_capacity(values.len());
                for arg in values {
                    let next = self.value(arg)?;
                    if next.ty != Type::Bool {
                        return Err(type_err(arg.pos, format!("{name} needs bool arguments")));
                    }
                    checked.push(next);
                }
                let literal = |value| TE { e: TExpr::Bool(value), ty: Type::Bool };
                let mut iter = checked.into_iter();
                let Some(mut accumulated) = iter.next() else {
                    return Ok(literal(b == Builtin::And));
                };
                // Scalar And/Or use existing typed conditional lowering.
                // Array packs and XOR retain eager evaluation in source order.
                if !pack && b != Builtin::Xor {
                    if let Some(tr) = self.trace.as_mut() {
                        tr.unavailable("named Boolean conditional (needs canonical joins)");
                    }
                }
                for next in iter {
                    let e = match (pack, b) {
                        (false, Builtin::And) => TExpr::Ternary(
                            Box::new(accumulated), Box::new(next), Box::new(literal(false))),
                        (false, Builtin::Or) => TExpr::Ternary(
                            Box::new(accumulated), Box::new(literal(true)), Box::new(next)),
                        _ => TExpr::Builtin(b, Box::new(accumulated), Box::new(next)),
                    };
                    accumulated = TE { e, ty: Type::Bool };
                }
                return Ok(accumulated);
            }
        }
        if matches!(name, "stdio.print" | "stdio.println" | "stdio.log" | "stdio.stdout.write" | "stdio.out.write" | "process.stdout.write") {
            // The parser desugars `stdio.out << value` and the explicit
            // `writech stdio.out, value` through this checked builtin.
            // Never let a lexical binding named `stdio` be silently bypassed
            // by that syntactic rewrite: it denotes a different receiver.
            // Full stream capability dispatch can resolve shadowed names
            // when it is implemented.
            let capability = if name == "process.stdout.write" { "process" } else { "stdio" };
            if self.lookup(capability).is_some() || self.cleanup_io_shadow[usize::from(capability == "process")] || (name.ends_with(".write") && (self.g.names.contains_key(capability) || self.g.class(capability).is_some() || self.g.actor(capability).is_some() || self.g.enum_(capability).is_some())) {
                return Err(Diagnostic::new(pos, "E_IO_SHADOW",
                    "the builtin stdio capability is shadowed by a local binding; use an unshadowed handle"));
            }
            // New literal-record profile; preserve the existing single-value
            // print/println path (including dynamic values and legacy ABI).
            if name == "stdio.log" || (!name.ends_with(".write") && args.len() != 1) {
                use crate::static_stdio_display::{format_record, Literal, Mode, MAX_ARGUMENTS};
                let mode = match name {
                    "stdio.print" => Mode::Print,
                    "stdio.println" => Mode::Println,
                    _ => Mode::Log,
                };
                if args.len() > MAX_ARGUMENTS {
                    return Err(Diagnostic::new(pos, "E_ARITY", "stdio accepts at most 32 positional values"));
                }
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    let value = match &arg.kind {
                        ExprKind::Str(s) => Literal::Text(s),
                        ExprKind::Bool(b) => Literal::Bool(*b),
                        ExprKind::Int(Some(n)) if *n <= i64::MAX as u64 => Literal::Int(*n as i64),
                        ExprKind::Unary(UnOp::Neg, inner) => match &inner.kind {
                            ExprKind::Int(None) => Literal::Int(i64::MIN),
                            ExprKind::Int(Some(n)) if *n <= i64::MAX as u64 => Literal::Int(-(*n as i64)),
                            _ => return Err(Diagnostic::new(arg.pos, "E_STDOUT_LITERAL", "literal signed i64 required")),
                        },
                        _ => return Err(Diagnostic::new(arg.pos, "E_STDOUT_LITERAL",
                            "new static stdio record profile requires string, bool or signed i64 literals")),
                    };
                    values.push(value);
                }
                let text = format_record(mode, &values, MAX_STRING_DATA)
                    .map_err(|_| Diagnostic::new(pos, "E_SOURCE_LIMIT", "static stdio record exceeds byte budget"))?;
                let (offset, len) = self.string(&text, pos)?;
                self.imports.push(Import::PrintStr);
                // Complete LF/separators in one immutable data segment. The
                // empty print profile retains capability inventory but emits no sink call.
                return Ok(TE { e: TExpr::PrintStr { offset, len, newline: false }, ty: Type::Void });
            }
            let newline = name == "stdio.println";
            if args.len() != 1 {
                return Err(Diagnostic::new(
                    pos,
                    "E_ARITY",
                    format!("{name} takes 1 argument, found {}", args.len()),
                ));
            }
            if newline {
                self.imports.push(Import::PrintNewline);
            }
            if let ExprKind::Str(s) = &args[0].kind {
                let (offset, len) = self.string(s, pos)?;
                self.imports.push(Import::PrintStr);
                return Ok(TE {
                    e: TExpr::PrintStr { offset, len, newline },
                    ty: Type::Void,
                });
            }
            let v = self.value(&args[0])?;
            if name.ends_with(".write") && v.ty != Type::Str { return Err(type_err(args[0].pos, "stdout.write requires String")); }
            return match v.ty {
                Type::Float => {
                    self.imports.push(Import::PrintF64);
                    Ok(TE {
                        e: TExpr::Print {
                            value: Box::new(v),
                            newline,
                        },
                        ty: Type::Void,
                    })
                }
                Type::Str => {
                    self.imports.push(Import::PrintStr);
                    let tmp = self.temp(Type::Str, pos)?;
                    Ok(TE {
                        e: TExpr::PrintStrVal {
                            value: Box::new(v),
                            tmp,
                            newline,
                        },
                        ty: Type::Void,
                    })
                }
                Type::Int | Type::Bool => {
                    self.imports
                        .push(if v.ty == Type::Int { Import::PrintI64 } else { Import::PrintBool });
                    Ok(TE {
                        e: TExpr::Print {
                            value: Box::new(v),
                            newline,
                        },
                        ty: Type::Void,
                    })
                }
                Type::Class(c) => self.print_object(v, c, newline, pos),
                t => Err(Diagnostic::new(
                    args[0].pos,
                    "E_UNSUPPORTED",
                    format!("printing a {} value is not supported by the browser compiler yet", self.tn(t)),
                )),
            };
        }
        if self.lookup(name).is_some() {
            return Err(Diagnostic::new(
                pos,
                "E_UNSUPPORTED",
                format!("'{name}' is a local value, not a function"),
            ));
        }
        // A nominal class name may denote direct construction only when no
        // ordinary callable family owns that spelling. Preserve legacy
        // overload/arity errors and the local-shadow rejection above.
        if !self.g.names.contains_key(name) {
            if let Some(ci) = self.g.class(name) {
                if self.alias_constructor_supported(ci)
                    && !self.g.classes[ci as usize].methods.iter().any(|m| m.name == "new" || m.name == "make") {
                    return self.new_object(name, args, pos);
                }
            }
        }
        if let Some(family) = self.g.presence_families.get(name) {
            use crate::call_presence_v2::{self, Item, Origin, Error};
            let items = args.iter().map(|a| {
                if matches!(&a.kind, ExprKind::Var(n) if (n == "omit" || n == "_") && self.lookup(n).is_none()) {
                    Ok(Item::Hole)
                } else {
                    self.overload_item(a)
                }
            }).collect::<R<Vec<_>>>()?;
            let candidates = family.iter().map(|s| s.1.clone()).collect::<Vec<_>>();
            let plan = call_presence_v2::select(&candidates, &items).map_err(|err| {
                Diagnostic::new(pos, match err {
                    Error::Ambiguous => "E_AMBIGUOUS_OVERLOAD",
                    Error::NoMatch => "E_ARITY",
                    _ => "E_DUPLICATE",
                }, format!("omittable overload selection for '{name}' failed: {err:?}"))
            })?;
            let (idx, formals, ret) = family[plan.candidate].clone();
            self.actor_call(idx, name, &formals.iter().map(|f| f.ty).collect::<Vec<_>>(), ret, pos)?;
            let mut typed = Vec::new();
            let mut provenance = Vec::new();
            for (j, (formal, slot)) in formals.iter().zip(&plan.slots).enumerate() {
                let supplied = match slot.origin {
                    Origin::Supplied(i) => {
                        let value = self.consume_expected(&args[i], formal.ty)?;
                        if value.ty != formal.ty { return Err(type_err(pos, "selected argument type differs")); }
                        typed.push(value);
                        true
                    }
                    Origin::ExplicitHole(_) | Origin::Absent => {
                        if let Some(default) = self.g.omission_defaults[idx as usize][j].clone() {
                            let tmp = if formal.ty == Type::Int { 0 } else { self.temp(formal.ty, pos)? };
                            typed.push(constant_default(&default, formal.ty, tmp, pos, self.data)?);
                        } else {
                            let none = Expr { kind: ExprKind::Var("None".into()), pos };
                            typed.push(self.consume_expected(&none, formal.ty)?);
                        }
                        false
                    }
                };
                if formal.omittable {
                    provenance.push(TE { e: TExpr::Bool(!supplied), ty: Type::Bool });
                }
            }
            typed.extend(provenance);
            return Ok(TE { e: TExpr::Call(idx, typed), ty: ret });
        }
        let key = (name.to_string(), args.len());
        if let Some(family) = self.g.overloads.get(&key) {
            use crate::call_presence_v2::{self, Formal, Error};
            let items = args.iter().map(|a| self.overload_item(a)).collect::<R<Vec<_>>>()?;
            let candidates = family.iter().map(|s| s.1.iter().map(|&ty| Formal {
                ty, omittable: false, none_default: false, omission_default: false,
            }).collect::<Vec<_>>()).collect::<Vec<_>>();
            let plan = call_presence_v2::select(&candidates, &items).map_err(|err| {
                Diagnostic::new(pos, match err {
                    Error::Ambiguous => "E_AMBIGUOUS",
                    Error::NoMatch => "E_TYPE",
                    _ => "E_DUPLICATE",
                }, format!("typed overload selection for '{name}' failed: {err:?}"))
            })?;
            let (idx, params, ret) = family[plan.candidate].clone();
            self.actor_call(idx, name, &params, ret, pos)?;
            // The ordinary ownership/type checker still verifies every operand
            // against the selected signature, in source order, exactly once.
            let targs = self.args_of(idx, None, name, args, &params)?;
            return Ok(TE { e: TExpr::Call(idx, targs), ty: ret });
        }
        let (idx, params, ret) = match self.g.sigs.get(&key) {
            Some(s) => s.clone(),
            None => {
                return Err(match self.g.names.get(name) {
                    Some(arities) => Diagnostic::new(
                        pos,
                        "E_ARITY",
                        format!(
                            "call arity mismatch: '{name}' takes {} argument(s), found {}",
                            arities.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" or "),
                            args.len()
                        ),
                    ),
                    None if self.g.class(name).is_some() => Diagnostic::new(
                        pos,
                        "E_NEW_REQUIRED",
                        format!("'{name}' is a class; create instances with new {name}(...)"),
                    ),
                    None if self.constant(name, pos).is_some() =>
                        type_err(pos, format!("'{}' is a constant, not a function", crate::module_lower::written_name(name))),
                    None => Diagnostic::new(pos, "E_UNBOUND", format!("unknown name '{name}'")),
                })
            }
        };
        self.actor_call(idx, name, &params, ret, pos)?;
        let targs = if named {
            self.named_args_of(idx, name, args, &params, pos)?
        } else {
            self.args_of(idx, None, name, args, &params)?
        };
        Ok(TE {
            e: TExpr::Call(idx, targs),
            ty: ret,
        })
    }

    /// An actor may call the functions of its file and those it imports. What
    /// a function does is known once every body is checked; see `call_effect`.
    fn actor_call(&self, idx: u32, name: &str, params: &[Type], ret: Type, pos: Pos) -> R<()> {
        let Owner::Actor { a } = self.owner else { return Ok(()) };
        let me = self.g.actors[a as usize].name.as_str();
        if self.g.funcs.get(idx as usize).is_none_or(|f| f.name == "main") {
            return Err(Diagnostic::new(pos, "E_ISOLATION", format!("actor '{me}' cannot call '{name}', which starts the program")));
        }
        for &ty in params.iter().chain([&ret]) {
            actor_type_ok(self.g, me, ty, pos)?;
            if matches!(ty, Type::GeneratorInt | Type::FutureInt | Type::Callable(_) | Type::Error
                | Type::ResultError(_) | Type::GenericResult(_)) {
                return Err(Diagnostic::new(pos, "E_ISOLATION", format!(
                    "actor '{me}' cannot call '{name}': an actor does not pass or receive a {} here", self.tn(ty))));
            }
        }
        self.g.actor_calls.borrow_mut().push((a, idx, pos));
        Ok(())
    }

    /// The Java reference's string members (TypeChecker string member
    /// table) that lower without allocation.
    fn string_method(&mut self, recv: TE, name: &str, args: &[Expr], pos: Pos) -> R<TE> {
        let (op, arity) = match name {
            "trim" => (StrOp::Trim, 0),
            "starts_with" => (StrOp::StartsWith, 1),
            "ends_with" => (StrOp::EndsWith, 1),
            "contains_literal" => (StrOp::Contains, 1),
            _ => return Err(string_member_err(name, pos)),
        };
        let label = format!("string.{name}");
        self.arity(&label, arity, args.len(), pos)?;
        let arg = match args.first() {
            Some(a) => {
                let v = self.value(a)?;
                if v.ty != Type::Str {
                    return Err(type_err(a.pos, format!("{label} needs a string argument, found {}", self.tn(v.ty))));
                }
                Some(Box::new(v))
            }
            None => None,
        };
        Ok(TE {
            ty: if op == StrOp::Trim { Type::Str } else { Type::Bool },
            e: TExpr::Str(op, Box::new(recv), arg),
        })
    }

    fn string(&mut self, s: &str, pos: Pos) -> R<(u32, u32)> {
        store_string(self.data, s, pos)
    }

    /// `Name{a=1, b=true}`: the Java reference's object rendering.
    fn print_object(&mut self, v: TE, c: u32, newline: bool, pos: Pos) -> R<TE> {
        if scalar_arrays::is_array(self.g, v.ty).is_some() {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "printing a whole array is not supported yet; print its elements in a loop"));
        }
        let class = &self.g.classes[c as usize];
        if data_enums::is_owning_class(&class.name) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED", format!(
                "printing a {} value is not supported by the browser compiler yet", self.tn(v.ty))));
        }
        // Internal scalar products retain real guest-heap field storage but
        // display their documented positional notation, not the compiler's
        // private synthesized class name. User code cannot spell the reserved
        // product name prefix; shape_lower rejects attempted forgery.
        let product_style = if class.name.starts_with(crate::shape_lower::PREFIX) {
            if class.name.starts_with("__atto_shape_tuple_") { 1u8 }
            else if class.name.starts_with("__atto_shape_entry_") { 3u8 }
            else { 0u8 }
        } else if pairs::is_pair(self.g, v.ty).is_some() { 2u8 } else { 0u8 };
        let mut text = match product_style {
            1 => "(".to_owned(),
            2 => "Pair(".to_owned(),
            3 => "Entry(".to_owned(),
            _ => format!("{}{{", class.name),
        };
        let mut plan: Vec<(String, Option<(u32, Type)>)> = Vec::new();
        for (i, f) in class.fields.iter().enumerate() {
            if let Type::Enum(_) | Type::Data(_) = f.ty {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    format!("printing class '{}' with enum field '{}' is not supported yet", class.name, f.name),
                ));
            }
            if i > 0 {
                text.push_str(", ");
            }
            if product_style == 0 {
                text.push_str(&f.name);
                text.push('=');
            }
            plan.push((std::mem::take(&mut text), Some((f.slot, f.ty))));
        }
        text.push(if product_style == 0 { '}' } else { ')' });
        plan.push((text, None));
        let mut pieces = Vec::new();
        for (s, field) in plan {
            let (off, len) = self.string(&s, pos)?;
            pieces.push(PrintPiece::Str(off, len));
            if let Some((offset, ty)) = field {
                self.imports.push(match ty {
                    Type::Int => Import::PrintI64,
                    Type::Float => Import::PrintF64,
                    Type::Str => Import::PrintStr,
                    _ => Import::PrintBool,
                });
                pieces.push(PrintPiece::Field(offset, ty));
            }
        }
        self.imports.push(Import::PrintStr);
        let tmp = self.temp(Type::Class(c), pos)?;
        Ok(TE {
            e: TExpr::PrintObj {
                obj: Box::new(v),
                tmp,
                pieces,
                newline,
            },
            ty: Type::Void,
        })
    }
}


/// Check proposed nominal actor interfaces *inside the production AST*.
/// This does not typecheck the concrete method bodies or enable codegen.
/// It prevents duplicate or incompatible in-actor/out-of-line declarations.
pub fn check_target_actor_interface(program: &Program) -> R<()> {
    let Some(interface) = &program.actor_interface else { return Ok(()); };
    for (i, name) in interface.forwards.iter().enumerate() {
        if interface.forwards[..i].contains(name) {
            return Err(Diagnostic::new(Pos::default(), "E_DUPLICATE",
                format!("duplicate forward actor '{name}'")));
        }
    }
    for (i, actor) in program.actors.iter().enumerate() {
        if !interface.forwards.contains(&actor.name) {
            return Err(Diagnostic::new(actor.pos, "E_UNBOUND",
                format!("actor definition '{}' has no matching declaration", actor.name)));
        }
        if program.actors[..i].iter().any(|a| a.name == actor.name) {
            return Err(Diagnostic::new(actor.pos, "E_DUPLICATE",
                format!("duplicate concrete actor '{}'", actor.name)));
        }
        let owner = interface.forwards.iter().position(|n| n == &actor.name)
            .expect("validated actor declaration");
        for method in interface.methods.iter().filter(|m| m.owner as usize == owner) {
            if method.name == "receive" {
                return Err(Diagnostic::new(method.pos, "E_SIGNATURE",
                    "receive is a sealed actor lifecycle handler"));
            }
            if actor.fields.iter().any(|f| f.name == method.name) {
                return Err(Diagnostic::new(method.pos, "E_DUPLICATE",
                    format!("receiver '{}.{}' collides with actor state", actor.name, method.name)));
            }
            for inside in &actor.methods {
                if inside.name == method.name && inside.params.len() == method.params.len() {
                    let equal = inside.ret == method.ret &&
                        inside.public == method.public &&
                        inside.params.iter().zip(&method.params).all(|(a,b)| a.ty == b.ty);
                    return Err(Diagnostic::new(method.pos,
                        if equal { "E_DUPLICATE" } else { "E_SIGNATURE" },
                        format!("receiver '{}.{}' collides with in-actor method",
                            actor.name, method.name)));
                }
            }
        }
    }
    Ok(())
}

/// Any return/throw/raise/cursor delegation anywhere in `body`, including
/// nested blocks: a finally block must never replace the pending outcome.
fn exits_anywhere(body: &[TStmt]) -> bool {
    stmt_exists(body, &|s| matches!(s,
        TStmt::Return(_) | TStmt::Throw(_) | TStmt::Raise(_) | TStmt::RecoverNext))
}

/// Whether any statement in `body` (recursively) satisfies `f`.
pub(crate) fn stmt_exists(body: &[TStmt], f: &dyn Fn(&TStmt) -> bool) -> bool {
    body.iter().any(|s| f(s) || match s {
        TStmt::If(arms, other) => arms.iter().any(|(_, b)| stmt_exists(b, f))
            || other.as_ref().is_some_and(|b| stmt_exists(b, f)),
        TStmt::Loop { body, update, .. } => stmt_exists(body, f) || stmt_exists(update, f),
        TStmt::ForIn { body, .. } => stmt_exists(body, f),
        TStmt::Block(b) | TStmt::StateCriticalWrite(b) => stmt_exists(b, f),
        TStmt::Try { body, catch, finally, .. } => stmt_exists(body, f)
            || catch.as_ref().is_some_and(|b| stmt_exists(b, f))
            || finally.as_ref().is_some_and(|b| stmt_exists(b, f)),
        TStmt::Defer { body, .. } | TStmt::Recover { body, .. } => stmt_exists(body, f),
        _ => false,
    })
}

/// Identity-free admitted scalars: value copies, never ownership roots.
/// Strings and scalars are values: naming one never lends or moves it.
fn is_value(t: Type) -> bool {
    matches!(t, Type::Int | Type::Narrow(_) | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_))
}

fn arrow_field_loan(pos: Pos) -> Diagnostic {
    Diagnostic::new(pos, "E_BORROW", "'<-' can borrow only an object that a local names, not one in a field yet")
}

/// The right side of a local's `<-`.
enum ArrowSource<'e> {
    /// A named object: a read-only loan.
    Loan(&'e Expr),
    /// A value, a new object or an explicit `take!`/`copy!`: the same as `=`.
    Owned(&'e Expr),
    /// Anything else: only a value result is admitted.
    Checked,
}

fn is_copy_scalar(t: Type) -> bool {
    matches!(t, Type::Int | Type::Narrow(_) | Type::Bool | Type::Float | Type::Str | Type::Enum(_) | Type::Data(_)
        | Type::OptionInt | Type::OptionStr | Type::ResultIntStr | Type::ResultIntInt | Type::ResultError(_) | Type::OptionResultIntStr)
}

// ---------------------------------------------------------------------------
// Opt-in AttoIndex fact recording (`index_export`). Only reached when
// `FnCx::ix` is `Some`; the ordinary checker path is the `*_checked` methods.
// Every name is resolved through the live lexical scope, so the recorded
// binding is the compiler's own resolution (shadowing is exact).
// ---------------------------------------------------------------------------
impl FnCx<'_> {
    /// Bindings read by `e`, resolved in the current scope, plus coverage gaps.
    fn ix_slots(&self, e: &Expr) -> (Vec<u32>, Vec<&'static str>) {
        let (slots, _, gaps) = self.ix_sources(e);
        (slots, gaps)
    }

    /// `Owner` name for state-field keys (`Counter.total`).
    fn ix_owner_name(&self) -> Option<String> {
        match self.owner {
            Owner::Class { c, .. } => self.g.classes.get(c as usize).map(|x| x.name.clone()),
            Owner::Actor { a } => self.g.actors.get(a as usize).map(|x| x.name.clone()),
            _ => None,
        }
    }

    /// Bindings and `self` state fields read by `e`, plus coverage gaps.
    fn ix_sources(&self, e: &Expr) -> (Vec<u32>, Vec<String>, Vec<&'static str>) {
        let mut names = Vec::new();
        let mut gaps = Vec::new();
        crate::index_export::expr_names(e, &mut names, &mut gaps);
        let owner = self.ix_owner_name();
        let mut out = Vec::new();
        let mut fields = Vec::new();
        for (n, _) in names {
            if let Some(f) = n.strip_prefix("self.") {
                if let Some(o) = &owner {
                    let k = format!("{o}.{f}");
                    if !fields.contains(&k) { fields.push(k); }
                }
            } else if let Some(l) = self.lookup(&n) {
                if !out.contains(&l.slot) { out.push(l.slot); }
            }
        }
        (out, fields, gaps)
    }

    fn ix_callee(&self, e: &Expr, te: &TE) -> Option<crate::index_export::Callee> {
        use crate::index_export::Callee;
        let actor = |a: u32| self.g.actors.get(a as usize).map(|x| x.name.clone());
        Some(match (&e.kind, &te.e) {
            (ExprKind::Call(..) | ExprKind::MethodCall(..) | ExprKind::New(..), TExpr::Call(i, _)) => Callee::Func(*i),
            (ExprKind::Spawn(..), TExpr::Spawn(a)) => Callee::Spawn(actor(*a)?),
            (ExprKind::Spawn(n, _), _) => Callee::Spawn(n.clone()),
            (ExprKind::MethodCall(..), TExpr::Send { target, .. }) => Callee::Send(match target.ty {
                Type::ActorRef(a) => actor(a),
                _ => None,
            }),
            // Building a variant of an enum calls nothing.
            (ExprKind::New(c, _), _) if crate::ast::variant_parts(c).is_some() => return None,
            (ExprKind::New(c, _), _) => Callee::Named(format!("{c}.constructor")),
            (ExprKind::Call(n, _), _) => Callee::Builtin(n.clone()),
            (ExprKind::MethodCall(base, m, _), _) => {
                let recv = match &base.kind { ExprKind::Var(v) => v.as_str(), _ => "?" };
                Callee::Builtin(format!("{recv}.{m}"))
            }
            _ => return None,
        })
    }

    fn ix_expr(&mut self, e: &Expr) -> R<TE> {
        // Never export the speculative ordinary AST as an extra call item.
        // The index profile is explicitly incomplete until it has selected
        // the same receiver-aware AST before statement provenance analysis.
        if matches!(&e.kind, ExprKind::MethodCall(_, m, _) if m == crate::parser::SIGNED_BARE_CALL) {
            if let Some(ix) = self.ix.as_mut() { ix.gap("signed callable candidate provenance is not indexed"); }
            return self.expr_checked(e);
        }
        if let ExprKind::Var(n) = &e.kind {
            if let Some(slot) = self.lookup(n).map(|l| l.slot) {
                if let Some(ix) = self.ix.as_mut() { ix.reference(slot, false, e.pos); }
            }
        }
        if let ExprKind::Member(base, _) | ExprKind::MethodCall(base, _, _) = &e.kind {
            if let ExprKind::Var(n) = &base.kind {
                if let Some(slot) = self.lookup(n).map(|l| l.slot) {
                    if let Some(ix) = self.ix.as_mut() { ix.reference(slot, false, base.pos); }
                }
            }
        }
        let field = match &e.kind {
            ExprKind::Member(base, f) if matches!(base.kind, ExprKind::SelfRef) => Some(f),
            ExprKind::StateRead(f) => Some(f),
            _ => None,
        };
        if let (Some(f), Some(o)) = (field, self.ix_owner_name()) {
            if let Some(ix) = self.ix.as_mut() { ix.field_ref(format!("{o}.{f}"), false, e.pos); }
        }
        let r = self.expr_checked(e);
        if let Ok(te) = &r {
            // Record only successful class constructor resolution, not an
            // allocation guessed from a name or from a lowered byte size.
            if let (ExprKind::New(class, _), Type::Class(ci), TExpr::Call(target, _)) =
                (&e.kind, te.ty, &te.e)
            {
                if let Some(info) = self.g.classes.get(ci as usize) {
                    if info.new_idx == *target {
                        if let Some(ix) = self.ix.as_mut() {
                            ix.heap_sites.insert((e.pos.line, e.pos.col));
                            if ix.checked_new_sites.len() < 4096 && class.len() <= 1024 {
                                ix.checked_new_sites.push(crate::index_export::CheckedNewSite {
                                    class: class.clone(), pos: e.pos, direct_return: false,
                                });
                            } else {
                                ix.checked_new_overflow = true;
                            }
                        }
                    }
                }
            }
            if let Some(callee) = self.ix_callee(e, te) {
                // An extension's receiver is its callee's first formal.
                let receiver = match (&e.kind, &te.e) {
                    (ExprKind::MethodCall(base, name, _), TExpr::Call(idx, targs)) if targs.first()
                        .and_then(|recv| self.extension(recv.ty, name))
                        .is_some_and(|target| target.0 == *idx) => Some(&**base),
                    _ => None,
                };
                let args: &[Expr] = match &e.kind {
                    ExprKind::Call(_, a) | ExprKind::New(_, a) | ExprKind::MethodCall(_, _, a) => a,
                    _ => &[],
                };
                let mut reads = Vec::new();
                let mut direct = Vec::new();
                let mut gaps = Vec::new();
                for a in receiver.into_iter().chain(args) {
                    let (s, g) = self.ix_slots(a);
                    reads.push(s);
                    gaps.extend(g);
                    direct.push(matches!(a.kind, ExprKind::Var(_)));
                }
                if let Some(ix) = self.ix.as_mut() {
                    for g in gaps { ix.gap(g); }
                    ix.call(callee, e.pos, reads, direct);
                }
            }
        }
        if let Some(ix) = self.ix.as_mut() {
            match &e.kind {
                ExprKind::Lambda { .. } => ix.gap("closure bodies are not indexed"),
                ExprKind::Task { .. } | ExprKind::SuspLambda { .. } | ExprKind::SpawnTask { .. } =>
                    ix.gap("task bodies are not indexed"),
                ExprKind::Ternary(..) => ix.gap("ternary arms are not guard-indexed"),
                _ => {}
            }
        }
        r
    }

    fn ix_stmt(&mut self, s: &Stmt) -> R<TStmt> {
        use crate::index_export::{init_relation, stmt_pos, Callee, Node};
        if let Some(p) = stmt_pos(s) {
            if let Some(ix) = self.ix.as_mut() { ix.site(p); }
        }
        let pre = match s {
            Stmt::Bind { init, .. } => Some(self.ix_sources(init)),
            Stmt::Assign { value, .. } => Some(self.ix_sources(value)),
            Stmt::Return(Some(e), _) => Some(self.ix_sources(e)),
            Stmt::FieldAssign { target, value, .. } if matches!(target.kind, ExprKind::SelfRef) =>
                Some(self.ix_sources(value)),
            _ => None,
        };
        let assigned = match s {
            Stmt::Assign { name, .. } => self.lookup(name).map(|l| (l.slot, l.ty)),
            _ => None,
        };
        // A match is indexed as one guard on its subject (arms are a gap).
        let match_guard = if let Stmt::Match { subject, pos, .. } = s {
            self.guard_seq += 1;
            let (reads, _) = self.ix_slots(subject);
            self.ix.as_mut().map(|ix| {
                ix.gap("match arms are guarded by the subject only");
                ix.push_guard("match", *pos, 0, reads, Vec::new())
            })
        } else { None };
        // Limit the evidence join to sites observed while checking THIS
        // statement. A source position alone is not an allocation identity.
        let new_start = self.ix.as_ref().map_or(0, |ix| ix.checked_new_sites.len());
        let r = self.stmt_checked(s);
        if let (Stmt::Return(Some(src), _), Ok(TStmt::Return(Some(v)))) = (s, &r) {
            if let (ExprKind::New(class, _), Type::Class(ci), TExpr::Call(target, _)) =
                (&src.kind, v.ty, &v.e)
            {
                if self.g.classes.get(ci as usize).is_some_and(|c| c.new_idx == *target) {
                    if let Some(ix) = self.ix.as_mut() {
                        if let Some(sites) = ix.checked_new_sites.get_mut(new_start..) {
                            // Only a unique observed constructor in this statement
                            // can be joined to the checked direct return.
                            let mut matching = sites.iter_mut().filter(|site|
                                site.class == *class && site.pos == src.pos);
                            if let Some(site) = matching.next() {
                                if matching.next().is_none() { site.direct_return = true; }
                            }
                        }
                    }
                }
            }
        }
        if match_guard.is_some() {
            if let Some(ix) = self.ix.as_mut() { ix.pop_guard(); }
        }
        let (Ok(ts), Some((reads, fields, gaps))) = (&r, pre) else { return r };
        let call_of = |v: &TE, src: &Expr| match (&v.e, &src.kind) {
            (TExpr::Call(i, _), ExprKind::Call(..) | ExprKind::MethodCall(..) | ExprKind::New(..)) =>
                Some(Callee::Func(*i)),
            _ => None,
        };
        let target = match (s, ts) {
            (Stmt::Bind { name, init, pos, .. }, _) =>
                self.lookup(name).map(|l| (Node::Slot(l.slot), l.slot, l.ty, init, *pos)),
            (Stmt::Assign { value, pos, .. }, _) =>
                assigned.map(|(slot, ty)| (Node::Slot(slot), slot, ty, value, *pos)),
            (Stmt::Return(Some(e), pos), _) => Some((Node::Ret, u32::MAX, self.ret, e, *pos)),
            (Stmt::FieldAssign { field, value, pos, .. }, _) => {
                let owner = self.ix_owner_name();
                owner.map(|o| {
                    let k = format!("{o}.{field}");
                    if let Some(ix) = self.ix.as_mut() { ix.field_ref(k.clone(), true, *pos); }
                    (Node::Field(k), u32::MAX, Type::Int, value, *pos)
                })
            }
            _ => None,
        };
        let value = match ts {
            TStmt::Set(_, v) | TStmt::Return(Some(v)) => Some(v),
            TStmt::FieldSet { value, .. } | TStmt::StateFieldWrite { value, .. } => Some(value),
            _ => None,
        };
        if let (Some((dst, slot, ty, src, pos)), Some(ix)) = (target, self.ix.as_mut()) {
            for g in gaps { ix.gap(g); }
            if slot != u32::MAX { ix.reference(slot, true, pos); }
            match value.and_then(|v| call_of(v, src)) {
                Some(callee) => ix.flow(dst, Node::CalleeRet(callee), "RETURNED_FROM", pos),
                None => {
                    let rel = init_relation(src, is_copy_scalar(ty));
                    for r in reads { ix.flow(dst.clone(), Node::Slot(r), rel, pos); }
                    for f in fields { ix.flow(dst.clone(), Node::Field(f), "DERIVED_FROM", pos); }
                }
            }
        }
        r
    }
}

impl FnCx<'_> {
    /// Enter a guarded region (no-op unless indexing).
    fn ix_guard(&mut self, form: &'static str, cond: Option<&Expr>, pos: Pos, arm: u32, negates: &[u32]) -> Option<u32> {
        self.guard_seq += 1;
        self.ix.as_ref()?;
        let reads = match cond { Some(c) => self.ix_slots(c).0, None => Vec::new() };
        let pos = cond.map(|c| c.pos).unwrap_or(pos);
        self.ix.as_mut().map(|ix| ix.push_guard(form, pos, arm, reads, negates.to_vec()))
    }

    fn ix_unguard(&mut self, g: Option<u32>) {
        if g.is_some() { if let Some(ix) = self.ix.as_mut() { ix.pop_guard(); } }
    }
}

impl FnCx<'_> {
    /// Saturating coverage counter increment for a new (or re-checked) site;
    /// `None` unless `--coverage` is active for this body.
    fn cov_hit(&mut self, kind: &'static str, detail: &str, pos: Pos) -> Option<TStmt> {
        self.cov_hit_at(kind, detail, pos, None, None)
    }

    /// Probe for the statement about to be checked, keyed like its index
    /// site. Every caller of `stmt` must insert it before that statement.
    fn cov_stmt(&mut self, stmt: &Stmt) -> Option<TStmt> {
        self.cov_fn.as_ref()?;
        let pos = crate::index_export::stmt_pos(stmt).filter(|p| p.line != 0)?;
        let kind = if matches!(stmt, Stmt::Throw(..) | Stmt::Raise(..)) { "error" } else { "region" };
        let ordinal = Some(self.cov_next_statement);
        self.cov_hit_at(kind, "", pos, ordinal, None)
    }

    /// Branch-arm probe keyed by that arm's own guard (`<fn>/g<n>`).
    fn cov_branch(&mut self, detail: &str, pos: Pos, guard: u32) -> Option<TStmt> {
        self.cov_hit_at("branch", detail, pos, None, Some(guard))
    }

    fn cov_hit_at(&mut self, kind: &'static str, detail: &str, pos: Pos, statement: Option<usize>, guard: Option<u32>) -> Option<TStmt> {
        let (index, f) = self.cov_fn.as_ref()?;
        let event = self.cov_next_event;
        self.cov_next_event += 1;
        let g = crate::coverage_export::site(*index, f, event, statement, guard, kind, detail, pos)?;
        let get = || TE { e: TExpr::GlobalGet(g), ty: Type::Int };
        let max = TE { e: TExpr::I64(crate::coverage_export::MAX), ty: Type::Int };
        let one = TE { e: TExpr::I64(1), ty: Type::Int };
        let below = TE { e: TExpr::Bin(BinOp::Lt, Box::new(get()), Box::new(max)), ty: Type::Bool };
        let inc = TE { e: TExpr::Bin(BinOp::Add, Box::new(get()), Box::new(one)), ty: Type::Int };
        Some(TStmt::GlobalSet(g, TE { e: TExpr::Ternary(Box::new(below), Box::new(inc), Box::new(get())), ty: Type::Int }))
    }
}
