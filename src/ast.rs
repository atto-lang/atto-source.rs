//! Untyped syntax tree produced by the parser.

use crate::diag::Pos;
use crate::collection_layout_plan::Storage;

/// Source widths whose full unsigned or signed range fits an i64 carrier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Narrow { I8, I16, I32, U8, U16, U32 }

impl Narrow {
    pub fn bounds(self) -> (i64, i64) {
        match self {
            Self::I8 => (i8::MIN.into(), i8::MAX.into()),
            Self::I16 => (i16::MIN.into(), i16::MAX.into()),
            Self::I32 => (i32::MIN.into(), i32::MAX.into()),
            Self::U8 => (0, u8::MAX.into()),
            Self::U16 => (0, u16::MAX.into()),
            Self::U32 => (0, u32::MAX.into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Int,
    Narrow(Narrow),
    Bool,
    Void,
    /// `float` / `f64`: IEEE-754 binary64 (Java `double`).
    Float,
    /// `string` / `String`: immutable UTF-8 text, a view into the module's
    /// string data (no heap).
    Str,
    /// Unresolved user type name: index into [`Program::type_names`].
    /// The checker replaces it with `Class` or `Enum`.
    Named(u32),
    /// Unresolved `ActorRef<Name>`: index into [`Program::type_names`].
    NamedRef(u32),
    /// Canonically interned nominal Array<T, layout=...> specialization.
    /// The index refers to Program::array_types. No implicit storage is granted.
    Array(u32),
    /// Source-level `fnc(T1, T2) -> R` signature. The index refers to a
    /// canonical, compiler-interned signature in `Program::type_names`.
    /// This type is recognized and checked, but cannot yet be represented
    /// as a runtime value or Wasm function-table entry.
    Callable(u32),
    /// Instance of `Program::classes[i]` (a heap reference).
    Class(u32),
    /// Value of `Program::enums[i]`.
    Enum(u32),
    /// A value of an enum with fields or type parameters, with its type
    /// arguments (`check::data_enums`): a handle to one immutable tagged
    /// record, so copying the handle copies the value.
    Data(u32),
    /// `Poll<int>` as written: `Program::enum_types[i]`.
    EnumOf(u32),
    /// `ActorRef<A>` for `Program::actors[i]`: a copyable mailbox capability.
    ActorRef(u32),
    /// First executable ADT profiles; their payloads use the checked module heap.
    /// Other generic instantiations reject without emitting an artifact.
    OptionInt,
    OptionStr,
    ResultIntStr,
    /// Interned source-level Result<Ok,Err> instantiation in Program::generic_results.
    /// The normal checker preserves both type arguments and enforces nominal
    /// identities; unsupported guest layouts cannot be erased to ResultIntStr.
    GenericResult(u32),
    /// Result<int,int>: integer error codes (core/result v1).
    ResultIntInt,
    /// Result<T,Error>: Err keeps the identity of the Error that was caught.
    ResultError(ErrorOk),
    /// First nested ADT profile: Some(Result<int,string>) or None.
    /// Generic ADT instantiations remain deliberately restricted.
    OptionResultIntStr,
    /// Bounded, owned guest-Wasm generator handle for the admitted subset.
    GeneratorInt,
    /// `Future<int>`: an opaque host-issued task token (atto.task.v1). It is
    /// only produced by `task { }` and only consumed by `await`.
    FutureInt,
    /// Compiler-internal immutable Error identity; source value admission is gated.
    Error,
}

/// The payloads that Result<T,Error> can carry in this compiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ErrorOk { Int, Bool, Float, Str, Void }

impl ErrorOk {
    pub fn of(ty: Type) -> Option<Self> {
        Some(match ty {
            Type::Int => Self::Int,
            Type::Bool => Self::Bool,
            Type::Float => Self::Float,
            Type::Str => Self::Str,
            Type::Void => Self::Void,
            _ => return None,
        })
    }

    pub fn ty(self) -> Type {
        match self {
            Self::Int => Type::Int,
            Self::Bool => Type::Bool,
            Self::Float => Type::Float,
            Self::Str => Type::Str,
            Self::Void => Type::Void,
        }
    }
}

impl Type {
    /// Name of a scalar type. User types are named by the checker, which
    /// knows the declaration tables.
    pub fn name(self) -> &'static str {
        match self {
            Type::Int => "int",
            Type::Narrow(Narrow::I8) => "i8",
            Type::Narrow(Narrow::I16) => "i16",
            Type::Narrow(Narrow::I32) => "i32",
            Type::Narrow(Narrow::U8) => "u8",
            Type::Narrow(Narrow::U16) => "u16",
            Type::Narrow(Narrow::U32) => "u32",
            Type::Bool => "bool",
            Type::Void => "void",
            Type::Float => "float",
            Type::Str => "string",
            Type::OptionInt => "Option<int>",
            Type::OptionStr => "Option<string>",
            Type::ResultIntStr => "Result<int,string>",
            Type::GenericResult(_) => "Result<T,E>",
            Type::EnumOf(_) => "enum with type arguments",
            Type::ResultIntInt => "Result<int,int>",
            Type::ResultError(ok) => match ok {
                ErrorOk::Int => "Result<int,Error>",
                ErrorOk::Bool => "Result<bool,Error>",
                ErrorOk::Float => "Result<float,Error>",
                ErrorOk::Str => "Result<string,Error>",
                ErrorOk::Void => "Result<void,Error>",
            },
            Type::OptionResultIntStr => "Option<Result<int,string>>",
            Type::GeneratorInt => "Generator<int>",
            Type::FutureInt => "Future<int>",
            Type::Error => "Error",
            Type::Callable(_) => "fnc(...)->...",
            Type::Array(_) => "Array<T,layout=...>",
            _ => "object",
        }
    }
}

/// One canonical generic Array specialization. The frontends resolve this
/// against nominal declarations; layout alone never authorizes guest storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArrayType {
    pub element: String,
    pub layout: Storage,
    pub pos: Pos,
}

#[derive(Clone, Debug, Default)]
pub struct Program {
    pub funcs: Vec<Func>,
    pub classes: Vec<ClassDecl>,
    pub contracts: Vec<ContractDecl>,
    pub enums: Vec<EnumDecl>,
    pub actors: Vec<ActorDecl>,
    /// Optional non-executable out-of-line actor interface in the production AST.
    /// Executable actor code still uses the normal actors field above.
    pub actor_interface: Option<ActorInterface>,
    /// Spellings referenced by `Type::Named` / `Type::NamedRef`, plus
    /// canonical compiler-interned source callable signatures.
    pub type_names: Vec<(String, Pos)>,
    /// Interned Array specializations shared by all ordinary declarations.
    pub array_types: Vec<ArrayType>,
    /// The `crate::scalar_array` types that the source names, as bits.
    pub scalar_arrays: u8,
    /// The `crate::pair_value` types that this program may use, as bits.
    pub pairs: u8,
    pub has_array_literal: bool,
    /// `import extension` bindings resolved by the file linker.
    pub(crate) extension_imports: Vec<crate::extension_methods::Activation>,
    /// Real nominal declarations retained by the regular production AST
    /// instead of being silently reinterpreted as scalar classes.
    pub newtypes: Vec<NewtypeDecl>,
    /// Canonically interned parameterized Result types; each argument is a
    /// real AST Type and retains the source position for diagnostics.
    pub generic_results: Vec<GenericResultType>,
    /// Every written `Poll<...>`, as a type or before a variant.
    pub enum_types: Vec<EnumType>,
    /// What bases and interfaces that were lowered before parsing require of
    /// a method's receiver. Checked once the bodies show which methods write.
    pub receiver_rules: Vec<ReceiverRule>,
    /// Methods that a class took from a declaration in another module: where
    /// the name is written, and that declaration.
    pub inherited: Vec<(Pos, String)>,
    /// `define const` declarations of the file and of its modules.
    pub consts: Vec<ConstDecl>,
}

/// `define const T name = value;`. Without a type it is a name that the linker
/// wrote for an `import const`, and the value is the imported constant.
#[derive(Clone, Debug)]
pub struct ConstDecl {
    pub name: String,
    pub pos: Pos,
    pub ty: Option<Type>,
    pub value: Expr,
}

/// `class.method` stands in for `origin.method`, whose receiver is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverRule {
    pub class: String,
    pub method: String,
    pub origin: String,
    /// An interface method states its receiver exactly. An inherited method
    /// only has a rule when it is written `(self)`.
    pub interface: bool,
    pub mutable: bool,
}

/// Bounded opaque i64 newtype descriptor. Physical guest layout and an
/// owned RangeError runtime must both be proven before this can be emitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewtypeDecl {
    pub name: String,
    pub pos: Pos,
    pub representation: Type,
    pub low: i64,
    pub high: i64,
    pub public: bool,
}

/// Source-order stable generic Result instantiation. Argument erasure is
/// forbidden: Result<Port,RangeError> is not Result<int,string>.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenericResultType {
    pub ok: Type,
    pub err: Type,
    pub pos: Pos,
}

/// An enum with written type arguments, each by position or by name.
#[derive(Clone, Debug)]
pub struct EnumType {
    pub name: String,
    pub args: Vec<(Option<String>, Type, Pos)>,
    pub pos: Pos,
}

/// Target-only nominal actor interface retained in the production Program AST.
/// Indices in method ActorRef types refer to forwards, NOT executable actors.
/// The backend must not emit this partial interface.
#[derive(Clone, Debug)]
pub struct ActorInterface {
    pub namespace: Option<String>,
    pub forwards: Vec<String>,
    pub methods: Vec<ActorInterfaceMethod>,
}

/// Typed out-of-line receiver signature; its body is not lowered.
#[derive(Clone, Debug)]
pub struct ActorInterfaceMethod {
    pub owner: u32,
    pub name: String,
    pub params: Vec<Param>,
    pub ret: Type,
    pub mutable: bool,
    pub public: bool,
    pub pos: Pos,
}

/// Class-field visibility is independent of ownership and binding mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldVisibility { Private, Package, Public }

/// Who may assign a field after its initializer ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldMode {
    /// `name: T = e`, `final ...`, `val`/`const` fields: never reassigned.
    Final,
    /// Explicit `mut T name = e` or `let T name = e`. This browser-subset
    /// mode currently permits constructor assignment, while methods still
    /// have read-only `self`; it does not prove mutable receiver semantics.
    Constructor,
    /// Actor-owned state, or a protected state-container field whose writes
    /// require the typed, checked critical-write scope.
    ActorState,
}

/// Independently records the declared class-field binding contract.
/// FieldMode remains the currently supported storage/constructor authority;
/// distinct source modifiers must not be erased into that coarse mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldBinding {
    Let,
    Val,
    Final,
    Const,
    ActorState,
}

impl FieldBinding {
    /// Rebinding must also be authorized by a writable receiver or unique loan.
    pub fn rebindable(self) -> bool {
        matches!(self, Self::Let | Self::ActorState)
    }

    /// Whether a class field with this binding may omit its initializer and
    /// be assigned in the constructor instead.
    pub fn may_defer(self) -> bool {
        matches!(self, Self::Final | Self::Val | Self::Let)
    }
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub pos: Pos,
    pub ty: Type,
    pub visibility: FieldVisibility,
    pub mode: FieldMode,
    /// Binding mode is independent of primitive/nonprimitive field type.
    pub binding: FieldBinding,
    /// Declared without let, val, final or const. A method may not write it
    /// (atto-spec decisions/2026-12-31-method-receivers-and-field-writes.md).
    pub implicit_binding: bool,
    /// Requests writes through the referent; does not grant name rebinding.
    pub referent_mutable: bool,
    /// Initializer is optional only for a class `final` field whose exact
    /// once-only assignment is proved on every successful constructor path.
    /// Other fields, including actors, still require declaration initializers.
    pub init: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct Method {
    /// The method changes its object, so a call needs a writable owner.
    /// Written as `(mut self)` or worked out by check::receiver_effects.
    pub mutable_receiver: bool,
    /// Written as `(self)`: a checked promise not to change the object.
    pub readonly_receiver: bool,
    pub override_member: bool,
    pub name: String,
    pub pos: Pos,
    pub public: bool,
    pub is_static: bool,
    pub params: Vec<Param>,
    pub ret: Type,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct Constructor {
    pub pos: Pos,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
}

/// `[pub] define class Name as { member } end` (grammar.ebnf `class_decl`).
#[derive(Clone, Debug)]
pub struct ClassDecl {
    pub bases: Vec<(String, Pos)>,
    pub implements: Vec<(String, Pos)>,
    pub name: String,
    pub pos: Pos,
    pub public: bool,
    /// Distinct nominal protected-state declaration, never an ordinary class.
    /// Only a restricted Worker-local scalar backend has executable lowering.
    pub state_container: bool,
    pub fields: Vec<Field>,
    pub ctor: Option<Constructor>,
    pub methods: Vec<Method>,
}

/// `define enum Name as Variant ... end`: the oreslang-source.llvm v1 design
/// contract spelling (contracts/v1/design/enum_pattern_cases.json). The Java
/// reference parser does not admit it yet.
#[derive(Clone, Debug)]
pub struct EnumDecl {
    pub name: String,
    pub pos: Pos,
    /// The type parameters, each with its default.
    pub params: Vec<(String, Pos, Option<Type>)>,
    pub variants: Vec<(String, Pos)>,
    /// The named fields of each variant, in the order of `variants`.
    pub fields: Vec<Vec<(String, Type, Pos)>>,
}

impl EnumDecl {
    /// Whether a value needs a record. Without one it is only a number.
    pub fn is_data(&self) -> bool { !self.params.is_empty() || self.fields.iter().any(|fields| !fields.is_empty()) }
}

/// `Level.High { by: 2 }` is an `ExprKind::New` whose name holds the variant and
/// the labels as written. No class can have such a name, and every pass that
/// walks the arguments of `new` also walks the values of the fields.
/// Written type arguments follow the owner as `#` and an index into
/// `Program::enum_types`.
pub fn variant_name(owner: &str, variant: &str, labels: &[String]) -> String {
    format!("{owner}.{variant}{{{}", labels.join(","))
}

/// The owner, the variant and the labels of a name from `variant_name`.
pub fn variant_parts(name: &str) -> Option<(&str, &str, Vec<&str>)> {
    let (path, labels) = name.split_once('{')?;
    let (owner, variant) = path.rsplit_once('.')?;
    Some((owner, variant, labels.split(',').filter(|label| !label.is_empty()).collect()))
}

/// One sealed actor ingress. Its single parameter is always ActorMail<T>.
#[derive(Clone, Debug)]
pub struct Receive {
    pub pos: Pos,
    pub mail: String,
    /// The T of the ActorMail<T> parameter.
    pub payload: Type,
    /// Declared `susp`/`suspends` and able to await. `desugar` clears it when
    /// the body never suspends: such a receive runs in one turn.
    pub suspends: bool,
    pub body: Vec<Stmt>,
}

/// Declared actor scheduling/isolation mode. Untrusted and shared modes
/// remain fail-closed in the browser Wasm guest until real TenantVM fencing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActorKind {
    #[default]
    Default,
    Serial,
    Isolated,
    Shared,
    Untrusted,
}

/// Actor persistence is nominal and cannot be inferred from user code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActorPersistenceMode {
    #[default]
    Volatile,
    /// Developer-defined load_state/save_state hooks and storage.
    Persistent,
    /// Compiler/runtime-managed disk commits, without user storage hooks.
    Durable,
}

/// Parsed full persistence hook signature. Body is intentionally not typed
/// or lowered while this restricted browser backend cannot run storage I/O.
#[derive(Clone, Debug)]
pub struct ActorPersistenceHook {
    pub name: String,
    pub pos: Pos,
    pub body_provided: bool,
}

/// Explicit application DATA effect; absence is legacy, not Never.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorSendEffect {
    Never,
    Payload(Type),
}

/// `define actor Name as ... end` or `actor Name ... end` (Java Parser).
#[derive(Clone, Debug)]
pub struct ActorDecl {
    pub name: String,
    pub pos: Pos,
    pub kind: ActorKind,
    pub persistence: ActorPersistenceMode,
    pub persistence_hooks: Vec<ActorPersistenceHook>,
    pub receives: Option<Type>,
    pub sends: Option<ActorSendEffect>,
    pub fields: Vec<Field>,
    pub receive: Option<Receive>,
    pub methods: Vec<Method>,
}

/// Explicit effect clauses are an upper-bound contract when supplied.
/// Absence of a clause list retains source compatibility with the legacy
/// inferred-effect mode; a partial list forbids omitted throw/raise effects.
/// Fatal panics remain a distinct runtime channel and are NOT statically
/// certified by this browser compiler's exception-effect inference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeclaredEffects {
    pub throws: bool,
    pub raises: bool,
    pub panics: bool,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub pos: Pos,
    /// Explicit `fnc *gen` modifier; not inferred from `yield`.
    pub is_generator: bool,
    /// Explicit `susp` / `suspends` effect: lowered to a resumable task
    /// state machine (atto.task.v1); only such callables may `await`.
    pub is_suspending: bool,
    /// Explicit effect contract: no externally observable effects or impure calls.
    pub is_pure: bool,
    /// Present when the caller declares one or more exceptional channels.
    pub declared_effects: Option<DeclaredEffects>,
    pub params: Vec<Param>,
    pub ret: Type,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub enum DefaultLiteral {
    Int(i64),
    Str(String),
    None,
}

/// `mut` or `rebind` in front of a parameter: the caller may write `take!`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Receives {
    pub rebind: bool,
    /// `mut`: the body may write through the parameter.
    pub writes: bool,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub receives: Option<Receives>,
    /// Independent name-position omission marker; never an Option type tag.
    pub omittable: bool,
    pub none_default: Option<DefaultLiteral>,
    pub omission_default: Option<DefaultLiteral>,
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
    pub pos: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindKind {
    /// `let mut`, kept apart from `let` only when owner permissions are checked.
    LetMutOwner,
    /// `val`
    Val,
    /// `const`: initializer must be a compile-time constant
    Const,
    /// `let`
    Let,
}

impl BindKind {
    /// Whether the name can be assigned again. Independent of object writes.
    pub const fn can_rebind(self) -> bool {
        matches!(self, Self::Let | Self::LetMutOwner)
    }
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Bind {
        kind: BindKind,
        name: String,
        ty: Option<Type>,
        init: Expr,
        pos: Pos,
    },
    Assign {
        name: String,
        value: Expr,
        pos: Pos,
    },
    /// Lexical scope admission for protected state writes, retained through
    /// the typed frontend so a class field cannot manufacture write authority.
    StateWrite {
        body: Vec<Stmt>,
        pos: Pos,
    },
    /// `target.field = value`; only `self.field` is admitted by the checker.
    FieldAssign {
        target: Expr,
        field: String,
        value: Expr,
        /// Written `set target.field <- value`, where `=` may mean something else.
        arrow: bool,
        pos: Pos,
    },
    Expr(Expr),
    /// Ordinary guest failure. The checker admits only throw Error(string).
    /// Wasm's fatal traps, panics and host exceptions are never this signal.
    Throw(Expr, Pos),
    /// Escalated failure (`raise Error(..)`): bypasses ordinary `catch`
    /// and `trap`; only a registered `recover` or the root boundary sees it.
    Raise(Expr, Pos),
    /// Compiler-owned synchronous telemetry scope with an opaque lexical alias.
    UsingTelemetry {
        operation: String,
        alias: String,
        body: Vec<Stmt>,
        pos: Pos,
    },
    /// `try { } [catch (Error e) { }] [finally { }]` (defer-recover-unwind-v1).
    Try {
        body: Vec<Stmt>,
        /// Binder name and handler of the single admitted `catch (Error e)`.
        catch: Option<(String, Vec<Stmt>)>,
        finally: Option<Vec<Stmt>>,
        pos: Pos,
    },
    /// `defer { ... };`, `defer _ -> { ... };`, `defer || -> { ... };`,
    /// or `defer (|T a| -> _ -> { ... })(value);`.
    /// Factory arguments are evaluated exactly once at registration.
    Defer {
        params: Vec<(String, Type, Pos)>,
        body: Vec<Stmt>,
        args: Vec<Expr>,
        pos: Pos,
    },
    /// `recover (|T a, ..| -> |err, c| -> { ... })(args);` registers a
    /// recovery callback whose factory arguments are evaluated once, now.
    Recover {
        params: Vec<(String, Type, Pos)>,
        err: String,
        cursor: String,
        body: Vec<Stmt>,
        args: Vec<Expr>,
        pos: Pos,
    },
    Yield(Expr, Pos),
    YieldFrom(Expr, Pos),
    Return(Option<Expr>, Pos),
    If {
        arms: Vec<(Expr, Vec<Stmt>)>,
        otherwise: Option<Vec<Stmt>>,
        pos: Pos,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
        pos: Pos,
    },
    Loop {
        body: Vec<Stmt>,
        pos: Pos,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        update: Option<Box<Stmt>>,
        body: Vec<Stmt>,
        pos: Pos,
    },
    /// Pull-driven `for value in generator do ... done` iteration.
    ForIn {
        name: String,
        source: Expr,
        body: Vec<Stmt>,
        pos: Pos,
    },
    Break(Pos),
    Continue(Pos),
    Block(Vec<Stmt>),
    /// `match subject over on P -> { } ... end` (canonical, source-ordered)
    /// or the legacy `match [first] subject P -> { } ... end`.
    Match {
        subject: Expr,
        arms: Vec<MatchArm>,
        pos: Pos,
    },
}

#[derive(Clone, Debug)]
pub enum Pattern {
    /// Compiler-only success gate in a conditional-return match. The parser
    /// never admits this as a user pattern; checking expands it into a typed
    /// exhaustive match with an ordinary return on the approved branch.
    Approval { binding: String, selectors: Option<(Vec<i64>, Vec<bool>)> },
    /// `_`, or `else` in the legacy form
    Wild,
    Int(i64),
    /// Bounded constant integer membership, not an array-valued pattern.
    InInts(Vec<i64>),
    /// Statically known scalar type tests; no runtime tag fabrication.
    StaticTypes(Vec<Type>),
    /// Compile-time-only scalar pattern disjunction; erased by checking.
    ConstSet { ints: Vec<i64>, bools: Vec<bool>, types: Vec<Type> },
    Bool(bool),
    /// lower-case name: binds the subject
    Bind(String),
    /// `Enum.Variant` (oreslang-source.llvm v1 enum design spelling)
    Variant(String, String),
    /// Tagged built-in ADT variant, optionally binding the payload.
    Adt(String, Option<String>),
    /// `Level.High { by }` or `High { by }`: the named fields, in any order.
    /// `High` alone has no owner and no fields; the subject tells its enum.
    Fields { owner: Option<String>, variant: String, names: Vec<(String, Pos)> },
}

impl Pattern {
    /// The names that an arm with this pattern declares.
    pub fn names(&self) -> Vec<&String> {
        match self {
            Pattern::Bind(name) | Pattern::Adt(_, Some(name)) | Pattern::Approval { binding: name, .. } => vec![name],
            Pattern::Fields { names, .. } => names.iter().map(|(name, _)| name).collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Vec<Stmt>,
    pub pos: Pos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
    BitNot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    LShr,
    AShr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    /// `,` inside an if/while condition: eager, left-to-right AND
    And,
    /// `|` inside an if/while condition: eager, left-to-right OR
    Or,
    /// `xor`: eager Boolean exclusive or, bool operands only. `^^` parses as
    /// `BitXor` and the checker selects its meaning from the operand types.
    Xor,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^^",
            BinOp::Xor => "xor",
            BinOp::Shl => "<<<",
            BinOp::LShr => ">>>",
            BinOp::AShr => "ashr",
            BinOp::Eq => "eq",
            BinOp::Ne => "neq",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => ",",
            BinOp::Or => "|",
        }
    }
}

/// Lambda bodies distinguish an implicit-return expression, a single
/// terminated statement, and a braced multi-statement block.
#[derive(Clone, Debug)]
pub enum LambdaBody {
    Expression(Box<Expr>),
    Statement(Box<Stmt>),
    Block(Vec<Stmt>),
}

/// Explicit Atto ownership operators, not pointer address syntax.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnershipOp {
    Borrow, Copy, DeepCopy, Take, Share, Freeze, Weak, Pin, Drop,
    /// Contextual `<-` in a let/set binding. Distinct from legacy take semantics.
    BindingTransfer,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    /// Integer literal. `None` is 2^63, only legal as the operand of unary minus.
    Int(Option<u64>),
    /// float literal, as `f64::to_bits`
    Float(u64),
    Bool(bool),
    Str(String),
    Var(String),
    Unary(UnOp, Box<Expr>),
    /// `trap! x` or `trap x`, which mean the same: evaluates its operand once,
    /// catches only an ordinary guest throw and gives a Result<T,Error>.
    Trap(Box<Expr>),
    /// Prefix ownership: borrow! x, borrow! mut x, copy! x, copy!! x,
    /// take! x, share! x, freeze! x, weak! x, pin! x, drop! x.
    /// lt! a is a lifetime binder, never a runtime expression.
    /// Syntax does not confer runtime rights: unproven operations fail closed.
    Ownership(OwnershipOp, bool, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Sequence(Vec<Stmt>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    /// Expression-level `: T` (static ascription) or `as T` (checked explicit cast).
    /// The expected type is propagated into contextual ADT constructors;
    /// unsupported runtime conversions are rejected, never emitted unchecked.
    Ascribe(Box<Expr>, Type, bool), // bool: explicit `as` spelling
    /// Postfix `?`: unwrap Ok/Some or propagate Err/None from the caller.
    Propagate(Box<Expr>),
    /// `name(args)` or the qualified builtins `stdio.print` / `stdio.println`.
    Call(String, Vec<Expr>),
    /// `self`
    SelfRef,
    /// Compiler-recognized immutable by-value projection from an explicit
    /// `handle_state(critical-read |s| -> s.field)` scope. Never ordinary
    /// class member access: the checker must prove a protected state lease.
    StateRead(String),
    /// `new Class(args)`
    New(String, Vec<Expr>),
    /// `spawn Actor()`, and whether it names its supervisor (`under workers`).
    Spawn(String, bool),
    /// `base.name`: field read, `Enum.Variant`, or `mail.value`.
    Member(Box<Expr>, String),
    /// `base.name(args)`: method, `Class.static(args)` or `ref.send(v)`.
    MethodCall(Box<Expr>, String, Vec<Expr>),
    /// Syntax-only checked element access; browser guest lowering is gated.
    Index(Box<Expr>, Box<Expr>),
    /// Syntax-only half-open, optionally strided slice; bounds have distinct AST nodes.
    Slice {
        base: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        step: Option<Box<Expr>>,
    },
    /// Contextual expansion inside arrays or argument lists only.
    Spread(Box<Expr>),
    /// Syntax-only sequence literal. Browser guest allocation is not lowered.
    Array(Vec<Expr>),
    /// Parsed lambda signature/body. The browser backend deliberately rejects
    /// callable values until closure capture and runtime types are implemented.
    Lambda {
        params: Vec<String>,
        /// One source type spelling (or inference marker) per parameter.
        /// The checker rejects malformed lengths rather than truncating zip.
        parameter_types: Vec<Option<String>>,
        return_type: Option<String>,
        body: LambdaBody,
    },
    /// `await operand`: legal only inside a suspending callable.
    Await(Box<Expr>),
    /// `task { body }` (a Future<int>) or `do task { body }` (detached).
    /// Desugared by task_lower into a synthetic suspending callable.
    Task { body: Vec<Stmt>, detached: bool },
    /// Desugared `task { }`: start the synthetic suspending callable `func`
    /// with by-value captures `args`.
    SpawnTask { func: String, args: Vec<Expr>, detached: bool },
    /// Duration literal in milliseconds (`100ms`, `2s`); only `sleeper(..)`
    /// admits it in this profile.
    Duration(u64),
    /// `susp |[T] p, ..| [: R] -> body`: a direct-call suspending lambda.
    /// task_desugar lowers a `val` binding of it to a synthetic susp callable.
    SuspLambda { params: Vec<(String, Option<Type>)>, ret: Option<Type>, body: Vec<Stmt> },
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub pos: Pos,
}

impl Expr {
    /// The operands of `Integer.div_trunc`, `Integer.rem` or `Integer.mod`.
    pub(crate) fn integer_operation(&self) -> Option<(&Expr, &Expr)> {
        match &self.kind {
            ExprKind::MethodCall(base, name, args)
                if matches!(&base.kind, ExprKind::Var(n) if n == "Integer")
                    && matches!(name.as_str(), "div_trunc" | "rem" | "mod") =>
            {
                match args.as_slice() {
                    [a, b] => Some((a, b)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The parser spells `x && y` as `x ? y : false` and `x || y` as
    /// `x ? true : y`, giving the literal the position of the whole
    /// expression. A literal written in source has a position of its own.
    pub fn is_short_circuit(&self) -> bool {
        matches!(&self.kind, ExprKind::Ternary(_, yes, no)
            if (matches!(no.kind, ExprKind::Bool(false)) && no.pos == self.pos)
                || (matches!(yes.kind, ExprKind::Bool(true)) && yes.pos == self.pos))
    }

    /// Move the reported position, for example to an opening parenthesis,
    /// without losing the short-circuit spelling.
    pub fn at(mut self, pos: Pos) -> Expr {
        let short_circuit = self.is_short_circuit();
        if let ExprKind::Ternary(_, yes, no) = &mut self.kind {
            if short_circuit {
                let literal = if matches!(no.kind, ExprKind::Bool(false)) && no.pos == self.pos { no } else { yes };
                literal.pos = pos;
            }
        }
        self.pos = pos;
        self
    }
}

#[derive(Clone, Debug)]
pub struct ContractDecl {
    pub name: String,
    pub pos: Pos,
    pub public: bool,
    pub interface: bool,
    pub methods: Vec<Method>,
}
