//! Recursive-descent parser for the browser AttoLang subset.
//!
//! The grammar follows `docs/grammar.ebnf` (Oreslang v0.6) in the Java
//! reference compiler and spec chapter 16. Constructs outside the admitted
//! subset are recognised and rejected with `E_UNSUPPORTED` rather than being
//! mis-parsed or silently approximated.

use crate::ast::*;
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

/// Closed scheduling field vocabulary. Syntax-only, not admission authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacementField {
    Affinity,
    Telemetry,
    MaxParallelism,
}

/// Ordered expressions are retained for later typing and caller evaluation.
#[derive(Debug)]
pub enum PlacementSyntax {
    Fields(Vec<(PlacementField, Expr)>),
    Policy(Expr),
}

pub const MAX_DEPTH: u32 = 128;
/// Guard the much heavier recursive lambda-type / lambda-body frames on
/// small Rust test-worker stacks before generic parser depth is exhausted.
const MAX_LAMBDA_TYPE_DEPTH: u32 = 48;
// Share the eight-level stack budget across ordinary and suspending lambdas.
const MAX_LAMBDA_NESTING: u32 = 8;
pub const MAX_FUNCS: usize = 1024;
pub const MAX_PARAMS: usize = 32;
/// Members (fields, methods, constructor, receive) in one class or actor,
/// and variants in one enum.
pub const MAX_MEMBERS: usize = 256;
/// Bound on the height of any syntax tree the parser builds. Left-associative
/// operator chains (`a + b + ...`) and `elif` arms are parsed iteratively but
/// produce trees that the checker, emitter and `Drop` walk recursively, so
/// each chain link counts against this budget as well as each nested level.
pub const MAX_TREE_HEIGHT: u32 = 256;

/// Words reserved by the reference lexer (spec chapter 16 keyword table).
const RESERVED: &[&str] = &[
    "unsafe", "sync", "task", "pipe", "rpipe",
    "define",
    "def",
    "module",
    "namespace",
    "contract",
    "conforms",
    "class",
    "struct",
    "interface",
    "trait",
    "type",
    "types",
    "typeof",
    "abstract",
    "extends",
    "implements",
    "impl",
    "import",
    "from",
    "as",
    "using",
    "fnc",
    "routine",
    "pure",
    "async",
    "suspends",
    "generator",
    "yield",
    "nlex",
    "return",
    "begin",
    "self",
    "super",
    "static",
    "pub",
    "private",
    "const",
    "val",
    "let",
    "mut",
    "if",
    "guard",
    "then",
    "else",
    "elif",
    "elseif",
    "fi",
    "do",
    "done",
    "end",
    "while",
    "for",
    "of",
    "loop",
    "block",
    "break",
    "continue",
    "switch",
    "match",
    "maybe",
    "matches",
    "over",
    "default",
    "try",
    "catch",
    "finally",
    "throw",
    "raise",
    "panic",
    "recover",
    "trap",
    "defer",
    "actor",
    "persistent",
    "durable",
    "isoactor",
    "shared",
    "untrusted",
    "spawn",
    "stop",
    "rt",
    "await",
    "nb",
    "cb",
    "select",
    "readch",
    "writech",
    "eq",
    "neq",
    "is",
    "new",
    "true",
    "false",
    "null",
    "void",
    "obj",
    "arr",
    "cpu",
    "gpu",
    "quantum",
];

/// Statement-leading keywords that name real AttoLang features this compiler
/// does not lower yet. They are rejected, never approximated.
const UNSUPPORTED_STMT: &[&str] = &[
    "using",
    "maybe",
    "switch",
    "try",
    "select",
    "defer",
    "throw",
    "raise",
    "panic",
    "recover",
    "trap",
    "spawn",
    "await",
    "actor",
    "persistent",
    "durable",
    "isoactor",
    "define",
    "import",
    "async",
    "yield",
    "nb",
    "cb",
    "readch",
    "writech",
    "rt",
    "class",
    "struct",
    "module",
    "namespace",
    "interface",
    "trait",
    "type",
    "generator",
    "critical",
    "stop",
];

const UNSUPPORTED_TYPES: &[&str] = &[
    "f32",
    "decimal",
    "complex",
    "complex64",
    "complex128",
    "bigint",
    "i8",
    "i16",
    "i32",
    "i64",
    "u8",
    "u16",
    "u32",
    "u64",
    "uint",
    "Symbol",
    "Option",
    "Result",
    "Array",
    "List",
    "Vector",
    "Slice",
    "Tuple",
    "FixedArray",
    "FixedList",
    "Map",
    "Set",
    "char",
    "byte",
    "Pointer", // compiler-known builtin; this subset must never accept it as a user class
];

// Compiler-owned ownership/synchronization intrinsics; not executable yet.
// Cell and RefCell remain valid *user class names* in the existing language.
// Their generic synchronization behavior is not granted by this policy.
const UNLOWERED_OWNERSHIP_TYPES: &[&str] = &[
    "Atomic", "AtomicRef", "AtomicBool", "AtomicInt", "AtomicLong",
    "AtomicI8", "AtomicI16", "AtomicI32", "AtomicI64",
    "AtomicU8", "AtomicU16", "AtomicU32", "AtomicU64",
    "Arc", "Weak", "Box", "Rc",
    "Mutex", "RwLock", "MutexGuard", "RwLockReadGuard", "RwLockWriteGuard",
    "UnsafeCell",
];

pub fn is_unlowered_ownership_intrinsic(name: &str) -> bool {
    UNLOWERED_OWNERSHIP_TYPES.contains(&name)
}

fn reject_intrinsic_type_name(name: &str, pos: Pos) -> R<()> {
    if is_unlowered_ownership_intrinsic(name) {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
            format!("ownership or synchronization intrinsic '{name}' is not lowered by this compiler")));
    }
    Ok(())
}

// Temporary syntax marker, consumed only by checked static callable lowering.
pub(crate) const APPLY_TUPLE_LITERAL_NAME: &str = "$atto_apply_tuple_literal";
// Alternating static string labels and expression operands; consumed only by checked callable lowering.
pub(crate) const APPLY_RECORD_LITERAL_NAME: &str = "$atto_apply_record_literal";

// Shared with Tuple preprocessing: the token boundary rule must never
// disagree about which commas belong to a grouped bare invocation.
// Signed operands are handled by the separate receiver-aware follow-up.
// Do not intercept ordinary numeric member arithmetic in this slice.
pub(crate) const SCALAR_SET_TEMP_PREFIX: &str = "$atto_set_value_";
const NESTED_SET_MARKER: &str = "$atto_nested_set";
pub(crate) const SIGNED_BARE_CALL: &str = "$atto_signed_bare_call";
pub(crate) const SIGNED_TUPLE_CANDIDATE: &str = "$atto_signed_tuple:";
pub(crate) fn bare_direct_operand_start(tokens: &[Token]) -> bool {
    let [callee, first, ..] = tokens else { return false; };
    let Tok::Ident(name) = &callee.tok else { return false; };
    if is_reserved(name) || first.pos.line < callee.pos.line
        || (first.pos.line == callee.pos.line
            && first.pos.col <= callee.pos.col.saturating_add(name.chars().count() as u32)) {
        return false;
    }
    matches!(&first.tok, Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Duration(_))
        || matches!(&first.tok, Tok::Ident(n) if n == "true" || n == "false")
}
pub(crate) fn bare_call_operand_start(tokens: &[Token]) -> bool {
    let [member, first, ..] = tokens else { return false; };
    if first.pos.line < member.pos.line
        || (first.pos.line == member.pos.line
            && first.pos.col <= member.pos.col.saturating_add(4)) {
        return false;
    }
    match &first.tok {
        Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Duration(_) => true,
        Tok::Minus | Tok::Plus => first.pos.line == member.pos.line,
        Tok::Ident(n) => matches!(n.as_str(), "true" | "false" | "new" | "self" |
            "borrow" | "copy" | "take" | "share" | "freeze" | "weak" | "pin" | "drop" | "mut")
            || (!is_reserved(n) && !matches!(n.as_str(), "ashr" | "eq" | "neq" | "is" | "as" | "matches" | "and" | "or")),
        _ => false,
    }
}
pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}

#[derive(Clone)]
pub struct Parser {
    toks: Vec<Token>,
    i: usize,
    depth: u32,
    /// Height of the tree path being built; see [`MAX_TREE_HEIGHT`].
    height: u32,
    /// Nonzero while parsing an if/while condition head, where `,` and `|` are
    /// boolean AND / OR (spec chapter 16).
    cond: u32,
    /// A ternary's middle arm must leave ':' to its ternary separator.
    ascription_colon: bool,
    /// Explicit lambda nesting is independently bounded to avoid stack
    /// exhaustion before generic parser recursion counters can fire.
    lambda_nesting: u32,
    /// Spellings of user type references, see `Type::Named`.
    type_names: Vec<(String, Pos)>,
    /// Canonically interned nominal Array<T, layout=...> type parameters.
    array_types: Vec<ArrayType>,
    /// Scope of an explicit generator function body.
    in_generator: bool,
    in_suspending: bool,
    keyword_if_arm: bool,
    signed_alternative_budget: usize,
    signed_alternative_depth: u8,
    /// Only the outer Erlang-style callable sequence accepts commas as
    /// statement terminators. Nested C blocks keep their own grammar.
    erlang_body: bool,
    state_method: bool,
    state_binder: Option<String>,
    struct_value_bindings: Option<Vec<Pos>>,
    named_stage_allowed: bool,
    named_stage_helpers: Vec<Func>,
    implicit_local_loan_profile: bool,
    nested_set_enabled: bool,
    nested_set_seen: usize,
    warnings: Vec<Diagnostic>,
}

struct TypeFirstField {
    field: Field,
    /// `T name: e` (class field spelling) rather than `T name = e`.
    init_was_colon: bool,
}

/// Canonical name/return spelling after parsing any callable header.
/// Keep result inference and body-style markers explicit instead of an
/// eight-tuple that can be destructured in the wrong order.
struct CallableHeader {
    name: String,
    pos: Pos,
    params: Vec<Param>,
    ret: Type,
    infer: bool,
    arrow_type: bool,
    colon_type: bool,
    return_first: bool,
}

#[derive(Clone, Debug)]
pub struct StructWithTarget {
    pub name: String,
    pub pos: Pos,
    pub fields: Vec<(String, Type)>,
    pub constructors: Vec<(bool, Constructor)>,
    pub methods: Vec<Method>,
    pub mutable_methods: Vec<usize>,
}

/// Members collected from a class or actor body.
#[derive(Default)]
struct Members {
    fields: Vec<Field>,
    ctor: Option<Constructor>,
    methods: Vec<Method>,
    receive: Option<Receive>,
    persistence_hooks: Vec<ActorPersistenceHook>,
}

type R<T> = Result<T, Diagnostic>;

fn unsupported(pos: Pos, what: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_UNSUPPORTED", format!("{what} is not supported by the browser compiler yet"))
}

/// Conservative control-flow proof for guard's failure path. In particular,
/// a break/continue, an if without else, or a match without exhaustiveness
/// evidence cannot stand in for a guaranteed enclosing-function exit.
/// Later checker stages may admit richer terminal constructs only after
/// proving they cannot fall through.
fn lazy_guard_predicate(expr: Expr) -> Expr {
    let pos = expr.pos;
    match expr.kind {
        ExprKind::Binary(BinOp::And, left, right) => Expr {
            kind: ExprKind::Ternary(
                Box::new(lazy_guard_predicate(*left)),
                Box::new(lazy_guard_predicate(*right)),
                Box::new(Expr { kind: ExprKind::Bool(false), pos })),
            pos,
        },
        ExprKind::Binary(BinOp::Or, left, right) => Expr {
            kind: ExprKind::Ternary(
                Box::new(lazy_guard_predicate(*left)),
                Box::new(Expr { kind: ExprKind::Bool(true), pos }),
                Box::new(lazy_guard_predicate(*right))),
            pos,
        },
        kind => Expr { kind, pos },
    }
}

/// Conservative guard proof: every failure path must explicitly return
/// from the enclosing callable. An exceptional exit does not satisfy this
/// mandatory-return contract. The typed checker checks the return's type.
fn guard_failure_exits(stmts: &[Stmt]) -> bool {
    match stmts.last() {
        Some(Stmt::Return(..)) => true,
        Some(Stmt::Block(inner) | Stmt::UsingTelemetry { body: inner, .. }) =>
            guard_failure_exits(inner),
        Some(Stmt::If { arms, otherwise: Some(other), .. }) =>
            !arms.is_empty()
                && arms.iter().all(|(_, branch)| guard_failure_exits(branch))
                && guard_failure_exits(other),
        _ => false,
    }
}

/// A throw/raise or loop escape cannot be hidden by a trailing return,
/// including from nested arms. Guard lowering must fail closed.
fn guard_has_nonreturn_exit(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|stmt| match stmt {
        Stmt::Throw(..) | Stmt::Raise(..) | Stmt::Break(..) | Stmt::Continue(..) => true,
        Stmt::Block(body) | Stmt::StateWrite { body, .. } | Stmt::UsingTelemetry { body, .. }
        | Stmt::While { body, .. } | Stmt::Loop { body, .. }
        | Stmt::ForIn { body, .. } | Stmt::Defer { body, .. }
        | Stmt::Recover { body, .. } =>
            guard_has_nonreturn_exit(body),
        Stmt::For { init, update, body, .. } =>
            guard_has_nonreturn_exit(body)
                || init.as_ref().is_some_and(|s| guard_has_nonreturn_exit(std::slice::from_ref(s.as_ref())))
                || update.as_ref().is_some_and(|s| guard_has_nonreturn_exit(std::slice::from_ref(s.as_ref()))),
        Stmt::Try { body, catch, finally, .. } =>
            guard_has_nonreturn_exit(body)
                || catch.as_ref().is_some_and(|(_, b)| guard_has_nonreturn_exit(b))
                || finally.as_ref().is_some_and(|b| guard_has_nonreturn_exit(b)),
        Stmt::If { arms, otherwise, .. } =>
            arms.iter().any(|(_, b)| guard_has_nonreturn_exit(b))
                || otherwise.as_ref().is_some_and(|b| guard_has_nonreturn_exit(b)),
        Stmt::Match { arms, .. } =>
            arms.iter().any(|arm| guard_has_nonreturn_exit(&arm.body)),
        _ => false,
    })
}

impl Parser {
    pub fn new(toks: Vec<Token>) -> Self {
        Parser {
            toks,
            i: 0,
            depth: 0,
            height: 0,
            cond: 0,
            ascription_colon: true,
            lambda_nesting: 0,
            type_names: Vec::new(),
            array_types: Vec::new(),
            in_generator: false,
            in_suspending: false,
            keyword_if_arm: false,
            signed_alternative_budget: 65536,
            signed_alternative_depth: 0,
            erlang_body: false,
            state_method: false,
            state_binder: None,
            struct_value_bindings: None,
            named_stage_allowed: false,
            named_stage_helpers: Vec::new(),
            implicit_local_loan_profile: false,
            nested_set_enabled: false,
            nested_set_seen: 0,
            warnings: Vec::new(),
        }
    }

    pub(crate) fn for_implicit_local_loan_profile(toks: Vec<Token>) -> Self {
        let mut parser = Self::new(toks);
        parser.implicit_local_loan_profile = true;
        parser
    }

    /// Nonfatal parser diagnostics. Speculative parser clones retain their
    /// own warnings; only a selected parse may publish them.
    pub fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].tok
    }
    fn pos(&self) -> Pos {
        self.toks[self.i].pos
    }
    fn advance(&mut self) -> Token {
        let t = self.toks[self.i].clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == w)
    }
    fn word_at(&self, n: usize) -> Option<&str> {
        match self.peek_at(n) {
            Tok::Ident(s) => Some(s.as_str()),
            _ => None,
        }
    }
    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.advance();
            true
        } else {
            false
        }
    }
    fn eat_word(&mut self, w: &str) -> bool {
        if self.is_word(w) {
            self.advance();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: Tok, what: &str) -> R<()> {
        if self.eat(&t) {
            Ok(())
        } else {
            Err(self.expected(what))
        }
    }
    fn expect_word(&mut self, w: &str) -> R<()> {
        if self.eat_word(w) {
            Ok(())
        } else {
            Err(self.expected(&format!("'{w}'")))
        }
    }
    fn expected(&self, what: &str) -> Diagnostic {
        let found = describe(self.peek());
        let code = match (what, self.peek()) {
            (_, Tok::Eof) => "E_EOF",
            ("';'", _) => "E_SEMICOLON",
            _ => "E_SYNTAX",
        };
        Diagnostic::new(self.pos(), code, format!("expected {what}, found {found}"))
    }
    fn enter(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Diagnostic::new(
                self.pos(),
                "E_NESTING",
                format!("nesting deeper than {MAX_DEPTH} levels"),
            ));
        }
        self.grow(1)
    }
    fn leave(&mut self) {
        self.depth -= 1;
        self.height -= 1;
    }
    /// Account for `n` more levels of tree height (one chain link or arm).
    fn grow(&mut self, n: u32) -> R<()> {
        self.height += n;
        if self.height > MAX_TREE_HEIGHT {
            return Err(Diagnostic::new(
                self.pos(),
                "E_NESTING",
                format!("expression or elif chain deeper than {MAX_TREE_HEIGHT} levels"),
            ));
        }
        Ok(())
    }

    fn ident(&mut self, what: &str) -> R<(String, Pos)> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Ident(s) => {
                if is_reserved(&s) {
                    return Err(Diagnostic::new(
                        pos,
                        "E_RESERVED",
                        format!("'{s}' is a reserved word and cannot be used as {what}"),
                    ));
                }
                self.advance();
                Ok((s, pos))
            }
            _ => Err(self.expected(what)),
        }
    }

    // ---------------------------------------------------------------- types

    fn is_type_word(&self, n: usize) -> bool {
        matches!(
            self.word_at(n),
            Some("int" | "bool" | "boolean" | "void" | "float" | "f64" | "string" | "String" | "fnc")
        ) || self.word_at(n).is_some_and(|w| UNSUPPORTED_TYPES.contains(&w) || UNLOWERED_OWNERSHIP_TYPES.contains(&w))
    }

    fn parse_type(&mut self) -> R<Type> {
        let pos = self.pos();
        let name = match self.peek() {
            Tok::Ident(s) => s.clone(),
            _ => return Err(self.expected("a type")),
        };
        self.advance();
        reject_intrinsic_type_name(&name, pos)?;
        let ty = match name.as_str() {
            "int" => Type::Int,
            "Future" => {
                self.expect(Tok::Lt, "'<' after Future")?;
                let inner = self.parse_type()?;
                self.expect(Tok::Gt, "'>' after Future result type")?;
                if inner != Type::Int {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                        "the browser task ABI currently recognizes only Future<int>"));
                }
                Type::FutureInt
            }
            "Channel" if *self.peek() == Tok::Lt => {
                let (_width, next) = crate::channel_width::parse(&self.toks, self.i - 1)?;
                self.i = next;
                return Err(Diagnostic::new(pos, "E_CHANNEL_GUEST_UNSUPPORTED",
                    "numeric Channel type recognized; checked transport, ownership and guest ABI are not implemented"));
            }
            "Array" => {
                // Reuse the exact same generic binder used by the already
                // executable, bounded scalar-collection guest profile.
                let (specialization, next) = crate::collection_layout_type::parse(&self.toks, self.i - 1)?;
                self.i = next;
                let idx = self.array_types.iter().position(|t|
                    t.element == specialization.element && t.layout == specialization.layout);
                let idx = match idx {
                    Some(existing) => existing as u32,
                    None => {
                        let idx = self.array_types.len() as u32;
                        self.array_types.push(specialization);
                        idx
                    }
                };
                Type::Array(idx)
            },
            "fnc" => {
                // Canonical source type form: fnc(int, bool) -> float.
                // The first profile admits scalar callback contracts only,
                // without silently treating callable types as runtime values.
                self.expect(Tok::LParen, "'(' after fnc callable type")?;
                let mut params = Vec::<Type>::new();
                if *self.peek() != Tok::RParen {
                    loop {
                        if params.len() >= MAX_PARAMS {
                            return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT",
                                "callable signature exceeds maximum parameter count"));
                        }
                        let arg_pos = self.pos();
                        let arg = self.parse_type()?;
                        if !matches!(arg, Type::Int | Type::Bool | Type::Float | Type::Str) {
                            return Err(Diagnostic::new(arg_pos, "E_UNSUPPORTED_TYPE",
                                "callable parameter must be a non-void scalar type"));
                        }
                        params.push(arg);
                        if !self.eat(&Tok::Comma) { break; }
                    }
                }
                self.expect(Tok::RParen, "')' after callable parameters")?;
                self.expect(Tok::Arrow, "'->' before callable result type")?;
                let result_pos = self.pos();
                let result = self.parse_type()?;
                if !matches!(result,
                    Type::Int | Type::Bool | Type::Float | Type::Str | Type::Void) {
                    return Err(Diagnostic::new(result_pos, "E_UNSUPPORTED_TYPE",
                        "callable return type must be scalar or void"));
                }
                let spelling = format!("fnc({})->{}",
                    params.iter().map(|t| t.name()).collect::<Vec<_>>().join(","),
                    result.name());
                // Identical contracts have identical Type identity across
                // declarations, regardless of whitespace and type aliases.
                let id = match self.type_names.iter().position(|(n, _)| *n == spelling) {
                    Some(existing) => existing as u32,
                    None => self.type_name(spelling, pos),
                };
                Type::Callable(id)
            }
            "Option" => {
                self.expect(Tok::Lt, "'<' after Option")?;
                let inner = self.parse_type()?;
                self.expect(Tok::Gt, "'>' after Option payload")?;
                match inner {
                    Type::Int => Type::OptionInt,
                    Type::ResultIntStr => Type::OptionResultIntStr,
                    _ => return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                        "browser ADT admits only Option<int> and Option<Result<int,string>>")),
                }
            }
            "Generator" => {
                self.expect(Tok::Lt, "'<' after Generator")?;
                let inner = self.parse_type()?;
                self.expect(Tok::Gt, "'>' after Generator item type")?;
                if inner != Type::Int {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                        "the browser generator frontend currently recognizes only Generator<int>"));
                }
                Type::GeneratorInt
            }
            "Result" => {
                self.expect(Tok::Lt, "'<' after Result")?;
                let good = self.parse_type()?;
                self.expect(Tok::Comma, "',' between Result type arguments")?;
                let bad = self.parse_type()?;
                self.expect(Tok::Gt, "'>' after Result types")?;
                match (good, bad) {
                    (Type::Int, Type::Str) => Type::ResultIntStr,
                    (Type::Int, Type::Int) => Type::ResultIntInt,
                    _ => return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                        "browser ADT v1 admits only Result<int,string> and Result<int,int>")),
                }
            },
            "bool" | "boolean" => Type::Bool,
            "void" => Type::Void,
            "float" | "f64" => Type::Float,
            "string" | "String" => Type::Str,
            "Pointer" => {
                // Fail closed until typed ownership, provenance and actual
                // compiled Wasm/AOT lowering exist. Never resolve Pointer<T>
                // as an ordinary user class or silently erase its generic T.
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED_TYPE",
                    "Pointer<T> needs checked ownership, provenance and AOT lowering; this compiler does not implement it",
                ))
            }
            n if UNSUPPORTED_TYPES.contains(&n) => {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED_TYPE",
                    format!("type '{n}' is not supported by the browser compiler yet"),
                ))
            }
            "ActorRef" => {
                self.expect(Tok::Lt, "'<' after ActorRef")?;
                let (actor, apos) = self.ident("an actor name")?;
                self.expect(Tok::Gt, "'>'")?;
                Type::NamedRef(self.type_name(actor, apos))
            }
            "ActorMail" => {
                return Err(Diagnostic::new(
                    pos,
                    "E_TYPE",
                    "ActorMail<T> is only the parameter type of an actor receive handler",
                ))
            }
            n if is_reserved(n) => return Err(Diagnostic::new(pos, "E_UNKNOWN_TYPE", format!("unknown type '{n}'"))),
            // A class or enum name; the checker resolves it.
            n => Type::Named(self.type_name(n.to_string(), pos)),
        };
        if matches!(self.peek(), Tok::Lt | Tok::LBracket | Tok::Question | Tok::Pipe) {
            return Err(unsupported(self.pos(), "generic, optional, union and sequence types"));
        }
        Ok(ty)
    }

    fn type_name(&mut self, name: String, pos: Pos) -> u32 {
        self.type_names.push((name, pos));
        (self.type_names.len() - 1) as u32
    }

    // Parse exactly one declaration at an existing token offset. This reuses
    // production nesting rules rather than scanning to the first stray 'end';
    // essential for Erlang-style methods inside a class or actor definition.
    pub(crate) fn parse_target_class_at(toks: &[Token], offset: usize) -> R<(ClassDecl, usize)> {
        let mut p = Self::new(toks.to_vec());
        p.i = offset;
        p.expect_word("define")?;
        p.expect_word("class")?;
        let decl = p.parse_class(false)?;
        Ok((decl, p.i))
    }

    pub(crate) fn parse_target_actor_at(toks: &[Token], offset: usize) -> R<(ActorDecl, usize)> {
        let mut p = Self::new(toks.to_vec());
        p.i = offset;
        p.expect_word("define")?;
        p.expect_word("actor")?;
        let decl = p.parse_actor(true, ActorPersistenceMode::Volatile)?;
        Ok((decl, p.i))
    }

    // ------------------------------------------------------------ top level

    // Capture explicit writable referent authority for this bounded profile.
    // Other parser entrypoints and ordinary AST semantics remain unchanged.
    pub(crate) fn parse_struct_value_program(&mut self) -> R<(Program, Vec<Pos>)> {
        self.struct_value_bindings = Some(Vec::new());
        let result = self.parse_program();
        let bindings = self.struct_value_bindings.take().unwrap_or_default();
        Ok((result?, bindings))
    }

    pub fn parse_program(&mut self) -> R<Program> {
        Self::check_named_stage_profile(&self.toks)?;
        crate::lexer::reject_unsafe_guest_tokens(&self.toks)?;
        let mut prog = Program::default();
        let mut decls = 0usize;
        while *self.peek() != Tok::Eof {
            // The visibility pass enforces its own export-directive budget.
            // Consume its non-lexable marker only at this file-root boundary.
            if *self.peek() == Tok::CheckedFileExport {
                self.advance();
                continue;
            }
            if decls >= MAX_FUNCS {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_SOURCE_LIMIT",
                    format!("more than {MAX_FUNCS} top-level declarations"),
                ));
            }
            decls += 1;
            let public = self.is_word("pub");
            let at = usize::from(public);
            let start = self.pos();
            // Canonical class visibility aliases the existing public-class AST.
            if self.word_at(at) == Some("define")
                && self.word_at(at + 1) == Some("pub")
                && self.word_at(at + 2) == Some("class")
            {
                if public {
                    return Err(Diagnostic::new(start, "E_SYNTAX", "duplicate public class visibility"));
                }
                self.i += 3;
                prog.classes.push(self.parse_class(true)?);
                continue;
            }
            // Canonical 'define [pub] (persistent | durable) actor'.
            // Also retain legacy 'pub define ...' visibility placement.
            // Never downgrade a qualified actor to ordinary volatile state.
            if self.word_at(at) == Some("define") {
                let mut qualifier = at + 1;
                if self.word_at(qualifier) == Some("pub") {
                    qualifier += 1;
                }
                let mode = match self.word_at(qualifier) {
                    Some("persistent") => Some(ActorPersistenceMode::Persistent),
                    Some("durable") => Some(ActorPersistenceMode::Durable),
                    _ => None,
                };
                if let Some(mode) = mode {
                    if self.word_at(qualifier + 1) != Some("actor") {
                        return Err(Diagnostic::new(
                            start, "E_ACTOR_PERSISTENCE_MODIFIER",
                            "persistent/durable must occur once before 'actor'; not a class modifier",
                        ));
                    }
                    self.i += qualifier + 2;
                    prog.actors.push(self.parse_actor(true, mode)?);
                    continue;
                }
            }
            match (self.word_at(at), self.word_at(at + 1)) {
                (Some("define"), Some("pub")) if !public
                    && matches!(self.word_at(2), Some("trait" | "interface")) => {
                    let interface = self.word_at(2) == Some("interface");
                    self.i += 3;
                    prog.contracts.push(self.parse_contract(true, interface)?);
                }
                (Some("define"), Some("trait" | "interface")) => {
                    let interface = self.word_at(at + 1) == Some("interface");
                    self.i += at + 2;
                    prog.contracts.push(self.parse_contract(public, interface)?);
                }
                (Some("define"), Some("class")) => {
                    self.i += at + 2;
                    prog.classes.push(self.parse_class(public)?);
                }
                (Some("define"), Some("state")) => {
                    self.i += at + 2;
                    prog.classes.push(self.parse_state_container(public)?);
                }
                (Some("define"), Some("actor")) => {
                    if public {
                        return Err(unsupported(start, "'pub' actors"));
                    }
                    self.i += 2;
                    let decl = self.parse_actor(true, ActorPersistenceMode::Volatile)?;
                    prog.actors.push(decl);
                }
                (Some("actor"), Some(w)) if w != "fnc" => {
                    if public {
                        return Err(unsupported(start, "'pub' actors"));
                    }
                    self.i += 1;
                    let decl = self.parse_actor(false, ActorPersistenceMode::Volatile)?;
                    prog.actors.push(decl);
                }
                (Some("define"), Some("enum")) => {
                    if public {
                        return Err(unsupported(start, "'pub' enums"));
                    }
                    self.i += 2;
                    prog.enums.push(self.parse_enum()?);
                }
                (Some("define"), Some(w)) => {
                    let what = match w {
                        "abstract" => "abstract classes".to_string(),
                        "pub" | "private" => {
                            "visibility after 'define' on classes, actors and enums (write 'pub define class')".to_string()
                        }
                        _ => format!("'define {w}' declarations"),
                    };
                    return Err(unsupported(self.pos(), &what));
                }
                _ => prog.funcs.push(self.parse_func()?),
            }
        }
        if prog.funcs.len().saturating_add(self.named_stage_helpers.len()) > MAX_FUNCS {
            return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "named stages exceed function budget"));
        }
        prog.funcs.append(&mut self.named_stage_helpers);
        prog.type_names = std::mem::take(&mut self.type_names);
        prog.array_types = std::mem::take(&mut self.array_types);
        Ok(prog)
    }

    /// Parse a bounded scalar struct declaration and its grouped/chained
    /// attachments. This does not certify initialization, layout or guest execution.
    pub(crate) fn parse_struct_value_targets(&mut self) -> R<Vec<StructWithTarget>> {
        let mut decls = Vec::new();
        let mut owners = std::collections::BTreeSet::new();
        loop {
            if decls.len() >= 16 {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many attached nominal owners"));
            }
            let decl = self.parse_struct_with_target_impl(true)?;
            if !owners.insert(decl.name.clone()) {
                return Err(Diagnostic::new(decl.pos, "E_DUPLICATE", "duplicate attached nominal owner"));
            }
            decls.push(decl);
            let next = (self.word_at(0) == Some("define") && self.word_at(1) == Some("struct")
                && self.word_at(2).is_some() && *self.peek_at(3) == Tok::LBrace)
                || (self.word_at(0) == Some("type") && self.word_at(1).is_some()
                    && *self.peek_at(2) == Tok::Assign && self.word_at(3) == Some("struct")
                    && *self.peek_at(4) == Tok::LBrace);
            if !next { break; }
        }
        Ok(decls)
    }

    pub fn parse_struct_with_target(&mut self) -> R<StructWithTarget> {
        self.parse_struct_with_target_impl(false)
    }

    fn parse_struct_with_target_impl(&mut self, allow_nominal: bool) -> R<StructWithTarget> {
        let direct = self.eat_word("define");
        if direct { self.expect_word("struct")?; } else { self.expect_word("type")?; }
        let (name, pos) = self.ident("a struct name")?;
        reject_intrinsic_type_name(&name, pos)?;
        if UNSUPPORTED_TYPES.contains(&name.as_str()) ||
            matches!(name.as_str(), "int" | "bool" | "boolean" | "float" | "f64" | "string" | "String" | "void") {
            return Err(Diagnostic::new(pos, "E_RESERVED_TYPE", "struct name is an intrinsic type"));
        }
        if !direct {
            self.expect(Tok::Assign, "'=' after struct name")?;
            self.expect_word("struct")?;
        }
        self.expect(Tok::LBrace, "'{' after struct")?;
        let mut fields: Vec<(String, Type)> = Vec::new();
        while !self.eat(&Tok::RBrace) {
            if fields.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many struct fields"));
            }
            let ty = self.parse_type()?;
            if !(matches!(ty, Type::Int | Type::Bool) || allow_nominal && matches!(ty, Type::Named(_))) {
                return Err(unsupported(self.pos(), "unsupported attached struct field type"));
            }
            let (field, at) = self.ident("a struct field name")?;
            if fields.iter().any(|(prior, _)| prior == &field) {
                return Err(Diagnostic::new(at, "E_DUPLICATE", "duplicate struct field"));
            }
            self.expect(Tok::Semi, "';' after struct field")?;
            fields.push((field, ty));
        }
        self.expect_word("with")?;
        let mut out = StructWithTarget {
            name, pos, fields, constructors: Vec::new(), methods: Vec::new(), mutable_methods: Vec::new(),
        };
        loop {
            if self.eat(&Tok::LBrace) {
                if *self.peek() == Tok::RBrace {
                    return Err(self.expected("a constructor or method inside with"));
                }
                while !self.eat(&Tok::RBrace) {
                    self.parse_struct_attachment_member(&mut out, allow_nominal)?;
                }
            } else {
                self.parse_struct_attachment_member(&mut out, allow_nominal)?;
            }
            if !self.eat_word("with") { break; }
        }
        self.eat(&Tok::Semi);
        Ok(out)
    }

    /// A bounded scalar constructor proof with exact fallthrough branch joins. Do not
    /// certify arbitrary calls, control flow or effects until the value ABI
    /// and full ownership checker can establish those contracts.
    pub(crate) fn prove_struct_constructor(
        fields: &[(String, Type)], params: &[Param], body: &[Stmt], pos: Pos,
    ) -> R<()> {
        use std::collections::{BTreeMap, BTreeSet};
        fn scalar(
            e: &Expr, fields: &BTreeMap<&str, Type>, params: &BTreeMap<&str, Type>,
            initialized: &BTreeSet<&str>,
        ) -> R<Type> {
            let invalid = || Diagnostic::new(e.pos, "E_STRUCT_INIT",
                "constructor expression is not a proven initialized scalar");
            match &e.kind {
                ExprKind::Int(_) => Ok(Type::Int),
                ExprKind::Bool(_) => Ok(Type::Bool),
                ExprKind::Var(n) => params.get(n.as_str()).copied().ok_or_else(invalid),
                ExprKind::Member(base, n) if matches!(&base.kind, ExprKind::SelfRef) => {
                    if !initialized.contains(n.as_str()) {
                        return Err(Diagnostic::new(e.pos, "E_STRUCT_INIT",
                            "read of an uninitialized struct field"));
                    }
                    fields.get(n.as_str()).copied().ok_or_else(invalid)
                }
                ExprKind::Unary(op, inner) => {
                    let t = scalar(inner, fields, params, initialized)?;
                    match (op, t) {
                        (UnOp::Neg | UnOp::Plus | UnOp::BitNot, Type::Int) => Ok(Type::Int),
                        (UnOp::Not, Type::Bool) => Ok(Type::Bool),
                        _ => Err(invalid()),
                    }
                }
                ExprKind::Binary(op, l, r) => {
                    let l = scalar(l, fields, params, initialized)?;
                    let r = scalar(r, fields, params, initialized)?;
                    match (op, l, r) {
                        (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div |
                         BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                         BinOp::Shl | BinOp::LShr | BinOp::AShr, Type::Int, Type::Int) => Ok(Type::Int),
                        (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, Type::Int, Type::Int) => Ok(Type::Bool),
                        (BinOp::Eq | BinOp::Ne, Type::Int, Type::Int) |
                        (BinOp::Eq | BinOp::Ne | BinOp::And | BinOp::Or, Type::Bool, Type::Bool) => Ok(Type::Bool),
                        _ => Err(invalid()),
                    }
                }
                ExprKind::Ternary(cond, yes, no) => {
                    let c = scalar(cond, fields, params, initialized)?;
                    let y = scalar(yes, fields, params, initialized)?;
                    let n = scalar(no, fields, params, initialized)?;
                    if c == Type::Bool && y == n { Ok(y) } else { Err(invalid()) }
                }
                _ => Err(invalid()),
            }
        }
        // Each reachable fallthrough path must initialize the same fields.
        // A missing else contributes the unchanged incoming state. Reject
        // differing branch states rather than speculate on later conditions.
        fn block<'a>(
            body: &'a [Stmt], fields: &BTreeMap<&str, Type>, params: &BTreeMap<&str, Type>,
            initialized: &mut BTreeSet<&'a str>, pos: Pos,
        ) -> R<()> {
            for stmt in body {
                match stmt {
                    Stmt::FieldAssign { target, field, value, pos: at }
                        if matches!(&target.kind, ExprKind::SelfRef) => {
                        let expected = fields.get(field.as_str()).copied().ok_or_else(||
                            Diagnostic::new(*at, "E_STRUCT_INIT", "unknown struct field"))?;
                        if initialized.contains(field.as_str()) {
                            return Err(Diagnostic::new(*at, "E_STRUCT_INIT", "struct field initialized twice"));
                        }
                        if scalar(value, fields, params, initialized)? != expected {
                            return Err(Diagnostic::new(*at, "E_STRUCT_INIT", "struct field initializer type mismatch"));
                        }
                        initialized.insert(field.as_str());
                    }
                    Stmt::If { arms, otherwise, pos: at } => {
                        let mut joined = None;
                        for (condition, branch) in arms {
                            if scalar(condition, fields, params, initialized)? != Type::Bool {
                                return Err(Diagnostic::new(*at, "E_STRUCT_INIT", "constructor condition must be bool"));
                            }
                            let mut state = initialized.clone();
                            block(branch, fields, params, &mut state, *at)?;
                            if joined.as_ref().is_some_and(|prior| prior != &state) {
                                return Err(Diagnostic::new(*at, "E_STRUCT_INIT", "constructor branches initialize different fields"));
                            }
                            joined = Some(state);
                        }
                        let mut state = initialized.clone();
                        if let Some(other) = otherwise {
                            block(other, fields, params, &mut state, *at)?;
                        }
                        if joined.as_ref().is_some_and(|prior| prior != &state) {
                            return Err(Diagnostic::new(*at, "E_STRUCT_INIT", "constructor branches initialize different fields"));
                        }
                        *initialized = state;
                    }
                    _ => return Err(unsupported(pos, "constructor requires scalar assignments and bounded if branches")),
                }
            }
            Ok(())
        }
        let field_types: BTreeMap<&str, Type> = fields.iter().map(|(n,t)| (n.as_str(), *t)).collect();
        let param_types: BTreeMap<&str, Type> = params.iter().map(|p| (p.name.as_str(), p.ty)).collect();
        let mut initialized = BTreeSet::new();
        block(body, &field_types, &param_types, &mut initialized, pos)?;
        if initialized.len() != fields.len() {
            return Err(Diagnostic::new(pos, "E_STRUCT_INIT", "constructor leaves required fields uninitialized"));
        }
        Ok(())
    }

    fn parse_struct_attachment_member(&mut self, out: &mut StructWithTarget, allow_nominal: bool) -> R<()> {
        let pos = self.pos();
        if out.methods.len() + out.constructors.len() >= MAX_MEMBERS {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many attached struct members"));
        }
        let public = self.eat_word("pub");
        if !public { self.eat_word("private"); }
        let mutable_receiver = self.eat_word("mut");
        let scalar_params = |ps: &[Param]| ps.iter().all(|p| matches!(p.ty, Type::Int | Type::Bool));
        let same_params = |a: &[Param], b: &[Param]| a.iter().map(|p| p.ty).eq(b.iter().map(|p| p.ty));
        if self.eat_word("constructor") {
            if mutable_receiver {
                return Err(Diagnostic::new(pos, "E_SYNTAX", "constructor cannot have a mutable receiver modifier"));
            }
            self.expect(Tok::LParen, "'(' after constructor")?;
            let params = self.parse_params()?;
            if !(scalar_params(&params) || allow_nominal && params.iter().all(|p| matches!(p.ty, Type::Int | Type::Bool | Type::Named(_)))) {
                return Err(unsupported(pos, "unsupported attached constructor parameters"));
            }
            if out.constructors.iter().any(|(_, ctor)| same_params(&ctor.params, &params)) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", "duplicate struct constructor signature"));
            }
            let body = self.parse_block()?;
            if !allow_nominal || (scalar_params(&params) && out.fields.iter().all(|(_, t)| matches!(t, Type::Int | Type::Bool))) {
                Self::prove_struct_constructor(&out.fields, &params, &body, pos)?;
            }
            out.constructors.push((public, Constructor { pos, params, body }));
        } else if self.eat_word("mtd") {
            let CallableHeader { name, pos, params, ret, infer, return_first, colon_type, arrow_type } =
                self.parse_named_callable_header("a method name")?;
            if !(return_first || colon_type || arrow_type) || infer {
                return Err(Diagnostic::new(pos, "E_SYNTAX",
                    "attached method requires a bullet, left-arrow, postfix arrow or colon return type"));
            }
            if !scalar_params(&params) || !matches!(ret, Type::Int | Type::Bool | Type::Void) {
                return Err(unsupported(pos, "non-scalar attached method signature"));
            }
            if out.methods.iter().any(|m| m.name == name && same_params(&m.params, &params)) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", "duplicate attached method signature"));
            }
            let body = self.parse_block()?;
            if mutable_receiver {
                out.mutable_methods.push(out.methods.len());
            }
            out.methods.push(Method { name, pos, public, is_static: false, override_member: false, params, ret, body });
        } else {
            return Err(self.expected("an attached constructor or mtd"));
        }
        Ok(())
    }

    /// After `define class`: `Name as { class_member } end`.
    fn parse_parent_names(&mut self, context: &str) -> R<Vec<(String, Pos)>> {
        let mut names = Vec::new();
        loop {
            if names.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many inherited types"));
            }
            let (name, pos) = self.ident(context)?;
            if names.iter().any(|(n, _): &(String, Pos)| n == &name) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE",
                    format!("duplicate {context} '{name}'")));
            }
            names.push((name, pos));
            if !self.eat(&Tok::Comma) { break; }
        }
        Ok(names)
    }

    /// A trait supplies default methods; an interface only specifies required signatures.
    fn parse_contract(&mut self, public: bool, interface: bool) -> R<ContractDecl> {
        let (name, pos) = self.ident("a trait or interface name")?;
        self.expect_word("as")?;
        let mut methods: Vec<Method> = Vec::new();
        while !self.eat_word("end") {
            if *self.peek() == Tok::Eof {
                return Err(self.expected("'end' to close trait or interface"));
            }
            if methods.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many trait/interface members"));
            }
            self.eat_word("pub");
            if self.eat_word("private") || self.is_word("static") || self.is_word("override") {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "trait/interface members cannot be private, static or override"));
            }
            self.eat_word("fnc");
            self.eat_word("method");
            let (method_name, mpos) = self.ident("a trait/interface method")?;
            self.expect(Tok::LParen, "'('")?;
            let params = self.parse_params()?;
            let (ret, infer) = self.parse_return_spec(&params)?;
            if infer { return Err(unsupported(mpos, "inferred trait/interface return type")); }
            let body = if interface {
                if *self.peek() == Tok::LBrace {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "interface methods require signatures without bodies"));
                }
                self.terminator()?;
                Vec::new()
            } else {
                self.parse_block()?
            };
            if methods.iter().any(|m| m.name == method_name && m.params.len() == params.len()) {
                return Err(Diagnostic::new(mpos, "E_DUPLICATE",
                    format!("duplicate member '{method_name}' with arity {} in '{name}'", params.len())));
            }
            methods.push(Method { name: method_name, pos: mpos, public: true,
                is_static: false, override_member: false, params, ret, body });
        }
        Ok(ContractDecl { name, pos, public, interface, methods })
    }


    fn parse_class(&mut self, public: bool) -> R<ClassDecl> {
        let (name, pos) = self.ident("a class name")?;
        reject_intrinsic_type_name(&name, pos)?;
        if name == "Pointer" {
            return Err(Diagnostic::new(
                pos,
                "E_RESERVED_TYPE",
                "Pointer is a compiler-known builtin and may not be defined as a user class",
            ));
        }
        if *self.peek() == Tok::Lt { return Err(unsupported(self.pos(), "generic classes")); }
        let bases = if self.eat_word("extends") { self.parse_parent_names("class base")? } else { Vec::new() };
        let implements = if self.eat_word("implements") { self.parse_parent_names("trait or interface")? } else { Vec::new() };
        self.expect_word("as")?;
        let m = self.parse_members(&name, false, "end")?;
        Ok(ClassDecl {
            name,
            pos,
            public,
            state_container: false,
            bases, implements,
            fields: m.fields,
            ctor: m.ctor,
            methods: m.methods,
        })
    }


    /// Browser-only single-worker state profile; class instances cannot cross
    /// guest Wasm memories. This does not provide a cross-worker RW lock.
    fn parse_state_container(&mut self, public: bool) -> R<ClassDecl> {
        self.eat_word("container"); // Java-canonical long spelling; short form is an Atto alias
        let (name, pos) = self.ident("a state container name")?;
        self.decl_head("state container")?;
        self.expect_word("as")?;
        let (mut fields, mut methods) = (Vec::new(), Vec::new());
        let mut seen = false;
        while !self.eat_word("end") {
            if *self.peek() == Tok::Eof {
                return Err(self.expected("'end' to close state container"));
            }
            if fields.len() >= 128 || methods.len() >= 64 {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "protected state fields (128) or methods (64) exceed Java reference budget"));
            }
            if self.eat_word("state") {
                if seen { return Err(Diagnostic::new(self.pos(), "E_DUPLICATE", "duplicate state {} block")); }
                seen = true;
                self.expect(Tok::LBrace, "'{' after state")?;
                while !self.eat(&Tok::RBrace) {
                    if *self.peek() == Tok::Eof { return Err(self.expected("'}' after state fields")); }
                    if fields.len() >= 128 {
                        return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "protected state field budget exceeded (128)"));
                    }
                    if !self.eat_word("let") {
                        return Err(Diagnostic::new(self.pos(), "E_STATE",
                            "protected state fields must start with let, as in Java"));
                    }
                    let parsed = self.parse_type_first_field(FieldVisibility::Private, FieldMode::ActorState, FieldBinding::ActorState, false)?;
                    if !matches!(parsed.field.ty, Type::Int | Type::Bool) {
                        return Err(Diagnostic::new(parsed.field.pos, "E_UNSUPPORTED_TYPE",
                            "Worker-local state container admits only owned int/bool fields"));
                    }
                    if fields.iter().any(|f: &Field| f.name == parsed.field.name) {
                        return Err(Diagnostic::new(parsed.field.pos, "E_DUPLICATE", "duplicate state field"));
                    }
                    fields.push(parsed.field);
                }
                continue;
            }
            if !seen {
                return Err(Diagnostic::new(self.pos(), "E_STATE",
                    "protected state {} schema must precede instance methods"));
            }
            let method_public = self.eat_word("pub");
            if self.is_word("fnc") || (self.is_word("mtd") && matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::LParen) {
                self.advance();
            }
            if self.is_word("handle_state") {
                return Err(Diagnostic::new(self.pos(), "E_STATE",
                    "handle_state is compiler-owned and cannot be overridden"));
            }
            if *self.peek_at(1) != Tok::LParen {
                return Err(Diagnostic::new(self.pos(), "E_STATE",
                    "state container supports only a state {} block and instance methods"));
            }
            self.state_method = true;
            let result = self.parse_method(method_public, false, false);
            self.state_method = false;
            let method = result?;
            if method.params.iter().any(|p| p.name == "s") {
                return Err(Diagnostic::new(method.pos, "E_STATE_BORROW",
                    "parameter s would shadow the critical lease binder"));
            }
            if methods.iter().any(|m: &Method| m.name == method.name) {
                return Err(Diagnostic::new(method.pos, "E_DUPLICATE", "duplicate state method"));
            }
            methods.push(method);
        }
        if !seen { return Err(Diagnostic::new(pos, "E_STATE", "define state requires state {}")); }
        if fields.is_empty() {
            return Err(Diagnostic::new(pos, "E_STATE", "protected state requires at least one scalar field"));
        }
        Ok(ClassDecl { name, pos, public, state_container: true, bases: Vec::new(), implements: Vec::new(),
            fields, ctor: None, methods })
    }

    /// After `define actor` (`defined`) or a bare `actor`.
    fn parse_actor(&mut self, defined: bool, persistence: ActorPersistenceMode) -> R<ActorDecl> {
        let (name, pos) = self.ident("an actor name")?;
        reject_intrinsic_type_name(&name, pos)?;
        self.decl_head("actor")?;
        let close = if defined {
            self.expect_word("as")?;
            "end"
        } else if self.eat(&Tok::LBrace) {
            "}"
        } else {
            "end"
        };
        let m = self.parse_members(&name, true, close)?;
        if persistence == ActorPersistenceMode::Volatile && !m.persistence_hooks.is_empty() {
            return Err(Diagnostic::new(pos, "E_PERSIST_SIGNATURE",
                "persistence hooks require a persistent actor"));
        }
        if persistence == ActorPersistenceMode::Durable && !m.persistence_hooks.is_empty() {
            return Err(Diagnostic::new(pos, "E_DURABLE_HOOK_OVERRIDE",
                "durable actor persistence is runtime-managed, not overridden by hooks"));
        }
        Ok(ActorDecl {
            name,
            pos,
            kind: ActorKind::Default,
            persistence,
            persistence_hooks: m.persistence_hooks,
            receives: None,
            sends: None,
            fields: m.fields,
            receive: m.receive,
            methods: m.methods,
        })
    }

    /// Generic parameters and inheritance clauses are outside the subset.
    fn decl_head(&mut self, kind: &str) -> R<()> {
        if *self.peek() == Tok::Lt {
            return Err(unsupported(self.pos(), &format!("generic {kind}es")));
        }
        if let Some(w @ ("extends" | "implements" | "impl" | "conforms")) = self.word_at(0) {
            return Err(unsupported(self.pos(), &format!("'{w}' on a {kind}")));
        }
        Ok(())
    }

    /// After `define enum`: `Name as Variant { Variant } end`.
    fn parse_enum(&mut self) -> R<EnumDecl> {
        let (name, pos) = self.ident("an enum name")?;
        reject_intrinsic_type_name(&name, pos)?;
        self.decl_head("enum")?;
        self.expect_word("as")?;
        let mut variants: Vec<(String, Pos)> = Vec::new();
        while !self.eat_word("end") {
            if variants.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_SOURCE_LIMIT",
                    format!("more than {MAX_MEMBERS} enum variants"),
                ));
            }
            let (v, vpos) = self.ident("an enum variant or 'end'")?;
            match self.peek() {
                Tok::LParen => return Err(unsupported(self.pos(), "enum variants with payloads")),
                Tok::Assign => return Err(unsupported(self.pos(), "enum variants with explicit values")),
                Tok::Comma => return Err(self.expected("an enum variant on its own line")),
                _ => {}
            }
            if variants.iter().any(|(w, _)| *w == v) {
                return Err(Diagnostic::new(
                    vpos,
                    "E_DUPLICATE",
                    format!("duplicate variant '{v}' in enum '{name}'"),
                ));
            }
            variants.push((v, vpos));
        }
        if variants.is_empty() {
            return Err(Diagnostic::new(
                pos,
                "E_SYNTAX",
                format!("enum '{name}' needs at least one variant"),
            ));
        }
        Ok(EnumDecl { name, pos, variants })
    }

    fn at_close(&self, close: &str) -> bool {
        if close == "}" {
            *self.peek() == Tok::RBrace
        } else {
            self.is_word(close)
        }
    }


    /// A deliberately non-executable syntax gate for persistent actor hooks.
    /// The full nested Result/Option/ActorStateSnapshot type shape is checked
    /// exactly here; this browser compiler lacks generic suspended codegen.
    /// The body is only brace-balanced and cannot reach the Wasm emitter.
    fn parse_persistence_hook(&mut self, owner: &str) -> R<ActorPersistenceHook> {
        let pos = self.pos();
        let parse = (|| -> R<ActorPersistenceHook> {
            if !self.eat_word("susp") && !self.eat_word("suspends") {
                return Err(self.expected("'susp' persistence hook"));
            }
            self.expect_word("fnc")?;
            let (name, _) = self.ident("persistence hook name")?;
            let is_load = match name.as_str() {
                "load_state" => true,
                "save_state" => false,
                _ => return Err(self.expected("load_state or save_state")),
            };
            self.expect(Tok::LParen, "'(' after hook name")?;
            self.expect_word("ctx")?;
            self.expect(Tok::Colon, "':' after ctx")?;
            self.expect_word("PersistenceContext")?;
            if !is_load {
                self.expect(Tok::Comma, "',' after PersistenceContext")?;
                self.expect_word("snapshot")?;
                self.expect(Tok::Colon, "':' after snapshot")?;
                self.expect_word("ActorStateSnapshot")?;
                self.expect(Tok::Lt, "'<' in ActorStateSnapshot")?;
                if !self.is_word(owner) && !self.is_word("State") {
                    return Err(self.expected("the actor state type or State"));
                }
                self.advance();
                self.expect(Tok::Gt, "'>' in ActorStateSnapshot")?;
            }
            self.expect(Tok::RParen, "')' after hook parameters")?;
            self.expect(Tok::Colon, "':' before hook result")?;
            self.expect_word("Result")?;
            self.expect(Tok::Lt, "'<' after Result")?;
            if is_load {
                self.expect_word("Option")?;
                self.expect(Tok::Lt, "'<' after Option")?;
                self.expect_word("ActorStateSnapshot")?;
                self.expect(Tok::Lt, "'<' after ActorStateSnapshot")?;
                if !self.is_word(owner) && !self.is_word("State") {
                    return Err(self.expected("the actor state type or State"));
                }
                self.advance();
                self.expect(Tok::Gt, "'>' after actor state")?;
                self.expect(Tok::Gt, "'>' after Option")?;
            } else {
                self.expect_word("CheckpointReceipt")?;
            }
            self.expect(Tok::Comma, "',' before PersistenceError")?;
            self.expect_word("PersistenceError")?;
            self.expect(Tok::Gt, "'>' after Result")?;
            let body_provided = if self.eat(&Tok::Semi) {
                false
            } else if self.eat(&Tok::LBrace) {
                let mut depth: usize = 1;
                let mut count: usize = 0;
                while depth > 0 {
                    if *self.peek() == Tok::Eof || count >= 32768 {
                        return Err(self.expected("complete persistence hook body"));
                    }
                    match self.advance().tok {
                        Tok::LBrace => depth += 1,
                        Tok::RBrace => depth -= 1,
                        _ => {},
                    }
                    count += 1;
                }
                true
            } else {
                return Err(self.expected("';' or a braced persistence hook body"));
            };
            Ok(ActorPersistenceHook { name, pos, body_provided })
        })();
        parse.map_err(|e| Diagnostic::new(e.pos, "E_PERSIST_SIGNATURE",
            format!("invalid persistent actor hook signature: {}", e.message)))
    }

    /// Class or actor members up to and including `close` (`end` or `}`).
    fn parse_members(&mut self, owner: &str, actor: bool, close: &str) -> R<Members> {
        let kind = if actor { "actor" } else { "class" };
        let mut m = Members::default();
        let mut count = 0usize;
        loop {
            if self.at_close(close) {
                self.advance();
                break;
            }
            if *self.peek() == Tok::Eof {
                return Err(self.expected(&format!("'{close}' to close {kind} '{owner}'")));
            }
            count += 1;
            if count > MAX_MEMBERS {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_SOURCE_LIMIT",
                    format!("more than {MAX_MEMBERS} members in {kind} '{owner}'"),
                ));
            }
            if *self.peek() == Tok::At {
                return Err(unsupported(self.pos(), "annotations"));
            }
            let mpos = self.pos();
            let visibility = if self.eat_word("pub") {
                if self.eat(&Tok::LBracket) {
                    if !self.eat_word("pkg") || !self.eat(&Tok::RBracket) {
                        return Err(Diagnostic::new(mpos, "E_SYNTAX",
                            "class field visibility accepts only pub[pkg]"));
                    }
                    if actor { return Err(unsupported(mpos, "pub[pkg] actor members")); }
                    FieldVisibility::Package
                } else { FieldVisibility::Public }
            } else if self.eat_word("private") {
                if *self.peek() == Tok::LBracket {
                    return Err(Diagnostic::new(mpos, "E_SYNTAX",
                        "private is unqualified; use private or pub[pkg]"));
                }
                FieldVisibility::Private
            } else { FieldVisibility::Private };
            let public = visibility == FieldVisibility::Public;
            let override_member = self.eat_word("override");
            if override_member && (actor || visibility == FieldVisibility::Package ||
                !(matches!(self.word_at(0), Some("fnc" | "method" | "mtd")) || *self.peek_at(1) == Tok::LParen || self.is_return_first_header())) {
                return Err(Diagnostic::new(mpos, "E_OVERRIDE", "override requires a class instance method declaration"));
            }
            // Inline actor mtd receive is the same sealed ingress as bare
            // receive. Keep the visibility and duplicate checks below; never
            // parse it as an ordinary callable method or strip a general mtd.
            if actor && self.is_word("mtd") && self.word_at(1) == Some("receive") {
                self.advance();
            }
            let word = self.word_at(0).map(str::to_owned);
            if visibility == FieldVisibility::Package
                && (matches!(word.as_deref(), Some("static" | "constructor" | "fnc" | "mtd" | "receive"))
                    || *self.peek_at(1) == Tok::LParen)
            {
                return Err(unsupported(mpos, "pub[pkg] on non-field class members"));
            }
            match word.as_deref() {
                Some("static") => {
                    if actor {
                        return Err(unsupported(self.pos(), "static functions in actors"));
                    }
                    self.advance();
                    if let Some(w @ ("async" | "structural")) = self.word_at(0) {
                        return Err(unsupported(self.pos(), &format!("'{w}' static functions")));
                    }
                    self.expect_word("fnc")?;
                    let method = self.parse_method(public, true, false)?;
                    m.methods.push(method);
                }
                Some("constructor") => {
                    if actor {
                        return Err(Diagnostic::new(
                            self.pos(),
                            "E_ACTOR",
                            "actors do not declare constructors; initialize actor-local state with fields",
                        ));
                    }
                    if m.ctor.is_some() {
                        return Err(Diagnostic::new(
                            self.pos(),
                            "E_DUPLICATE",
                            format!("class '{owner}' may declare at most one constructor"),
                        ));
                    }
                    self.advance();
                    self.expect(Tok::LParen, "'('")?;
                    let params = self.parse_params()?;
                    let body = self.parse_block()?;
                    m.ctor = Some(Constructor { pos: mpos, params, body });
                }
                Some("state") if actor => {
                    self.advance();
                    // Explicit actor-owned sealed state with a typed initializer.
                    // The browser profile currently admits only int/bool.
                    let mut f = self.parse_named_field(visibility, true)?;
                    f.mode = FieldMode::ActorState;
                    m.fields.push(f);
                }
                Some("final") => {
                    self.advance();
                    if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
                        let f = self.parse_named_field(visibility, actor)?;
                        m.fields.push(f);
                    } else if actor {
                        return Err(self.expected("'name: type' after 'final' in an actor"));
                    } else {
                        let referent_mutable = self.eat_word("mut");
                        let f = self.parse_type_first_field(visibility, FieldMode::Final, FieldBinding::Final, referent_mutable)?;
                        m.fields.push(f.field);
                    }
                }
                Some("mut") if !actor => {
                    self.advance();
                    let f = self.parse_type_first_field(visibility, FieldMode::Constructor, FieldBinding::Let, true)?;
                    m.fields.push(f.field);
                }
                Some(w @ ("let" | "val" | "const")) => {
                    let mode = match (w, actor) {
                        ("let", true) => FieldMode::ActorState,
                        ("let", false) => FieldMode::Constructor,
                        _ => FieldMode::Final,
                    };
                    let binding = match (w, actor) {
                        ("let", true) => FieldBinding::ActorState,
                        ("let", false) => FieldBinding::Let,
                        ("val", _) => FieldBinding::Val,
                        ("const", _) => FieldBinding::Const,
                        _ => unreachable!("exhaustive field keyword"),
                    };
                    self.advance();
                    // In 'val mut T x', val still forbids name rebinding while
                    // mut requests separately checked writes through the object.
                    let referent_mutable = self.eat_word("mut");
                    if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
                        return Err(self.expected("a field type before the field name"));
                    }
                    let f = self.parse_type_first_field(visibility, mode, binding, referent_mutable)?;
                    if f.init_was_colon {
                        return Err(Diagnostic::new(
                            f.field.pos,
                            "E_SYNTAX",
                            "a 'let'/'val'/'const' field initializer uses '='",
                        ));
                    }
                    m.fields.push(f.field);
                }
                Some("fnc" | "mtd") if self.is_word("fnc")
                    || (matches!(self.peek_at(1), Tok::Ident(_))
                        && matches!(self.peek_at(2), Tok::LParen | Tok::Lt))
                    || Self::return_first_header_tokens(&self.toks[self.i + 1..]) => {
                    self.advance();
                    let method = self.parse_method(public, false, override_member)?;
                    m.methods.push(method);
                }
                // No keyword: return-first class/actor method, e.g.
                // int <- calculate(int x) { return x * 2; }
                _ if self.is_return_first_header() => {
                    if visibility == FieldVisibility::Package {
                        return Err(unsupported(mpos, "pub[pkg] on non-field class members"));
                    }
                    let method = self.parse_method(public, false, override_member)?;
                    m.methods.push(method);
                }
                Some("susp" | "suspends") if actor => {
                    if public {
                        return Err(Diagnostic::new(mpos, "E_PERSIST_SIGNATURE",
                            "persistence hooks are actor-private lifecycle methods"));
                    }
                    let hook = self.parse_persistence_hook(owner)?;
                    if m.persistence_hooks.iter().any(|existing: &ActorPersistenceHook| existing.name == hook.name)
                        || m.methods.iter().any(|other| other.name == hook.name) {
                        return Err(Diagnostic::new(hook.pos, "E_DUPLICATE",
                            "duplicate persistence hook or conflicting actor method"));
                    }
                    m.persistence_hooks.push(hook);
                }
                Some(w @ ("async" | "suspend" | "suspends" | "structural" | "abstract" | "nlex" | "shared")) => {
                    return Err(unsupported(self.pos(), &format!("'{w}' members")));
                }
                Some("receive") if actor && *self.peek_at(1) == Tok::LParen => {
                    if public {
                        return Err(Diagnostic::new(
                            mpos,
                            "E_ACTOR",
                            format!("receive handler '{owner}.receive' is actor-local and cannot be pub"),
                        ));
                    }
                    if m.receive.is_some() {
                        return Err(Diagnostic::new(
                            self.pos(),
                            "E_DUPLICATE",
                            format!("actor '{owner}' already declares receive"),
                        ));
                    }
                    let r = self.parse_receive(owner)?;
                    m.receive = Some(r);
                }
                Some(_) if *self.peek_at(1) == Tok::LParen => {
                    let method = self.parse_method(public, false, override_member)?;
                    m.methods.push(method);
                }
                Some(_) if *self.peek_at(1) == Tok::Colon && !actor => {
                    let f = self.parse_named_field(visibility, actor)?;
                    m.fields.push(f);
                }
                Some(_) if matches!(self.peek_at(1), Tok::Ident(_)) && !actor => {
                    // Bare type-first class fields default to 'let' for every
                    // type, per accepted atto-spec class-field-binding-defaults-v1.
                    // Field binding does not grant mutable receiver authority;
                    // explicit val/final/const remain non-rebindable and
                    // separate referent 'mut' never bypasses loan checks.
                    let f = self.parse_type_first_field(
                        visibility, FieldMode::Constructor, FieldBinding::Let, false
                    )?;
                    m.fields.push(f.field);
                }
                _ => {
                    return Err(self.expected(if actor {
                        "an actor member (field, method or receive)"
                    } else {
                        "a class member (field, constructor or method)"
                    }))
                }
            }
        }
        Ok(m)
    }

    /// `name: type [= expr]` (immutable field).
    fn parse_named_field(&mut self, visibility: FieldVisibility, _actor: bool) -> R<Field> {
        let (name, pos) = self.ident("a field name")?;
        self.expect(Tok::Colon, "':'")?;
        let ty = self.parse_type()?;
        if !self.eat(&Tok::Assign) {
            return Err(unsupported(self.pos(), "fields without an initializer"));
        }
        let init = self.parse_expr()?;
        self.terminator()?;
        Ok(Field {
            name,
            pos,
            ty,
            visibility,
            mode: FieldMode::Final,
            binding: FieldBinding::Final,
            referent_mutable: false,
            init: Some(init),
        })
    }

    /// `type name (":" | "=") expr` or deferred `final T name;`.
    fn parse_type_first_field(
        &mut self, visibility: FieldVisibility, mode: FieldMode,
        binding: FieldBinding, referent_mutable: bool,
    ) -> R<TypeFirstField> {
        let ty = self.parse_type()?;
        let (name, pos) = self.ident("a field name")?;
        let init_was_colon = if self.eat(&Tok::Colon) {
            true
        } else if self.eat(&Tok::Assign) {
            false
        } else if binding == FieldBinding::Final {
            // No runtime fallback value is synthesized: this is an explicit
            // constructor-owned, exactly-once initialization obligation.
            self.terminator()?;
            return Ok(TypeFirstField {
                field: Field {
                    name, pos, ty, visibility, mode, binding,
                    referent_mutable, init: None,
                },
                init_was_colon: false,
            });
        } else {
            return Err(unsupported(self.pos(),
                "fields without an initializer (only 'final' supports checked deferred assignment)"));
        };
        let init = Some(self.parse_expr()?);
        self.terminator()?;
        Ok(TypeFirstField {
            field: Field {
                name,
                pos,
                ty,
                visibility,
                mode,
                binding,
                referent_mutable,
                init,
            },
            init_was_colon,
        })
    }

    /// A bounded lookahead recognizes a return-first type spelling without
    /// ever treating '<-' as a general-purpose operator. It admits nested
    /// parameterized result types (Option<int>, Result<int,string>, etc.) at
    /// the declaration boundary; the real type parser must still validate
    /// each type and resolve its ownership/ABI contract.
    fn is_return_first_header(&self) -> bool {
        Self::return_first_header_tokens(&self.toks[self.i..])
    }

    /// A receiverless mtd marker precedes an existing return-first header.
    /// Keep adjacent mtd<T> as a type spelling, and mtd(...) as a receiver.
    pub(crate) fn receiverless_mtd_header_tokens(tokens: &[Token]) -> bool {
        let Some(marker) = tokens.first() else { return false; };
        let Some(next) = tokens.get(1) else { return false; };
        if !matches!(&marker.tok, Tok::Ident(word) if word == "mtd") {
            return false;
        }
        if next.tok == Tok::Lt {
            if next.pos.line == marker.pos.line && next.pos.col == marker.pos.col + 3 {
                return false;
            }
        } else if Self::return_first_header_tokens(tokens) {
            return false;
        }
        Self::return_first_header_tokens(&tokens[1..])
    }

    pub(crate) fn return_first_header_tokens(tokens: &[Token]) -> bool {
        let at = |n: usize| tokens.get(n).map(|t| &t.tok);
        // The wrapped result is unambiguous only at a declaration boundary.
        if at(0) == Some(&Tok::Lt) {
            let mut depth = 0usize;
            for n in 0..=MAX_DEPTH as usize {
                match at(n) {
                    Some(Tok::Lt) => depth += 1,
                    Some(Tok::Gt) => {
                        if depth == 0 { return false; }
                        depth -= 1;
                        if depth == 0 {
                            let name = n + 1 + usize::from(matches!(at(n+1),
                                Some(Tok::LeftArrow | Tok::SignatureBullet)));
                            return n > 1 && matches!(at(name), Some(Tok::Ident(_)))
                                && at(name+1) == Some(&Tok::LParen);
                        }
                    }
                    Some(Tok::Ident(_) | Tok::Comma | Tok::Dot) => {}
                    _ => return false,
                }
            }
            return false;
        }
        if !matches!(at(0), Some(Tok::Ident(_))) { return false; }
        if matches!(at(1), Some(Tok::LeftArrow | Tok::SignatureBullet)) { return true; }
        if at(1) != Some(&Tok::Lt) { return false; }
        let mut depth = 0usize;
        for n in 1..=MAX_DEPTH as usize {
            match at(n) {
                Some(Tok::Lt) => depth += 1,
                Some(Tok::Gt) => {
                    if depth == 0 { return false; }
                    depth -= 1;
                    if depth == 0 { return matches!(at(n+1), Some(Tok::LeftArrow | Tok::SignatureBullet)); }
                }
                Some(Tok::Ident(_) | Tok::Comma | Tok::Dot) => {}
                _ => return false,
            }
        }
        false
    }

    /// Normalize name-first and return-first headers to one callable signature.
    /// The left arrow is a single lexical token and never a value operator.
    fn parse_named_callable_header(
        &mut self, what: &'static str,
    ) -> R<CallableHeader> {
        let angle_type = self.eat(&Tok::Lt);
        let return_first = !angle_type && self.is_return_first_header();
        let prefixed_type = if angle_type {
            let annotation = if self.eat_word("infer") {
                (Type::Void, true)
            } else {
                (self.parse_type()?, false)
            };
            self.expect(Tok::Gt, "'>' after prefix return type")?;
            if !self.eat(&Tok::SignatureBullet) { self.eat(&Tok::LeftArrow); }
            Some(annotation)
        } else if return_first {
            let annotation = if self.eat_word("infer") {
                (Type::Void, true)
            } else {
                (self.parse_type()?, false)
            };
            if !self.eat(&Tok::SignatureBullet) {
                self.expect(Tok::LeftArrow, "'<-' or '•' after return type")?;
            }
            Some(annotation)
        } else {
            None
        };
        let (name, pos) = self.ident(what)?;
        if *self.peek() == Tok::Lt {
            return Err(unsupported(self.pos(), "generic named callables"));
        }
        self.expect(Tok::LParen, "'('")?;
        if what == "a method name" && self.is_word("self") {
            return Err(unsupported(self.pos(), "explicit 'self' receivers"));
        }
        let params = self.parse_params()?;
        if what == "a method name" && *self.peek() == Tok::LParen {
            return Err(unsupported(self.pos(), "curried method parameter lists"));
        }
        let arrow_type = prefixed_type.is_none() && *self.peek() == Tok::Arrow;
        let colon_type = prefixed_type.is_none() && *self.peek() == Tok::Colon;
        let (ret, infer) = if let Some(annotation) = prefixed_type {
            if matches!(self.peek(), Tok::Colon | Tok::Arrow) {
                return Err(Diagnostic::new(self.pos(), "E_RETURN_ANNOTATION",
                    "a return-first callable cannot declare a second return type"));
            }
            annotation
        } else {
            self.parse_return_spec(&params)?
        };
        Ok(CallableHeader {
            name, pos, params, ret, infer, arrow_type, colon_type, return_first: return_first || angle_type,
        })
    }

    /// Method head after any `fnc`/`method`/`static fnc` keyword.
    fn parse_method(&mut self, public: bool, is_static: bool, override_member: bool) -> R<Method> {
        let CallableHeader {
            name, pos, params, ret, infer, arrow_type, colon_type, return_first,
        } = self.parse_named_callable_header("a method name")?;
        // For an explicit inferred result, the comma/end body still has a
        // checked tail return, never a silently discarded terminal expression.
        let body = self.parse_callable_body(arrow_type, colon_type, return_first,
            if infer { Type::Int } else { ret })?;
        let ret = if infer { self.infer_callable_return(&body, &params)? } else { ret };
        Ok(Method {
            name,
            pos,
            public,
            is_static,
            override_member,
            params,
            ret,
            body,
        })
    }

    /// `receive ( ActorMail < T > name ) [ : void ] block`.
    fn parse_receive(&mut self, owner: &str) -> R<Receive> {
        let pos = self.pos();
        self.advance();
        self.expect(Tok::LParen, "'('")?;
        if !self.is_word("ActorMail") {
            return Err(Diagnostic::new(
                self.pos(),
                "E_TYPE",
                format!("actor mailbox handler '{owner}.receive' parameter must be ActorMail<T>"),
            ));
        }
        self.advance();
        if *self.peek() != Tok::Lt {
            return Err(Diagnostic::new(
                self.pos(),
                "E_TYPE",
                "ActorMail requires an explicit payload type, for example ActorMail<int>",
            ));
        }
        self.advance();
        let payload = self.parse_type()?;
        self.expect(Tok::Gt, "'>'")?;
        let (mail, _) = self.ident("a mail parameter name")?;
        if *self.peek() == Tok::Comma {
            return Err(Diagnostic::new(
                self.pos(),
                "E_TYPE",
                format!("actor mailbox handler '{owner}.receive' takes exactly one ActorMail<T> parameter"),
            ));
        }
        self.expect(Tok::RParen, "')'")?;
        let (result, inferred) = self.parse_return_spec(&[])?;
        if inferred || result != Type::Void {
            return Err(Diagnostic::new(
                pos,
                "E_TYPE",
                format!("actor mailbox handler '{owner}.receive' must explicitly return void"),
            ));
        }
        let body = self.parse_block()?;
        Ok(Receive { pos, mail, payload, envelope: true, body })
    }

    /// Named callables MUST spell their return, including void. The second
    /// component records an explicit `infer` (never an omitted annotation).
    fn parse_return_spec(&mut self, params: &[Param]) -> R<(Type, bool)> {
        if !(self.eat(&Tok::Colon) || self.eat(&Tok::Arrow)) {
            return Err(Diagnostic::new(self.pos(), "E_RETURN_ANNOTATION",
                "named callable requires an explicit return type: -> T, -> void or -> infer"));
        }
        if self.eat_word("infer") {
            return Ok((Type::Void, true));
        }
        // Preserve the independent checked static typeof return contract from
        // current main while enforcing mandatory explicit result annotations.
        if self.eat_word("typeof") {
            let pos = self.pos();
            if self.eat(&Tok::Bang) {
                return Err(Diagnostic::new(pos, "E_TYPE_QUERY_UNSUPPORTED",
                    "typeof! is not a type operator; use typeof name"));
            }
            let parenthesized = self.eat(&Tok::LParen);
            let (name, _) = self.ident("a binding name after typeof")?;
            if parenthesized {
                self.expect(Tok::RParen, "')' after the typeof binding")?;
            }
            if name == "fnc" {
                return Err(Diagnostic::new(pos, "E_TYPE_QUERY_UNSUPPORTED",
                    "typeof fnc(...) callable types are not yet implemented in this browser backend"));
            }
            return match params.iter().find(|p| p.name == name) {
                Some(p) => Ok((p.ty, false)),
                None => Err(Diagnostic::new(pos, "E_TYPE_QUERY_UNBOUND",
                    format!("typeof {name} must reference a declared parameter in this AOT profile"))),
            };
        }
        Ok((self.parse_type()?, false))
    }

    /// Conservative, lexical return inference for the browser subset. Unlike
    /// an implicit void fallback, unresolved calls / complex value expressions
    /// must fail closed before typed IR or guest code generation.
    fn infer_callable_return(&self, body: &[Stmt], params: &[Param]) -> R<Type> {
        fn expr_type(expr: &Expr, params: &[Param]) -> R<Type> {
            let fail = || Diagnostic::new(expr.pos, "E_RETURN_INFER",
                "cannot prove inferred return type; declare a concrete result");
            match &expr.kind {
                ExprKind::Int(_) => Ok(Type::Int),
                ExprKind::Bool(_) => Ok(Type::Bool),
                ExprKind::Float(_) => Ok(Type::Float),
                ExprKind::Str(_) => Ok(Type::Str),
                // The checker verifies the ascribed type before codegen;
                // inferred callable returns may use the declared expectation.
                ExprKind::Ascribe(_, ty, _) => Ok(*ty),
                ExprKind::Var(name) => params.iter().find(|p| p.name == *name)
                    .map(|p| p.ty).ok_or_else(fail),
                ExprKind::Unary(UnOp::Neg | UnOp::Plus, e) => {
                    let t = expr_type(e, params)?;
                    if matches!(t, Type::Int | Type::Float) { Ok(t) } else { Err(fail()) }
                }
                ExprKind::Unary(UnOp::Not, e) => {
                    if expr_type(e, params)? == Type::Bool { Ok(Type::Bool) } else { Err(fail()) }
                }
                ExprKind::Binary(op, a, b) => {
                    let l = expr_type(a, params)?;
                    let r = expr_type(b, params)?;
                    match op {
                        BinOp::Add | BinOp::Sub | BinOp::Mul if l == r
                            && matches!(l, Type::Int | Type::Float) => Ok(l),
                        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le |
                        BinOp::Gt | BinOp::Ge if l == r => Ok(Type::Bool),
                        BinOp::And | BinOp::Or if l == Type::Bool && r == Type::Bool => Ok(Type::Bool),
                        _ => Err(fail()),
                    }
                }
                ExprKind::Ternary(_, yes, no) => {
                    let a = expr_type(yes, params)?;
                    let b = expr_type(no, params)?;
                    if a == b { Ok(a) } else { Err(fail()) }
                }
                _ => Err(fail()),
            }
        }
        fn collect(stmt: &Stmt, params: &[Param], out: &mut Vec<(Type, Pos)>) -> R<()> {
            match stmt {
                Stmt::Return(value, pos) => {
                    let ty = match value {
                        Some(expr) => expr_type(expr, params)?,
                        None => Type::Void,
                    };
                    out.push((ty, *pos));
                }
                Stmt::Block(body) | Stmt::StateWrite { body, .. } |
                Stmt::UsingTelemetry { body, .. } |
                Stmt::Loop { body, .. } | Stmt::While { body, .. } |
                Stmt::ForIn { body, .. } => {
                    for stmt in body { collect(stmt, params, out)?; }
                }
                Stmt::If { arms, otherwise, .. } => {
                    for (_, body) in arms {
                        for stmt in body { collect(stmt, params, out)?; }
                    }
                    if let Some(body) = otherwise {
                        for stmt in body { collect(stmt, params, out)?; }
                    }
                }
                Stmt::For { init, update, body, .. } => {
                    if let Some(s) = init { collect(s, params, out)?; }
                    if let Some(s) = update { collect(s, params, out)?; }
                    for stmt in body { collect(stmt, params, out)?; }
                }
                Stmt::Try { body, catch, finally, .. } => {
                    for stmt in body { collect(stmt, params, out)?; }
                    if let Some((_, body)) = catch {
                        for stmt in body { collect(stmt, params, out)?; }
                    }
                    if let Some(body) = finally {
                        for stmt in body { collect(stmt, params, out)?; }
                    }
                }
                Stmt::Match { arms, .. } => {
                    for arm in arms {
                        for stmt in &arm.body { collect(stmt, params, out)?; }
                    }
                }
                _ => {}
            }
            Ok(())
        }
        let mut returns = Vec::new();
        for stmt in body { collect(stmt, params, &mut returns)?; }
        let Some((result, _)) = returns.first().copied() else { return Ok(Type::Void); };
        for (candidate, pos) in returns.iter().copied().skip(1) {
            if candidate != result {
                return Err(Diagnostic::new(pos, "E_RETURN_INFER",
                    "incompatible return types in an explicit infer callable"));
            }
        }
        Ok(result)
    }

    /// Parameters after `(` up to and including `)`.
    fn parse_params(&mut self) -> R<Vec<Param>> {
        let mut params: Vec<Param> = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                if params.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_SOURCE_LIMIT",
                        format!("more than {MAX_PARAMS} parameters"),
                    ));
                }
                let p = self.parse_param()?;
                if params.iter().any(|q| q.name == p.name) {
                    return Err(Diagnostic::new(
                        p.pos,
                        "E_DUPLICATE",
                        format!("duplicate parameter name '{}'", p.name),
                    ));
                }
                params.push(p);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        self.expect(Tok::RParen, "')'")?;
        Ok(params)
    }

    fn parse_func(&mut self) -> R<Func> {
        if *self.peek() == Tok::At {
            return Err(unsupported(self.pos(), "annotations"));
        }
        let start = self.pos();
        self.eat_word("pub");
        let is_pure = self.eat_word("pure");
        // Restore contextual negative color from merged #1917. Only a named
        // fnc/routine header (or a conflicting color sequence) consumes nos/nosusp.
        // The lexer and return-first named types remain unchanged.
        let positive = |w: Option<&str>| matches!(w, Some("susp" | "suspends"));
        let negative = |w: Option<&str>| matches!(w, Some("nos" | "nosusp"));
        let first = self.word_at(0);
        let is_suspending = positive(first);
        let explicit_negative = negative(first) &&
            (matches!(self.word_at(1), Some("fnc" | "routine")) ||
             positive(self.word_at(1)) || negative(self.word_at(1)));
        if is_suspending || explicit_negative {
            self.advance();
            if positive(self.word_at(0)) || negative(self.word_at(0)) {
                return Err(Diagnostic::new(self.pos(), "E_DUPLICATE_EFFECT",
                    "suspension color must occur once; positive and negative markers cannot be combined"));
            }
        }
        if self.is_word("private") {
            return Err(unsupported(self.pos(), "'private' visibility"));
        }
        for m in [
            "async",
            "suspend",
            "nlex",
            "abstract",
            "structural",
            "static",
            "generator",
        ] {
            if self.is_word(m) {
                return Err(unsupported(self.pos(), &format!("'{m}' callables")));
            }
        }
        let ordinary_fnc = self.eat_word("fnc");
        let has_keyword = ordinary_fnc || self.eat_word("routine");
        if !has_keyword && Self::receiverless_mtd_header_tokens(&self.toks[self.i..]) {
            self.advance();
        }
        // The only permitted keyword-free top-level callable is the
        // unambiguous, return-first T <- name(args) declaration.
        if !has_keyword && !self.is_return_first_header() {
            if let Some(w) = self.word_at(0) {
                if UNSUPPORTED_STMT.contains(&w) || matches!(w, "val" | "let" | "const") {
                    return Err(unsupported(self.pos(), &format!("top-level '{w}'")));
                }
            }
            return Err(Diagnostic::new(
                self.pos(), "E_TOPLEVEL",
                "expected fnc/routine or a return-first '<-' callable declaration",
            ));
        }
        let is_generator = if *self.peek() == Tok::Star {
            self.advance();
            self.expect_word("gen")?;
            true
        } else {
            false
        };
        let CallableHeader {
            name, pos, params, ret, infer, arrow_type, colon_type, return_first,
        } = self.parse_named_callable_header("a function name")?;
        let declared_effects = self.parse_effect_clauses()?;
        if is_pure && is_generator {
            return Err(Diagnostic::new(pos, "E_PURE",
                "pure generator effects require verified continuation semantics"));
        }
        if is_generator && ret != Type::GeneratorInt {
            return Err(Diagnostic::new(pos, "E_TYPE",
                "a 'fnc *gen' declaration must return Generator<int> in this frontend stage"));
        }
        if is_suspending && (is_generator || is_pure) { return Err(unsupported(pos, "suspending generator or pure callable")); }
        self.in_generator = is_generator;
        self.in_suspending = is_suspending;
        let previous_stage = self.named_stage_allowed;
        self.named_stage_allowed = ordinary_fnc && !is_generator && !is_suspending && !infer
            && declared_effects.is_none() && *self.peek() == Tok::LBrace;
        let body = self.parse_callable_body(arrow_type, colon_type, return_first,
            if infer { Type::Int } else { ret });
        self.named_stage_allowed = previous_stage;
        self.in_generator = false;
        self.in_suspending = false;
        let body = body?;
        let ret = if infer { self.infer_callable_return(&body, &params)? } else { ret };
        let _ = start;
        Ok(Func {
            name,
            pos,
            is_generator,
            is_suspending,
            is_pure,
            declared_effects,
            params,
            ret,
            body,
        })
    }

    /// Explicit exceptional-effect clauses are a *checked upper bound*
    /// for ordinary throw and raise. A completely unannotated function
    /// keeps inferred legacy behavior. The panic channel is parsed and
    /// retained, but fatal-trap analysis is not yet certified.
    fn parse_effect_clauses(&mut self) -> R<Option<DeclaredEffects>> {
        let mut declared = DeclaredEffects::default();
        let mut any = false;
        loop {
            let kind = match self.word_at(0) {
                Some("throws") => "throws",
                Some("raises") => "raises",
                Some("panics") => "panics",
                _ => return Ok(any.then_some(declared)),
            };
            if *self.peek_at(1) != Tok::LParen {
                // Keep unsupported free-form Java-style headers in the
                // existing parser error path rather than consuming body text.
                return Ok(any.then_some(declared));
            }
            let pos = self.pos();
            let seen = match kind {
                "throws" => declared.throws,
                "raises" => declared.raises,
                "panics" => declared.panics,
                _ => unreachable!(),
            };
            if seen {
                return Err(Diagnostic::new(pos, "E_DUPLICATE",
                    format!("duplicate '{kind}' effect clause")));
            }
            match kind {
                "throws" => declared.throws = true,
                "raises" => declared.raises = true,
                "panics" => declared.panics = true,
                _ => unreachable!(),
            }
            any = true;
            self.advance();
            self.advance();
            let (ty, ty_pos) = self.ident("an Error type in the effect clause")?;
            if ty != "Error" {
                return Err(Diagnostic::new(ty_pos, "E_TYPE",
                    format!("'{kind}' admits only the built-in Error in this browser slice, found '{ty}'")));
            }
            if self.eat(&Tok::Comma) {
                return Err(Diagnostic::new(self.pos(), "E_DUPLICATE",
                    format!("duplicate Error type in '{kind}' effect clause")));
            }
            self.expect(Tok::RParen, "')' to close the effect clause")?;
            // `throws(Error), raises(Error)`: a comma may separate clauses.
            if *self.peek() == Tok::Comma
                && matches!(self.word_at(1), Some("throws" | "raises" | "panics"))
                && *self.peek_at(2) == Tok::LParen
            {
                self.advance();
            }
        }
    }

    /// Braced and keyword/end forms both produce the same checked Try node.
    /// The Wasm profile still admits one Error handler (or catch() to ignore
    /// it); no additional effects or recovery semantics are introduced.
    fn parse_try(&mut self, pos: Pos) -> R<Stmt> {
        self.advance();
        let braced = *self.peek() == Tok::LBrace;
        let body = if braced {
            self.parse_block()?
        } else {
            self.parse_stmts_until(&["catch", "finally", "end"])?
        };
        let catch = if self.eat_word("catch") {
            self.expect(Tok::LParen, "'(' after 'catch'")?;
            let binder = if self.eat(&Tok::RParen) {
                // The checker never introduces an accessible catch binding
                // for this restricted EH slice.
                "$catch_ignored".to_owned()
            } else {
                let (ty, ty_pos) = self.ident("the caught Error type")?;
                if ty != "Error" {
                    return Err(Diagnostic::new(ty_pos, "E_TYPE",
                        "this browser slice catches only the built-in Error"));
                }
                let (binder, _) = self.ident("a catch binding name")?;
                self.expect(Tok::RParen, "')' after the catch binding")?;
                binder
            };
            let handler = if braced {
                self.parse_block()?
            } else {
                self.parse_stmts_until(&["catch", "finally", "end"])?
            };
            Some((binder, handler))
        } else {
            None
        };
        if self.is_word("catch") {
            return Err(Diagnostic::new(self.pos(), "E_DUPLICATE", "multiple catch clauses"));
        }
        let finally = if self.eat_word("finally") {
            Some(if braced {
                self.parse_block()?
            } else {
                self.parse_stmts_until(&["catch", "finally", "end"])?
            })
        } else {
            None
        };
        if catch.is_none() && finally.is_none() {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "'try' requires a 'catch' or 'finally' clause"));
        }
        if !braced {
            if self.is_word("catch") || self.is_word("finally") {
                return Err(Diagnostic::new(self.pos(), "E_DUPLICATE",
                    "catch must precede finally; at most one finally is allowed"));
            }
            self.expect_word("end")?;
        }
        Ok(Stmt::Try { body, catch, finally, pos })
    }

    /// Shared registration factory header: \`|T first, T second|\`.
    /// These are explicit values evaluated at registration, not lexical captures.
    fn parse_cleanup_factory_params(&mut self) -> R<Vec<(String, Type, Pos)>> {
        self.expect(Tok::Pipe, "'|' to open the factory parameters")?;
        let mut params: Vec<(String, Type, Pos)> = Vec::new();
        if !self.eat(&Tok::Pipe) {
            loop {
                if params.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT",
                        "too many cleanup factory parameters"));
                }
                let ty = self.parse_type()?;
                let (name, p) = self.ident("a cleanup factory parameter")?;
                if name == "_" || params.iter().any(|(n, ..)| *n == name) {
                    return Err(Diagnostic::new(p, "E_DUPLICATE",
                        format!("duplicate or reserved factory parameter '{name}'")));
                }
                params.push((name, ty, p));
                if self.eat(&Tok::Pipe) { break; }
                self.expect(Tok::Comma, "',' or '|' after a factory parameter")?;
            }
        }
        Ok(params)
    }

    /// A deferred cleanup can be a block, a zero-argument lambda, or a
    /// factory with explicit, single-evaluation captures.
    fn parse_cleanup_pipeline_args(&mut self) -> R<Vec<Expr>> {
        let mut grouped = None;
        if *self.peek() == Tok::LParen {
            let mut trial = self.clone();
            if let Ok(args) = trial.parse_args() {
                if trial.eat(&Tok::PipeGt) {
                    *self = trial;
                    grouped = Some(args);
                }
            }
        }
        self.enter()?;
        let saved = self.cond;
        self.cond = 0;
        let result = (|| -> R<Vec<Expr>> {
            let mut args = match grouped {
                Some(args) => args,
                None => {
                    let argument = self.parse_logical_or()?;
                    self.expect(Tok::PipeGt, "'|>' before the cleanup factory")?;
                    vec![argument]
                }
            };
            let mut links = 0;
            // Only the final inline stage produces a registration callback.
            // Preceding scalar named stages use ordinary forward-call lowering.
            while *self.peek() != Tok::Pipe && !(*self.peek() == Tok::LParen && *self.peek_at(1) == Tok::Pipe) {
                let pos = self.pos();
                if args.len() != 1 {
                    return Err(unsupported(pos, "multi-argument intermediate cleanup pipeline stages"));
                }
                if self.is_word("await") || self.is_word("defer") || self.is_word("recover") {
                    return Err(unsupported(pos, "suspending or registration-valued intermediate cleanup stages"));
                }
                let stage = self.parse_postfix()?;
                let (name, mut stage_args) = match stage.kind {
                    ExprKind::Var(name) => (name, Vec::new()),
                    ExprKind::Call(name, args) => (name, args),
                    _ => return Err(unsupported(pos, "cleanup pipeline stages other than named function calls")),
                };
                if stage_args.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "pipeline exceeds the call argument limit"));
                }
                self.grow(1)?;
                links += 1;
                stage_args.insert(0, args.pop().expect("checked scalar pipeline input"));
                args.push(Expr { kind: ExprKind::Call(name, stage_args), pos });
                self.expect(Tok::PipeGt, "'|>' before the next stage or inline cleanup factory")?;
            }
            self.height -= links;
            Ok(args)
        })();
        self.cond = saved;
        self.leave();
        result
    }


    fn parse_nullary_cleanup_body(&mut self) -> R<Vec<Stmt>> {
        if !self.eat_word("_") {
            self.expect(Tok::Pipe, "'_' or '||' for the zero-argument deferred cleanup")?;
            self.expect(Tok::Pipe, "empty '||' for the deferred cleanup")?;
        }
        self.expect(Tok::Arrow, "'->' before the deferred cleanup body")?;
        self.parse_block()
    }


    fn parse_defer(&mut self, pos: Pos) -> R<Stmt> {
        self.advance();
        let (params, body, args) = if *self.peek() == Tok::LBrace {
            (Vec::new(), self.parse_block()?, Vec::new())
        } else if self.eat_word("_") {
            self.expect(Tok::Arrow, "'->' after 'defer _'")?;
            (Vec::new(), self.parse_block()?, Vec::new())
        } else if self.eat(&Tok::Pipe) {
            self.expect(Tok::Pipe, "empty '||' lambda after 'defer'")?;
            self.expect(Tok::Arrow, "'->' after 'defer ||'")?;
            (Vec::new(), self.parse_block()?, Vec::new())
        } else if *self.peek() == Tok::LParen && *self.peek_at(1) == Tok::Pipe {
            self.advance();
            let params = self.parse_cleanup_factory_params()?;
            self.expect(Tok::Arrow, "'->' after the defer factory parameters")?;
            let body = self.parse_nullary_cleanup_body()?;
            self.expect(Tok::RParen, "')' after the defer factory")?;
            let args = self.parse_args()?;
            (params, body, args)
        } else {
            let args = self.parse_cleanup_pipeline_args()?;
            let grouped = self.eat(&Tok::LParen);
            let params = self.parse_cleanup_factory_params()?;
            self.expect(Tok::Arrow, "'->' after the defer factory parameters")?;
            let body = self.parse_nullary_cleanup_body()?;
            if grouped { self.expect(Tok::RParen, "')' after the defer factory")?; }
            (params, body, args)
        };
        self.terminator()?;
        Ok(Stmt::Defer { params, body, args, pos })
    }

    /// Recovery handlers receive a lexical, non-escaping ErrorView and a
    /// one-shot cursor; either binder may carry its explicit special type.
    fn parse_recovery_handler(&mut self, params: &[(String, Type, Pos)])
        -> R<(String, String, Vec<Stmt>)>
    {
        self.expect(Tok::Pipe, "'|' to open the recovery handler")?;
        if self.word_at(0) == Some("ErrorView") && matches!(self.peek_at(1), Tok::Ident(_)) {
            self.advance();
        }
        let (err, err_pos) = self.ident("the recovery error handle")?;
        self.expect(Tok::Comma, "',' after the recovery error handle")?;
        if self.word_at(0) == Some("RecoveryCursor") && matches!(self.peek_at(1), Tok::Ident(_)) {
            self.advance();
        }
        let (cursor, cursor_pos) = self.ident("the recovery cursor")?;
        if err == cursor || err == "_" || cursor == "_" ||
            params.iter().any(|(n, ..)| *n == err || *n == cursor)
        {
            return Err(Diagnostic::new(if err == "_" { err_pos } else { cursor_pos },
                "E_DUPLICATE", "recovery bindings must be distinct and cannot be '_'"));
        }
        self.expect(Tok::Pipe, "'|' after the recovery cursor")?;
        self.expect(Tok::Arrow, "'->' before the recovery handler body")?;
        let body = self.parse_block()?;
        Ok((err, cursor, body))
    }

    /// Canonical \`recover |err, cursor| -> { ... };\` and compatible
    /// \`recover (|T v| -> |err, cursor| -> { ... })(value);\`.
    fn parse_recover(&mut self, pos: Pos) -> R<Stmt> {
        self.advance();
        let (params, err, cursor, body, args) = if *self.peek() == Tok::LParen && *self.peek_at(1) == Tok::Pipe {
            self.advance();
            let params = self.parse_cleanup_factory_params()?;
            self.expect(Tok::Arrow, "'->' after the recovery factory parameters")?;
            let (err, cursor, body) = self.parse_recovery_handler(&params)?;
            self.expect(Tok::RParen, "')' to close the recovery factory")?;
            let args = self.parse_args()?;
            (params, err, cursor, body, args)
        } else if *self.peek() == Tok::Pipe {
            let (err, cursor, body) = self.parse_recovery_handler(&[])?;
            (Vec::new(), err, cursor, body, Vec::new())
        } else {
            let args = self.parse_cleanup_pipeline_args()?;
            let grouped = self.eat(&Tok::LParen);
            let params = self.parse_cleanup_factory_params()?;
            self.expect(Tok::Arrow, "'->' after the recovery factory parameters")?;
            let (err, cursor, body) = self.parse_recovery_handler(&params)?;
            if grouped { self.expect(Tok::RParen, "')' to close the recovery factory")?; }
            (params, err, cursor, body, args)
        };
        self.terminator()?;
        Ok(Stmt::Recover { params, err, cursor, body, args, pos })
    }

    fn parse_param(&mut self) -> R<Param> {
        let pos = self.pos();
        if self.is_word("structural") {
            return Err(unsupported(pos, "structural parameters"));
        }
        // compatibility form `name: type [mut]`
        if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
            let (name, pos) = self.ident("a parameter name")?;
            self.advance();
            let ty = self.parse_type()?;
            let mutable = self.eat_word("mut");
            return self.finish_param(name, ty, mutable, pos);
        }
        let ty = self.parse_type()?;
        let mutable = self.eat_word("mut");
        let (name, pos) = self.ident("a parameter name")?;
        self.finish_param(name, ty, mutable, pos)
    }

    fn finish_param(&self, name: String, ty: Type, mutable: bool, pos: Pos) -> R<Param> {
        if ty == Type::Void {
            return Err(Diagnostic::new(pos, "E_TYPE", "a parameter cannot have type void"));
        }
        if *self.peek() == Tok::Assign {
            return Err(unsupported(self.pos(), "default parameter values"));
        }
        Ok(Param { name, ty, mutable, omittable: false, none_default: None, omission_default: None, pos })
    }

    // ----------------------------------------------------------- statements

    /// Braces, explicit begin/end and return-first bare statement/end use
    /// ordinary statement semantics. Preserve legacy arrow-type comma/end
    /// tail-expression behavior as a distinct, compatible body family.
    fn parse_callable_body(
        &mut self, arrow_type: bool, colon_type: bool,
        return_first: bool, ret: Type,
    ) -> R<Vec<Stmt>> {
        // A literal begin keyword unambiguously selects statement/end for
        // both name-first and return-first callable declarations.
        if self.eat_word("begin") {
            return self.parse_explicit_end_body_with_empty(true);
        }
        if return_first {
            if *self.peek() == Tok::LBrace {
                return self.parse_block();
            }
            // Return-first T <- name(params) statement; ... end is explicit
            // statement syntax, never an Erlang implicit-tail return.
            return self.parse_explicit_end_body_with_empty(true);
        }
        if arrow_type {
            if *self.peek() == Tok::LBrace {
                return self.parse_block();
            }
            // Keep existing implicit-return comma/end bodies compatible.
            // A semicolon/end body is an explicit-return sequence. Try it in
            // an isolated parser snapshot: failed trials must not leak token
            // positions, symbol interning or nesting-budget state.
            let explicit_comma = self.eat(&Tok::ColonColon);
            if explicit_comma && *self.peek() == Tok::LBrace {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "'::' requires a comma/end body, not a brace block"));
            }
            // The pinned website also uses '::' as an optional header
            // separator before explicit semicolon/return statements. Until
            // the versioned header migration (#185), preserve both spellings
            // without relaxing the checked return contract.
            let mut trial = self.clone();
            if let Ok(body) = trial.parse_explicit_end_body() {
                // A lone final expression still means a comma/end *implicit*
                // tail return. Never reinterpret it as a statement/end body:
                // doing so changes the type of existing class mtd methods.
                // The current compatibility profile admits explicit-return
                // bodies only when a top-level terminal is present. Fully
                // branch-terminal explicit bodies await the versioned grammar.
                if body.iter().any(|stmt| matches!(stmt, Stmt::Return(..) | Stmt::Throw(..))) {
                    *self = trial;
                    return Ok(body);
                }
            }
            return self.parse_erlang_body(ret);
        }
        if colon_type && self.eat(&Tok::Arrow) {
            // : T -> { statements } keeps the existing explicit-return semantics.
            // : T -> expression; is a single expression body with a checked
            // implicit return, not an implicit return from a brace block.
            if *self.peek() == Tok::LBrace {
                return self.parse_block();
            }
            let pos = self.pos();
            let value = self.parse_expr()?;
            self.expect(Tok::Semi, "';' after an inline callable expression body")?;
            return Ok(vec![Stmt::Return(Some(value), pos)]);
        }
        self.parse_block()
    }

    /// Explicit statement/end bodies use ordinary semicolon terminators
    /// and do NOT infer a return from the last expression. Nested if/fi and
    /// match/end consume their own delimiters before this outer 'end'.
    /// A callable's return and exhaustiveness obligations remain checked by
    /// the normal typed frontend, not guessed by the parser.
    fn parse_explicit_end_body(&mut self) -> R<Vec<Stmt>> {
        self.parse_explicit_end_body_with_empty(false)
    }

    fn parse_explicit_end_body_with_empty(&mut self, allow_empty: bool) -> R<Vec<Stmt>> {
        if self.in_generator {
            return Err(unsupported(self.pos(), "explicit/end generator bodies"));
        }
        self.enter()?;
        let previous = self.erlang_body;
        self.erlang_body = false;
        let parsed = (|| -> R<Vec<Stmt>> {
            let mut body = Vec::new();
            if self.is_word("end") && !allow_empty {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "explicit/end callable bodies require a statement"));
            }
            while !self.is_word("end") {
                if *self.peek() == Tok::Eof {
                    return Err(self.expected("'end'"));
                }
                if *self.peek() == Tok::Comma {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "explicit/end callable bodies cannot contain comma-separated items"));
                }
                let start = self.i;
                self.parse_stmt_into(&mut body)?;
                if self.i == start {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "explicit/end body statement did not consume source"));
                }
            }
            self.expect_word("end")?;
            Ok(body)
        })();
        self.erlang_body = previous;
        self.leave();
        parsed
    }

    /// In an Erlang-style sequence the last expression is an implicit return
    /// for a value-typed callable. All earlier items require commas; the
    /// nested statement grammar is kept independent by parse_block/until.
    fn parse_erlang_body(&mut self, ret: Type) -> R<Vec<Stmt>> {
        if self.in_generator {
            return Err(unsupported(self.pos(), "Erlang-style generator bodies"));
        }
        self.enter()?;
        let previous = self.erlang_body;
        self.erlang_body = true;
        let parsed = (|| -> R<Vec<Stmt>> {
            let mut out: Vec<Stmt> = Vec::new();
            if self.is_word("end") {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "Erlang-style callable bodies require at least one item"));
            }
            while !self.is_word("end") {
                if *self.peek() == Tok::Eof {
                    return Err(self.expected("'end'"));
                }
                if *self.peek() == Tok::Comma {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "empty item in Erlang-style callable body"));
                }
                let start = self.i;
                let stmt = self.parse_stmt()?;
                if self.i == start {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "callable body did not consume a statement"));
                }
                // Ordinary statements consume the comma in terminator().
                // Compound statements like if/fi leave the comma for us.
                let consumed_comma = self.i > 0 && self.toks[self.i - 1].tok == Tok::Comma;
                if !consumed_comma && !self.is_word("end") {
                    self.expect(Tok::Comma, "',' between Erlang-style body items")?;
                }
                if self.is_word("end") &&
                    (consumed_comma || (self.i > 0 && self.toks[self.i - 1].tok == Tok::Comma)) {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "trailing comma in Erlang-style callable body"));
                }
                out.push(stmt);
            }
            self.expect_word("end")?;
            if ret != Type::Void {
                if let Some(last) = out.last_mut() {
                    if let Stmt::Expr(expr) = last {
                        let pos = expr.pos;
                        *last = Stmt::Return(Some(expr.clone()), pos);
                    }
                }
            }
            Ok(out)
        })();
        self.erlang_body = previous;
        self.leave();
        parsed
    }

    fn parse_block(&mut self) -> R<Vec<Stmt>> {
        self.expect(Tok::LBrace, "'{'")?;
        self.enter()?;
        let previous = self.erlang_body;
        self.erlang_body = false;
        let previous_arm = std::mem::replace(&mut self.keyword_if_arm, false);
        let parsed = (|| -> R<Vec<Stmt>> {
            let mut out = Vec::new();
            while *self.peek() != Tok::RBrace {
                if *self.peek() == Tok::Eof {
                    return Err(self.expected("'}'"));
                }
                self.parse_stmt_into(&mut out)?;
            }
            self.advance();
            Ok(out)
        })();
        self.erlang_body = previous;
        self.keyword_if_arm = previous_arm;
        self.leave();
        parsed
    }

    fn parse_stmts_until(&mut self, stops: &[&str]) -> R<Vec<Stmt>> {
        self.enter()?;
        let previous = self.erlang_body;
        self.erlang_body = false;
        let previous_arm = std::mem::replace(&mut self.keyword_if_arm, stops.contains(&"fi"));
        let parsed = (|| -> R<Vec<Stmt>> {
            let mut out = Vec::new();
            loop {
                if let Some(w) = self.word_at(0) {
                    if stops.contains(&w) {
                        break;
                    }
                }
                if *self.peek() == Tok::Eof {
                    let want: Vec<String> = stops.iter().map(|s| format!("'{s}'")).collect();
                    return Err(self.expected(&want.join(" or ")));
                }
                if *self.peek() == Tok::RBrace {
                    return Err(self.expected(&format!("'{}'", stops.last().unwrap())));
                }
                self.parse_stmt_into(&mut out)?;
            }
            Ok(out)
        })();
        self.erlang_body = previous;
        self.keyword_if_arm = previous_arm;
        self.leave();
        parsed
    }

    fn parse_loop_body(&mut self) -> R<Vec<Stmt>> {
        if *self.peek() == Tok::LBrace {
            self.parse_block()
        } else if self.eat_word("do") {
            let body = self.parse_stmts_until(&["done"])?;
            self.expect_word("done")?;
            Ok(body)
        } else {
            Err(self.expected("'do' or '{'"))
        }
    }

    /// Java `Parser.consumeStatementTerminator`: a `;`, a safe statement
    /// boundary (`}` `fi` `end` `else` `elseif` `done` or end of input), or an
    /// implicit newline terminator (the next token starts on a later line).
    fn terminator(&mut self) -> R<()> {
        if self.erlang_body {
            if self.eat(&Tok::Comma) || self.is_word("end") {
                return Ok(());
            }
            // An unterminated comma/end callable must report the missing
            // block delimiter, not a misleading separator error at EOF.
            if *self.peek() == Tok::Eof {
                return Err(self.expected("'end'"));
            }
            return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                "Erlang-style callable body items require ',' or 'end', not ';' or newline"));
        }
        if self.eat(&Tok::Semi) {
            return Ok(());
        }
        let boundary = matches!(self.peek(), Tok::RBrace | Tok::Eof)
            || matches!(
                self.word_at(0),
                Some("fi" | "end" | "done" | "elif" | "elseif" | "else" | "catch" | "finally")
            );
        let newline = self.i > 0 && *self.peek() != Tok::Eof && self.toks[self.i - 1].pos.line < self.pos().line;
        if boundary || newline {
            Ok(())
        } else {
            Err(self.expected("';'"))
        }
    }

    fn parse_stmt(&mut self) -> R<Stmt> {
        let pos = self.pos();
        // The lexer retains single-character carets and questions for XOR
        // and postfix propagation. Only a contiguous statement marker is
        // coalesced here, including the six-character long spelling.
        let short = *self.peek() == Tok::Caret && self.joined_at(0);
        let long = self.is_word("return") && self.toks.get(self.i + 1)
            .is_some_and(|next| next.pos.line == pos.line
                && pos.col.checked_add(6) == Some(next.pos.col));
        if (short || long) && *self.peek_at(1) == Tok::Question {
            self.advance();
            let explicit = *self.peek_at(1) == Tok::Assign && self.joined_at(0);
            self.advance();
            if explicit { self.advance(); }
            return self.parse_conditional_return(pos, explicit);
        }
        if *self.peek() == Tok::At
            || (matches!(self.word_at(0), Some("int" | "bool" | "string" | "String"))
                && *self.peek_at(1) == Tok::At)
        {
            let stmt = self.parse_binding()?;
            self.terminator()?;
            return Ok(stmt);
        }
        if *self.peek() == Tok::LBrace || *self.peek() == Tok::LBracket {
            return Err(unsupported(pos, "destructuring"));
        }
        // Contiguous yield* is a dedicated token, not multiplication.
        if *self.peek() == Tok::YieldStar {
            if !self.in_generator {
                return Err(Diagnostic::new(pos, "E_YIELD",
                    "'yield*' is only valid inside a 'fnc *gen' generator"));
            }
            self.advance();
            let source = self.parse_expr()?;
            self.terminator()?;
            return Ok(Stmt::YieldFrom(source, pos));
        }
        let word = if *self.peek() == Tok::Caret && *self.peek_at(1) != Tok::Caret {
            Some("return".to_owned())
        } else { self.word_at(0).map(str::to_owned) };
        match word.as_deref() {
            // A directly awaited, sole-default void block has no pending
            // registration or externally observable Future. This closed
            // completion-only lane preserves ordinary checked effects and
            // cannot transfer control to the initiating callable.
            Some("await") if self.in_suspending && self.word_at(1) == Some("select")
                && *self.peek_at(2) == Tok::Lt && self.word_at(3) == Some("void") => {
                self.advance();
                self.advance();
                self.expect(Tok::Lt, "'<' after select")?;
                self.expect_word("void")?;
                self.expect(Tok::Gt, "'>' after void")?;
                let braced = self.eat(&Tok::LBrace);
                if !braced { self.expect_word("over")?; }
                self.expect_word("default")?;
                self.expect(Tok::Colon, "':' after default")?;
                self.expect(Tok::Arrow, "'->' before default body")?;
                let arm_start = self.i;
                let body = self.parse_block()?;
                // Check original tokens before the closed-expression walk:
                // a nested immediate select can already have been erased to
                // a literal by its own parser lane. Do not mistake that for
                // a source arm with no nested suspension/effect.
                if self.toks[arm_start..self.i].iter().any(|t|
                    matches!(&t.tok, Tok::Ident(name) if name == "await" || name == "select" || name == "task")) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "closed ready select does not admit nested selection or suspension"));
                }
                fn closed(e: &Expr, depth: usize) -> bool {
                    if depth > 64 { return false; }
                    match &e.kind {
                        ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Str(_) => true,
                        ExprKind::Unary(_, a) => closed(a, depth + 1),
                        ExprKind::Binary(_, a, b) => closed(a, depth + 1) && closed(b, depth + 1),
                        _ => false,
                    }
                }
                for stmt in &body {
                    let Stmt::Expr(e) = stmt else {
                        return Err(unsupported(pos, "ready void select requires closed effect statements, no control transfer"));
                    };
                    let admitted = match &e.kind {
                        ExprKind::Call(name, args) if matches!(name.as_str(), "stdio.print" | "stdio.println") =>
                            args.iter().all(|arg| closed(arg, 0)),
                        _ => closed(e, 0),
                    };
                    if !admitted {
                        return Err(unsupported(e.pos, "ready void select requires closed scalar or stdio effects"));
                    }
                }
                if braced { self.expect(Tok::RBrace, "'}' after sole default arm")?; }
                else { self.expect_word("end")?; }
                self.terminator()?;
                Ok(Stmt::Block(body))
            }
            Some("using") if self.word_at(1) == Some("telemetry")
                && self.peek_at(2) == &Tok::Dot && self.word_at(3) == Some("span") =>
                self.parse_telemetry_scope(pos),
            Some("set") if !self.implicit_local_loan_profile && !self.state_method && self.explicit_scalar_set_at(0) => {
                let mut staged = Vec::new();
                let _ = self.stage_scalar_set(&mut staged)?;
                self.terminator()?;
                Ok(Stmt::Block(staged))
            }
            Some("handle_state") if self.state_method && *self.peek_at(1) == Tok::LParen =>
                self.parse_state_critical_stmt(),
            // Narrow contextual literal scalar update. Do not consume calls
            // named set or introduce implicit object ownership transfer.
            Some("set") if self.implicit_local_loan_profile
                && matches!(self.peek_at(1), Tok::Ident(_))
                && *self.peek_at(2) == Tok::Assign => {
                self.advance();
                let (name, _) = self.ident("a scalar local name")?;
                self.expect(Tok::Assign, "'='")?;
                let value = self.parse_expr()?;
                self.terminator()?;
                // The closed profile must validate scalar-only assignments
                // before ordinary type checking and emission.
                Ok(Stmt::Assign { name, value, pos })
            }
            Some("set") if matches!(self.peek_at(1), Tok::Ident(_))
                && *self.peek_at(2) == Tok::LeftArrow => {
                self.advance();
                let (name, _) = self.ident("a local variable name")?;
                self.expect(Tok::LeftArrow, "'<-'")?;
                let value = self.parse_expr()?;
                // Preserve the established literal path; nonliteral arrows
                // carry the existing typed binding-transfer gate into the
                // checker. It only admits intrinsic int/bool results, not
                // aggregate or affine ownership transfer.
                let value = if matches!(&value.kind, ExprKind::Int(Some(_))) {
                    value
                } else {
                    let rhs_pos = value.pos;
                    Expr { kind: ExprKind::Ownership(OwnershipOp::BindingTransfer,
                        false, Box::new(value)), pos: rhs_pos }
                };
                self.terminator()?;
                // Existing checker owns mutability, exact type and scope.
                Ok(Stmt::Assign { name, value, pos })
            }
            Some("val" | "const" | "let") => {
                let s = self.parse_binding()?;
                self.terminator()?;
                Ok(s)
            }
            // Java Parser.looksLikePrimitiveTypeFirstImmutableBinding: exactly
            // `int|bool|string|String name = expr` is an immutable binding.
            Some("int" | "bool" | "string" | "String")
                if matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Assign =>
            {
                let ty = self.parse_type()?;
                let (name, _) = self.ident("a variable name")?;
                self.advance();
                let init = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Bind {
                    kind: BindKind::Const,
                    name,
                    ty: Some(ty),
                    init,
                    pos,
                })
            }
            Some(_) if self.is_type_word(0) && matches!(self.peek_at(1), Tok::Ident(_)) => Err(Diagnostic::new(
                pos,
                "E_SYNTAX",
                "a local binding starts with 'val', 'const' or 'let' (for example 'val x: int = 1;'); only int, bool and string have the immutable 'T name = e' form",
            )),
            Some("yield") => {
                if !self.in_generator {
                    return Err(Diagnostic::new(pos, "E_YIELD",
                        "'yield' is only valid inside a 'fnc *gen' generator"));
                }
                self.advance();
                // A separated 'yield *' is never the delegation token 'yield*'.
                // Reject it as malformed generator syntax before the unary
                // pointer gate can reinterpret '*' as a dereference.
                if *self.peek() == Tok::Star {
                    return Err(Diagnostic::new(pos, "E_SYNTAX",
                        "yield* delegation requires a contiguous token"));
                }
                let value = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Yield(value, pos))
            }
            Some("return") => {
                self.advance();
                if self.is_word("match") {
                    // Return-position match is a value. Generators cannot
                    // return values, including an exhaustive match.
                    if self.in_generator {
                        return Err(Diagnostic::new(pos, "E_RETURN",
                            "generator cannot return a match value"));
                    }
                    return self.parse_return_match(pos);
                }
                let at_end = matches!(self.peek(), Tok::Semi | Tok::RBrace | Tok::Comma)
                    || matches!(self.word_at(0), Some("fi" | "end" | "done" | "elif" | "elseif" | "else"));
                let value = if at_end { None } else { Some(self.parse_bare_root(false)?) };
                if self.in_generator && value.is_some() {
                    return Err(Diagnostic::new(pos, "E_RETURN",
                        "generators may terminate with 'return;' but cannot return a value"));
                }
                self.terminator()?;
                Ok(Stmt::Return(value, pos))
            }
            Some("throw") => {
                self.advance();
                // Only the typed Error constructor is admitted by the
                // checker. A raw string is never silently throwable.
                let error = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Throw(error, pos))
            }
            Some("raise") => {
                self.advance();
                let error = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Raise(error, pos))
            }
            Some("try") => self.parse_try(pos),
            Some("defer") => self.parse_defer(pos),
            Some("recover") => self.parse_recover(pos),
            Some("if") => self.parse_if(),
            Some("guard") => self.parse_guard(),
            Some("while") => {
                self.advance();
                let cond = self.parse_cond_head()?;
                self.eat(&Tok::Semi);
                let body = self.parse_loop_body()?;
                Ok(Stmt::While { cond, body, pos })
            }
            Some("loop") => {
                self.advance();
                let body = self.parse_loop_body()?;
                Ok(Stmt::Loop { body, pos })
            }
            Some("for") => self.parse_for(),
            Some("block") => {
                self.advance();
                Ok(Stmt::Block(self.parse_block()?))
            }
            Some("break") => {
                self.advance();
                self.terminator()?;
                Ok(Stmt::Break(pos))
            }
            Some("continue") => {
                self.advance();
                self.terminator()?;
                Ok(Stmt::Continue(pos))
            }
            Some("match") => self.parse_match(false),
            // `do task { }` is a detached atto.task.v1 task inside a susp callable.
            Some("do") if self.in_suspending && self.word_at(1) == Some("task") && *self.peek_at(2) == Tok::LBrace => {
                self.advance();
                self.advance();
                let body = self.parse_block()?;
                self.eat(&Tok::Semi);
                Ok(Stmt::Expr(Expr { kind: ExprKind::Task { body, detached: true }, pos }))
            }
            Some("do") if self.word_at(1) == Some("task")
                || (self.word_at(1) == Some("sync") && self.word_at(2) == Some("task")) => {
                Err(unsupported(pos, "supervised task statements"))
            }
            Some("do") if self.word_at(1) == Some("match") => {
                self.advance();
                self.parse_match(true)
            }
            // The future maybe/?=/else syntax is a value-match scope, not
            // ordinary exception handling. Reject it explicitly even when
            // nested in a newly admitted keyword try; it needs its own typed
            // failure/cleanup CFG rather than falling through to an identifier.
            Some("do") if self.word_at(1) == Some("maybe") => {
                Err(unsupported(pos, "'do maybe' value matching"))
            }
            // A bare select statement discards the produced Future. Do not
            // let this fall through to the generic unsupported-expression path.
            Some("select") => Err(Diagnostic::new(pos, "E_SELECT_UNUSED",
                "unused select Future; bind it, explicitly await it, or use supervised do select")),
            Some("do") if self.word_at(1) == Some("select") => {
                Err(unsupported(pos, "supervised detached 'do select' (legacy lexical block retired)"))
            }
            Some("do") if self.word_at(1) == Some("nb") && (self.word_at(2) == Some("select")
                || (*self.peek_at(2) == Tok::Minus && self.word_at(3) == Some("select"))) => {
                Err(Diagnostic::new(pos, "E_SELECT_RETIRED", "'do nb select' is retired; use 'do select'"))
            }
            Some("nb") if self.word_at(1) == Some("select")
                || (*self.peek_at(1) == Tok::Minus && self.word_at(2) == Some("select")) => {
                Err(Diagnostic::new(pos, "E_SELECT_RETIRED", "'nb select' is retired; use 'select' or 'await select'"))
            }
            Some("do") if matches!(self.word_at(1), Some("switch" | "nb")) => {
                Err(unsupported(pos, &format!("'do {}'", self.word_at(1).unwrap())))
            }
            // Narrow, executable Writable<string/int/bool/float> builtin.
            // Use the existing typed stdio.print lowering, not a new host
            // import or unchecked operator overload. The << token pair
            // must be contiguous to avoid interpreting '< <' as I/O.
            Some("stdio")
                if *self.peek_at(1) == Tok::Dot
                    && self.word_at(2) == Some("out")
                    && *self.peek_at(3) == Tok::Lt
                    && *self.peek_at(4) == Tok::Lt
                    && {
                        let a = self.toks[self.i + 3].pos;
                        let b = self.toks[self.i + 4].pos;
                        a.line == b.line && a.col.checked_add(1) == Some(b.col)
                    } =>
            {
                for _ in 0..5 { self.advance(); }
                let value = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Expr(Expr {
                    kind: ExprKind::Call("stdio.print".to_owned(), vec![value]),
                    pos,
                }))
            }
            // Parentheses around a qualified handle do not change its
            // identity or I/O capability. This mirrors the preflight's
            // conservative (stdio.out) path recognition, without admitting
            // arbitrary computed receivers or dynamic dispatch.
            _ if *self.peek() == Tok::LParen
                && self.word_at(1) == Some("stdio")
                && *self.peek_at(2) == Tok::Dot
                && self.word_at(3) == Some("out")
                && *self.peek_at(4) == Tok::RParen
                && *self.peek_at(5) == Tok::Lt
                && *self.peek_at(6) == Tok::Lt
                && {
                    let a = self.toks[self.i + 5].pos;
                    let b = self.toks[self.i + 6].pos;
                    a.line == b.line && a.col.checked_add(1) == Some(b.col)
                } =>
            {
                for _ in 0..7 { self.advance(); }
                let value = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Expr(Expr {
                    kind: ExprKind::Call("stdio.print".to_owned(), vec![value]),
                    pos,
                }))
            }
            // Explicit spelling is retained alongside the shorthand.
            // Other writech/readch targets must not be mistaken for stdout.
            Some("writech") if self.word_at(1) == Some("stdio")
                && *self.peek_at(2) == Tok::Dot
                && self.word_at(3) == Some("out")
                && *self.peek_at(4) == Tok::Comma =>
            {
                for _ in 0..5 { self.advance(); }
                let value = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Expr(Expr {
                    kind: ExprKind::Call("stdio.print".to_owned(), vec![value]),
                    pos,
                }))
            }
            Some("trap") => {
                // Caller-side trap also works in expression-statement position.
                let e = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Expr(e))
            }
            Some("await") if self.in_suspending => {
                let e = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Expr(e))
            }
            Some(w) if UNSUPPORTED_STMT.contains(&w) => Err(unsupported(pos, &format!("'{w}'"))),
            Some("fnc" | "routine") => Err(unsupported(pos, "nested functions")),
            _ => {
                // Integer-only compound bitwise assignment. Require a simple
                // mutable local so the target is evaluated exactly once.
                if let Tok::Ident(name) = self.peek().clone() {
                    let candidate = if *self.peek_at(1) == Tok::Amp
                        && *self.peek_at(2) == Tok::Assign && self.joined_at(1) {
                        Some((BinOp::BitAnd, 2))
                    } else if *self.peek_at(1) == Tok::Pipe
                        && *self.peek_at(2) == Tok::Assign && self.joined_at(1) {
                        Some((BinOp::BitOr, 2))
                    } else if *self.peek_at(1) == Tok::Caret && *self.peek_at(2) == Tok::Caret
                        && *self.peek_at(3) == Tok::Assign && self.joined_at(1) && self.joined_at(2) {
                        Some((BinOp::BitXor, 3))
                    } else if self.triple_at(1, &Tok::Lt) && *self.peek_at(4) == Tok::Assign
                        && self.joined_at(3) {
                        Some((BinOp::Shl, 4))
                    } else if self.triple_at(1, &Tok::Gt) && *self.peek_at(4) == Tok::Assign
                        && self.joined_at(3) {
                        Some((BinOp::LShr, 4))
                    } else if self.word_at(1) == Some("ashr") && *self.peek_at(2) == Tok::Assign {
                        Some((BinOp::AShr, 2))
                    } else { None };
                    if let Some((op, count)) = candidate {
                        let at = self.toks[self.i + 1].pos;
                        self.advance(); // lhs
                        for _ in 0..count { self.advance(); }
                        let value = self.parse_expr()?;
                        self.terminator()?;
                        return Ok(Stmt::Assign {
                            name: name.clone(),
                            value: Expr {
                                kind: ExprKind::Binary(op,
                                    Box::new(Expr { kind: ExprKind::Var(name), pos }),
                                    Box::new(value)),
                                pos: at,
                            },
                            pos,
                        });
                    }
                }
                let e = self.parse_bare_root(false)?;
                // Compound addition uses the existing checked binary addition.
                // Restrict it to locals: field/index targets need once-only lvalue lowering.
                if *self.peek() == Tok::PlusAssign {
                    let at = self.pos();
                    self.advance();
                    let value = self.parse_expr()?;
                    self.terminator()?;
                    return match e.kind {
                        ExprKind::Var(name) => Ok(Stmt::Assign {
                            name: name.clone(),
                            value: Expr {
                                kind: ExprKind::Binary(BinOp::Add, Box::new(Expr {
                                    kind: ExprKind::Var(name), pos,
                                }), Box::new(value)),
                                pos: at,
                            },
                            pos,
                        }),
                        _ => Err(Diagnostic::new(at, "E_ASSIGN_TARGET",
                            "compound '+=' currently requires a mutable local variable")),
                    };
                }
                if *self.peek() == Tok::Assign {
                    let at = self.pos();
                    self.advance();
                    let value_of = |p: &mut Self| -> R<Expr> {
                        let value = p.parse_expr()?;
                        if *p.peek() == Tok::Assign {
                            return Err(unsupported(p.pos(), "chained assignment"));
                        }
                        p.terminator()?;
                        Ok(value)
                    };
                    return match e.kind {
                        ExprKind::Var(name) => {
                            let value = value_of(self)?;
                            Ok(Stmt::Assign { name, value, pos })
                        }
                        ExprKind::Member(target, field) => {
                            let value = value_of(self)?;
                            Ok(Stmt::FieldAssign {
                                target: *target,
                                field,
                                value,
                                pos,
                            })
                        }
                        _ => Err(Diagnostic::new(
                            at,
                            "E_ASSIGN_TARGET",
                            "only a local variable or a 'self' field can be assigned",
                        )),
                    };
                }
                if matches!(self.peek(), Tok::PlusPlus | Tok::MinusMinus) {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_UNSUPPORTED",
                        "'++' and '--' exist only in a for update clause",
                    ));
                }
                self.terminator()?;
                Ok(Stmt::Expr(e))
            }
        }
    }


    /// The Java/LLVM compound-keyword contract requires exactly adjacent
    /// ASCII critical-read / critical-write, not spaced subtraction tokens.
    /// The lexer intentionally keeps '-' separate for arithmetic; this
    /// contextual check preserves the original byte columns and diagnostics.
    fn parse_state_critical_mode(&mut self, read_only: bool) -> R<bool> {
        let keyword_pos = self.pos();
        self.expect_word("critical")?;
        if self.peek() != &Tok::Minus {
            if read_only {
                return Err(Diagnostic::new(keyword_pos, "E_SYNTAX",
                    "critical-read must use one contiguous compound keyword"));
            }
            return Ok(true); // bare critical is the exclusive write alias
        }
        let minus_pos = self.pos();
        if minus_pos.line != keyword_pos.line ||
            minus_pos.col != keyword_pos.col + 8 {
            return Err(Diagnostic::new(minus_pos, "E_SYNTAX",
                "critical-read / critical-write must not contain whitespace around '-'"));
        }
        self.advance();
        let suffix_pos = self.pos();
        if suffix_pos.line != minus_pos.line ||
            suffix_pos.col != minus_pos.col + 1 {
            return Err(Diagnostic::new(suffix_pos, "E_SYNTAX",
                "critical-read / critical-write must not contain whitespace around '-'"));
        }
        if self.eat_word("read") {
            return Ok(false);
        }
        if self.eat_word("write") && !read_only {
            return Ok(true);
        }
        Err(Diagnostic::new(suffix_pos, "E_SYNTAX",
            "expected a contiguous critical-read or critical-write state mode"))
    }

    // Restore only the existing compiler-owned synchronous telemetry scope.
    // Other using expressions continue through the unsupported-statement gate.
    fn parse_telemetry_scope(&mut self, pos: Pos) -> R<Stmt> {
        for _ in 0..4 { self.advance(); }
        self.expect(Tok::LParen, "'('")?;
        let Tok::Str(operation) = self.peek().clone() else {
            return Err(Diagnostic::new(self.pos(), "E_TELEMETRY_NAME",
                "telemetry.span requires a literal operation name"));
        };
        if operation.is_empty() || operation.len() > 256 ||
            operation.chars().any(char::is_control)
        {
            return Err(Diagnostic::new(self.pos(), "E_TELEMETRY_NAME",
                "telemetry.span requires 1..256 UTF-8 bytes without control characters"));
        }
        self.advance();
        self.expect(Tok::RParen, "')'")?;
        self.expect_word("as")?;
        let (alias, alias_pos) = self.ident("a span alias")?;
        if alias == "_" {
            return Err(Diagnostic::new(alias_pos, "E_TELEMETRY_ALIAS",
                "telemetry.span requires a named alias"));
        }
        let body = self.parse_block()?;
        Ok(Stmt::UsingTelemetry { operation, alias, body, pos })
    }

    /// A lexical, non-suspending state loan. Syntactic admission is deliberately
    /// narrower than arbitrary closures: mutation only, pure scalar RHS, no
    /// early return, IO, allocations, calls, loops or nested state access.
    fn parse_state_critical_stmt(&mut self) -> R<Stmt> {
        let pos = self.pos();
        if self.state_binder.is_some() {
            return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                "nested critical scopes cannot mint a second state loan"));
        }
        self.expect_word("handle_state")?;
        self.expect(Tok::LParen, "'('")?;
        let write = self.parse_state_critical_mode(false)?;
        // A read-only block cannot become StateWrite: that AST always
        // requests an exclusive write ticket from the trusted Worker host.
        // Reads are accepted only as nonescaping by-value s.field projections.
        if !write {
            return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                "critical-read is by-value s.field only; block scopes cannot request a write lease"));
        }
        self.expect(Tok::Pipe, "'|' before lease binder")?;
        let (binder, _) = self.ident("state lease binder")?;
        if binder != "s" { return Err(Diagnostic::new(pos, "E_STATE_BORROW",
            "this browser profile uses the binder s")); }
        self.expect(Tok::Pipe, "'|' after lease binder")?;
        self.expect(Tok::Arrow, "'->' after lease binder")?;
        self.state_binder = Some(binder);
        let result = self.parse_block();
        self.state_binder = None;
        let body = result?;
        for stmt in &body {
            match stmt {
                Stmt::FieldAssign { target, value, .. }
                    if write && matches!(target.kind, ExprKind::SelfRef)
                        && Self::pure_state_value(value) => {}
                _ => return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                    "critical block permits only pure state assignments (no calls, return, await or escapes)")),
            }
        }
        self.expect(Tok::RParen, "')' after critical scope")?;
        self.terminator()?;
        Ok(Stmt::StateWrite { body, pos })
    }

    fn pure_state_value(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => true,
            ExprKind::Var(name) => name != "s",
            ExprKind::Member(base, _) => matches!(base.kind, ExprKind::SelfRef),
            ExprKind::Unary(_, v) => Self::pure_state_value(v),
            ExprKind::Binary(_, a, b) => Self::pure_state_value(a) && Self::pure_state_value(b),
            _ => false,
        }
    }

    /// A single by-value immutable state projection, not a reference loan.
    fn parse_state_critical_read(&mut self) -> R<ExprKind> {
        if self.state_binder.is_some() {
            return Err(Diagnostic::new(self.pos(), "E_STATE_BORROW",
                "critical-read cannot nest inside an active critical state write"));
        }
        self.expect_word("handle_state")?;
        self.expect(Tok::LParen, "'('")?;
        if self.parse_state_critical_mode(true)? {
            return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                "critical-read must be immutable"));
        }
        self.expect(Tok::Pipe, "'|' before lease binder")?;
        let (binder, _) = self.ident("state lease binder")?;
        if binder != "s" { return Err(Diagnostic::new(self.pos(), "E_STATE_BORROW",
            "this browser profile uses the binder s")); }
        self.expect(Tok::Pipe, "'|' after lease binder")?;
        self.expect(Tok::Arrow, "'->' after lease binder")?;
        let (projector, pos) = self.ident("s.field state projection")?;
        if projector != "s" { return Err(Diagnostic::new(pos, "E_STATE_BORROW",
            "critical-read requires s.field")); }
        self.expect(Tok::Dot, "'.' in s.field")?;
        let (field, _) = self.ident("state field")?;
        self.expect(Tok::RParen, "')' after critical-read")?;
        Ok(ExprKind::StateRead(field))
    }

    /// grammar.ebnf `binding_decl`: `("val"|"const"|"let") (IDENT ":" type_ref | [type_ref] IDENT) "=" expression`.
    fn parse_binding(&mut self) -> R<Stmt> {
        let (kind, name, ty, pos, explicit_mut) = self.parse_binding_head()?;
        let init = self.parse_bare_root(false)?;
        Ok(self.finish_binding(kind, name, ty, init, pos, explicit_mut))
    }

    fn parse_binding_head(&mut self) -> R<(BindKind, String, Option<Type>, Pos, bool)> {
        let pos = self.pos();
        let prefix_ty = if matches!(self.word_at(0), Some("int" | "bool" | "string" | "String"))
            && *self.peek_at(1) == Tok::At
        {
            Some(self.parse_type()?)
        } else { None };
        let mut kind = if self.eat_word("val") {
            BindKind::Val
        } else if self.eat_word("const") || self.eat(&Tok::At) {
            BindKind::Const
        } else if self.eat_word("let") {
            BindKind::Let
        } else {
            return Err(self.expected("'val', 'const', '@' or 'let'"));
        };
        let explicit_mut = self.is_word("mut");
        if explicit_mut {
            if kind == BindKind::Val {
                self.warnings.push(Diagnostic::new(
                    self.pos(), "redundant_mut", "'val' already implies mutable contents",
                ));
            }
            self.advance();
            // All fixed mutable spellings use the existing Val AST. This
            // does not widen the legacy checker's aggregate write authority.
            if kind == BindKind::Const { kind = BindKind::Val; }
        }
        let (name, ty) = if let Some(ty) = prefix_ty {
            let (name, _) = self.ident("a variable name")?;
            (name, Some(ty))
        } else if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
            let (name, _) = self.ident("a variable name")?;
            self.advance();
            (name, Some(self.parse_type()?))
        } else if matches!(self.peek(), Tok::Ident(_))
            && (matches!(self.peek_at(1), Tok::Ident(_))
                || (matches!(self.word_at(0), Some("Option" | "Result" | "ActorRef" | "Array" | "Future"))
                    && *self.peek_at(1) == Tok::Lt))
        {
            // Recognize generic type-first bindings without treating
            // 'Option' as a variable name and '<' as a comparison.
            let ty = self.parse_type()?;
            let (name, _) = self.ident("a variable name")?;
            (name, Some(ty))
        } else {
            let (name, _) = self.ident("a variable name")?;
            (name, None)
        };
        if self.state_method && name == "s" {
            return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                "a local named s would shadow the critical lease binder"));
        }
        if ty == Some(Type::Void) {
            return Err(Diagnostic::new(pos, "E_TYPE", "a variable cannot have type void"));
        }
        if *self.peek() != Tok::Assign {
            return Err(Diagnostic::new(
                self.pos(),
                "E_UNINITIALIZED",
                format!("binding '{name}' needs an initializer"),
            ));
        }
        self.advance();
        Ok((kind, name, ty, pos, explicit_mut))
    }

    fn finish_binding(&mut self, kind: BindKind, name: String, ty: Option<Type>,
                      init: Expr, pos: Pos, explicit_mut: bool) -> Stmt {
        if (kind == BindKind::Val || explicit_mut) && kind != BindKind::Const {
            if let Some(bindings) = self.struct_value_bindings.as_mut() { bindings.push(pos); }
        }
        Stmt::Bind { kind, name, ty, init, pos }
    }

    // Narrow staged lowering for explicit integer-local mutation. Keep existing
    // statement checking and all ownership/borrow checks on the actual write.
    // General nested mutation expressions need their own typed effectful IR.
    fn explicit_scalar_set_at(&self, n: usize) -> bool {
        self.word_at(n) == Some("set") &&
            matches!(self.peek_at(n + 1), Tok::Ident(_) | Tok::PlusPlus | Tok::MinusMinus)
    }

    fn parse_scalar_set(&mut self) -> R<(String, Option<BinOp>, Expr, bool, Pos)> {
        let pos = self.pos();
        if self.in_suspending || self.in_generator || self.state_method {
            return Err(unsupported(pos, "explicit scalar set in suspension, generator or protected state"));
        }
        self.expect_word("set")?;
        let prefix = if self.eat(&Tok::PlusPlus) {
            Some(BinOp::Add)
        } else if self.eat(&Tok::MinusMinus) {
            Some(BinOp::Sub)
        } else { None };
        let (name, _) = self.ident("a writable scalar local")?;
        let one = || Expr { kind: ExprKind::Int(Some(1)), pos };
        if let Some(op) = prefix {
            return Ok((name, Some(op), one(), false, pos));
        }
        if self.eat(&Tok::PlusPlus) {
            return Ok((name, Some(BinOp::Add), one(), true, pos));
        }
        if self.eat(&Tok::MinusMinus) {
            return Ok((name, Some(BinOp::Sub), one(), true, pos));
        }
        let op = if self.eat(&Tok::LeftArrow) || self.eat(&Tok::Assign) {
            None
        } else if self.eat(&Tok::PlusAssign) {
            Some(BinOp::Add)
        } else {
            let op = match self.peek() {
                Tok::Minus => BinOp::Sub,
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                _ => return Err(Diagnostic::new(self.pos(), "E_ASSIGN_TARGET",
                    "explicit scalar set requires a local and ++, --, <-, =, +=, -=, *= or /=")),
            };
            if *self.peek_at(1) != Tok::Assign || !self.joined_at(0) {
                return Err(self.expected("a contiguous compound assignment operator"));
            }
            self.advance();
            self.advance();
            Some(op)
        };
        // Account for the compiler-generated ascriptions and binary parent.
        self.grow(3)?;
        let result = self.parse_expr();
        self.height -= 3;
        Ok((name, op, result?, false, pos))
    }

    fn set_int(expr: Expr) -> Expr {
        let pos = expr.pos;
        Expr { kind: ExprKind::Ascribe(Box::new(expr), Type::Int, false), pos }
    }

    fn scalar_set_var(name: &str, pos: Pos) -> Expr {
        Expr { kind: ExprKind::Var(name.to_owned()), pos }
    }

    fn scalar_set_value(name: &str, op: Option<BinOp>, rhs: Expr, pos: Pos) -> Expr {
        let rhs = Self::set_int(rhs);
        match op {
            Some(op) => Expr { kind: ExprKind::Binary(op,
                Box::new(Self::set_int(Self::scalar_set_var(name, pos))), Box::new(rhs)), pos },
            None => rhs,
        }
    }

    // Only direct binding initializers and direct returns in ordinary
    // statement lists are staged here. A source-inexpressible name (the
    // lexer cannot emit '$') captures the old/new int without a second
    // load from the source destination. Lexical installation follows the
    // checked store; a same-name let initializer uses the preceding binding.
    fn stage_scalar_set(&mut self, out: &mut Vec<Stmt>) -> R<Expr> {
        let marker = self.i;
        let (name, op, rhs, postfix, pos) = self.parse_scalar_set()?;
        Ok(Self::stage_scalar_set_parts(out, name, op, rhs, postfix, pos,
            format!("{SCALAR_SET_TEMP_PREFIX}{marker}")))
    }

    fn stage_scalar_set_parts(out: &mut Vec<Stmt>, name: String, op: Option<BinOp>,
                              rhs: Expr, postfix: bool, pos: Pos, temporary: String) -> Expr {
        let (init, value) = if postfix {
            (Self::set_int(Self::scalar_set_var(&name, pos)),
             Self::scalar_set_value(&temporary, op, rhs, pos))
        } else {
            (Self::scalar_set_value(&name, op, rhs, pos),
             Self::scalar_set_var(&temporary, pos))
        };
        out.push(Stmt::Bind { kind: BindKind::Val, name: temporary.clone(),
            ty: Some(Type::Int), init, pos });
        out.push(Stmt::Assign { name, value, pos });
        Self::scalar_set_var(&temporary, pos)
    }

    // Temporary syntax marker is consumed before any AST leaves this parser
    // path. No user-spellable name or compiler call is synthesized.
    fn parse_nested_set_marker(&mut self) -> R<Expr> {
        let pos = self.pos();
        self.expect(Tok::LParen, "'('")?;
        let previous = self.nested_set_enabled;
        self.nested_set_enabled = false; // no nested mutation on an update RHS
        let parsed = self.parse_scalar_set();
        self.nested_set_enabled = previous;
        let (name, op, rhs, postfix, _) = parsed?;
        self.expect(Tok::RParen, "')' after explicit mutation")?;
        let code = match (op, postfix) {
            (None, false) => 0,
            (Some(BinOp::Add), false) => 1,
            (Some(BinOp::Sub), false) => 2,
            (Some(BinOp::Mul), false) => 3,
            (Some(BinOp::Div), false) => 4,
            (Some(BinOp::Add), true) => 5,
            (Some(BinOp::Sub), true) => 6,
            _ => return Err(unsupported(pos, "nested explicit mutation operator")),
        };
        self.nested_set_seen += 1;
        Ok(Expr { kind: ExprKind::Call(NESTED_SET_MARKER.to_owned(), vec![
            Self::scalar_set_var(&name, pos),
            Expr { kind: ExprKind::Int(Some(code)), pos }, rhs]), pos })
    }

    fn nested_set_pure_rhs(e: &Expr, depth: usize) -> bool {
        if depth >= 48 { return false; }
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Var(_) => true,
            ExprKind::Unary(UnOp::Neg | UnOp::Plus, a) =>
                Self::nested_set_pure_rhs(a, depth + 1),
            ExprKind::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, a, b) =>
                Self::nested_set_pure_rhs(a, depth + 1) && Self::nested_set_pure_rhs(b, depth + 1),
            _ => false,
        }
    }

    // Lower a closed scalar expression into ordered checked statements.
    // Capture each left operand before staging any right-operand effects.
    // Branch bodies own their staging; an untaken branch cannot write.
    // This is a bounded ANF bridge, not a general-purpose mutation IR.
    fn lower_nested_set(e: Expr, out: &mut Vec<Stmt>, anchor: usize,
                        serial: &mut usize, seen: &mut usize, depth: usize) -> R<Expr> {
        let pos = e.pos;
        if depth >= 48 || *serial >= 128 {
            return Err(unsupported(pos, "nested scalar mutation exceeds staging budget"));
        }
        *serial += 1;
        let id = *serial;
        let tmp = format!("$atto_set_operand_{anchor}_{id}");
        let value = match e.kind {
            ExprKind::Int(n) => Expr { kind: ExprKind::Int(n), pos },
            ExprKind::Bool(b) => return Ok(Expr { kind: ExprKind::Bool(b), pos }),
            ExprKind::Var(n) => return Ok(Self::scalar_set_var(&n, pos)),
            ExprKind::Call(name, mut args) if name == NESTED_SET_MARKER && args.len() == 3 => {
                let rhs = args.pop().unwrap();
                let code = args.pop().unwrap();
                let dest = args.pop().unwrap();
                let (ExprKind::Var(name), ExprKind::Int(Some(code))) = (dest.kind, code.kind)
                    else { return Err(unsupported(pos, "invalid internal mutation marker")); };
                if !Self::nested_set_pure_rhs(&rhs, 0) {
                    return Err(unsupported(pos, "nested mutation RHS requires a pure scalar expression"));
                }
                let (op, post) = match code {
                    0 => (None, false), 1 => (Some(BinOp::Add), false),
                    2 => (Some(BinOp::Sub), false), 3 => (Some(BinOp::Mul), false),
                    4 => (Some(BinOp::Div), false), 5 => (Some(BinOp::Add), true),
                    6 => (Some(BinOp::Sub), true),
                    _ => return Err(unsupported(pos, "invalid internal mutation operation")),
                };
                *seen += 1;
                return Ok(Self::stage_scalar_set_parts(out, name, op, rhs, post, pos,
                    format!("{SCALAR_SET_TEMP_PREFIX}{anchor}_{id}")));
            }
            ExprKind::Unary(op @ (UnOp::Neg | UnOp::Plus), a) => {
                // Preserve the existing literal -2^63 special case.
                let a = if matches!(a.kind, ExprKind::Int(None)) { *a } else {
                    Self::set_int(Self::lower_nested_set(*a, out, anchor, serial, seen, depth + 1)?)
                };
                Expr { kind: ExprKind::Unary(op, Box::new(a)), pos }
            }
            ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul |
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge), a, b) => {
                let left = Self::lower_nested_set(*a, out, anchor, serial, seen, depth + 1)?;
                out.push(Stmt::Bind { kind: BindKind::Val, name: tmp.clone(),
                    ty: Some(Type::Int), init: Self::set_int(left), pos });
                let right = Self::lower_nested_set(*b, out, anchor, serial, seen, depth + 1)?;
                return Ok(Expr { kind: ExprKind::Binary(op,
                    Box::new(Self::scalar_set_var(&tmp, pos)), Box::new(Self::set_int(right))), pos });
            }
            ExprKind::Ternary(c, a, b) => {
                let cond = Self::lower_nested_set(*c, out, anchor, serial, seen, depth + 1)?;
                // Only int-valued branches admitted by this bridge.
                let mut yes = Vec::new();
                let mut no = Vec::new();
                let y = Self::lower_nested_set(*a, &mut yes, anchor, serial, seen, depth + 1)?;
                let n = Self::lower_nested_set(*b, &mut no, anchor, serial, seen, depth + 1)?;
                yes.push(Stmt::Assign { name: tmp.clone(), value: Self::set_int(y), pos });
                no.push(Stmt::Assign { name: tmp.clone(), value: Self::set_int(n), pos });
                out.push(Stmt::Bind { kind: BindKind::Let, name: tmp.clone(), ty: Some(Type::Int),
                    init: Expr { kind: ExprKind::Int(Some(0)), pos }, pos });
                out.push(Stmt::If { arms: vec![(cond, yes)], otherwise: Some(no), pos });
                return Ok(Self::scalar_set_var(&tmp, pos));
            }
            _ => return Err(unsupported(pos, "nested explicit set requires a closed scalar expression")),
        };
        Ok(value)
    }

    fn parse_scalar_value_expr(&mut self, out: &mut Vec<Stmt>) -> R<Expr> {
        // Nested callable bodies parsed while reading an expression must not
        // consume or hide a marker from their outer source expression.
        if self.nested_set_enabled { return self.parse_expr(); }
        let anchor = self.i;
        let before = self.nested_set_seen;
        self.nested_set_enabled = true;
        let parsed = self.parse_bare_root(false);
        self.nested_set_enabled = false;
        let expr = parsed?;
        let expected = self.nested_set_seen - before;
        if expected == 0 { return Ok(expr); }
        let mut serial = 0;
        let mut seen = 0;
        let value = Self::lower_nested_set(expr, out, anchor, &mut serial, &mut seen, 0)?;
        if seen != expected {
            return Err(unsupported(value.pos, "unconsumed nested explicit mutation marker"));
        }
        Ok(value)
    }

    fn parse_stmt_into(&mut self, out: &mut Vec<Stmt>) -> R<()> {
        // Preserve the separate, closed implicit-loan profile's parser contract.
        if self.implicit_local_loan_profile {
            out.push(self.parse_stmt()?);
            return Ok(());
        }
        if self.nested_set_enabled {
            // Nested callable statement lists have their own marker scope.
            // Restore the outer count on every return, including errors.
            // Ordinary direct-set bindings inside these lists keep their
            // original parse path instead of inheriting an outer restriction.
            let outer_count = self.nested_set_seen;
            self.nested_set_enabled = false;
            let result = self.parse_stmt_into(out);
            self.nested_set_enabled = true;
            self.nested_set_seen = outer_count;
            return result;
        }
        if matches!(self.word_at(0), Some("val" | "const" | "let")) {
            let (kind, name, ty, pos, explicit_mut) = self.parse_binding_head()?;
            let init = if self.explicit_scalar_set_at(0) {
                self.stage_scalar_set(out)?
            } else {
                self.parse_scalar_value_expr(out)?
            };
            self.terminator()?;
            out.push(self.finish_binding(kind, name, ty, init, pos, explicit_mut));
            return Ok(());
        }
        // Preserve match returns, bare returns and generator diagnostics.
        if self.is_word("return") && (self.explicit_scalar_set_at(1) || self.toks[self.i..].iter().take_while(|t| !matches!(t.tok, Tok::Semi | Tok::RBrace)).any(|t| matches!(&t.tok, Tok::Ident(w) if w == "set"))) && !self.in_generator && self.word_at(1) != Some("match")
            && !matches!(self.peek_at(1), Tok::Semi | Tok::RBrace | Tok::Comma | Tok::Eof)
            && !matches!(self.word_at(1), Some("fi" | "end" | "done" | "elif" | "elseif" | "else"))
        {
            let pos = self.pos();
            self.advance();
            let value = if self.explicit_scalar_set_at(0) {
                self.stage_scalar_set(out)?
            } else {
                self.parse_scalar_value_expr(out)?
            };
            self.terminator()?;
            out.push(Stmt::Return(Some(value), pos));
            return Ok(());
        }
        out.push(self.parse_stmt()?);
        Ok(())
    }

    /// A guard is an else-free early-exit check. Its failure branch runs only
    /// when the predicate is false, and every path through that branch must
    /// leave the enclosing function. Lower to an ordinary typed 'if !cond'
    /// so the existing Rust/Wasm checker and emitter enforce bool typing,
    /// checked effects, lexical scoping, and exactly-once predicate evaluation.
    fn parse_guard(&mut self) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("guard")?;
        let predicate = lazy_guard_predicate(self.parse_cond_head()?);
        let failure = if *self.peek() == Tok::LBrace {
            self.parse_block()?
        } else if self.eat_word("else") {
            let failure = self.parse_stmts_until(&["end"])?;
            self.expect_word("end")?;
            failure
        } else {
            return Err(Diagnostic::new(self.pos(), "E_GUARD",
                "guard needs '{ ... }' or 'else ... end' failure branch"));
        };
        if guard_has_nonreturn_exit(&failure) || !guard_failure_exits(&failure) {
            return Err(Diagnostic::new(pos, "E_GUARD",
                "guard failure branch must explicitly return from the enclosing function on every path"));
        }
        Ok(Stmt::If {
            arms: vec![(
                Expr {
                    kind: ExprKind::Unary(UnOp::Not, Box::new(predicate)),
                    pos,
                },
                failure,
            )],
            otherwise: None,
            pos,
        })
    }

    // In a keyword arm, an elif after a completed brace belongs to
    // the brace chain only if its own condition has a braced delimiter.
    // Do not consume the enclosing keyword branch marker by speculation.
    fn braced_elif_head(&self) -> bool { self.braced_elif_head_at(1) }

    // Same lookahead for the two-token `else if` spelling.
    fn braced_elif_head_at(&self, skip: usize) -> bool {
        let mut depth = 0usize;
        for token in self.toks.iter().skip(self.i + skip) {
            match &token.tok {
                Tok::LParen | Tok::LBracket => depth += 1,
                Tok::RParen | Tok::RBracket if depth != 0 => depth -= 1,
                Tok::LBrace if depth == 0 => return true,
                Tok::Ident(w) if depth == 0 && matches!(w.as_str(), "then" | "do" | "fi" | "else" | "elif" | "elseif") => return false,
                Tok::Semi | Tok::RBrace | Tok::Eof if depth == 0 => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_if(&mut self) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("if")?;
        let cond = self.parse_cond_head()?;
        let mut arms = Vec::new();
        let mut otherwise = None;
        let braced = *self.peek() == Tok::LBrace;
        if braced {
            arms.push((cond, self.parse_block()?));
            loop {
                let braced_elif = (self.is_word("elif") || self.is_word("elseif"))
                    && (!self.keyword_if_arm || self.braced_elif_head());
                if (braced_elif && { self.advance(); true })
                    || (self.is_word("else") && self.word_at(1) == Some("if")
                        && (!self.keyword_if_arm || self.braced_elif_head_at(2)) && {
                        self.advance();
                        self.advance();
                        true
                    })
                {
                    self.grow(1)?;
                    let c = self.parse_cond_head()?;
                    arms.push((c, self.parse_block()?));
                } else if self.is_word("else") && (!self.keyword_if_arm || *self.peek_at(1) == Tok::LBrace) {
                    self.advance();
                    otherwise = Some(self.parse_block()?);
                    break;
                } else {
                    break;
                }
            }
        } else {
            self.eat(&Tok::Semi);
            if !(self.eat_word("then") || self.eat_word("do")) {
                return Err(self.expected("'then'"));
            }
            let stops = ["elif", "elseif", "else", "fi"];
            arms.push((cond, self.parse_stmts_until(&stops)?));
            loop {
                let is_elif = self.eat_word("elif")
                    || self.eat_word("elseif")
                    || (self.is_word("else") && self.word_at(1) == Some("if") && {
                        self.advance();
                        self.advance();
                        true
                    });
                if is_elif {
                    self.grow(1)?;
                    let c = self.parse_cond_head()?;
                    self.eat(&Tok::Semi);
                    if !(self.eat_word("then") || self.eat_word("do")) {
                        return Err(self.expected("'then'"));
                    }
                    arms.push((c, self.parse_stmts_until(&stops)?));
                } else if self.eat_word("else") {
                    otherwise = Some(self.parse_stmts_until(&["fi"])?);
                    break;
                } else {
                    break;
                }
            }
        }
        if braced {
            if !self.keyword_if_arm { self.eat_word("fi"); }
        } else if !self.eat_word("fi") {
            return Err(Diagnostic::new(
                self.pos(),
                if *self.peek() == Tok::Eof { "E_EOF" } else { "E_FI" },
                format!(
                    "expected 'fi' to close the if started at {}:{}, found {}",
                    pos.line,
                    pos.col,
                    describe(self.peek())
                ),
            ));
        }
        // each elif arm nests one level deeper in the lowered if/else chain
        self.height -= arms.len() as u32 - 1;
        Ok(Stmt::If { arms, otherwise, pos })
    }

    /// Java Parser.parseMatch. Canonical `match x over on P -> { } end`
    /// (or `over { on P { } }`); legacy `match [first] x [;] P -> { } end`
    /// with `else` as the catch-all. `do match` requires `over`.
    fn parse_match(&mut self, procedural: bool) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("match")?;
        if *self.peek() == Tok::Lt {
            return Err(unsupported(self.pos(), "value match ('match<T>')"));
        }
        self.eat_word("first");
        let subject = self.parse_expr()?;
        let over = self.eat_word("over");
        if !over {
            self.eat(&Tok::Semi);
        }
        let braced = over && self.eat(&Tok::LBrace);
        if procedural && !over {
            return Err(Diagnostic::new(
                self.pos(),
                "E_SYNTAX",
                "'do match' requires 'over' before its arms",
            ));
        }
        let mut arms = Vec::new();
        loop {
            let done = if braced { *self.peek() == Tok::RBrace } else { self.is_word("end") };
            if done || *self.peek() == Tok::Eof {
                break;
            }
            self.grow(1)?;
            let apos = self.pos();
            if over && !self.eat_word("on") {
                let msg = if self.is_word("else") || self.is_word("default") {
                    "match has no default/else keyword; use 'on _ -> { ... }'"
                } else {
                    "every 'match ... over' arm must start with contextual keyword 'on'"
                };
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", msg));
            }
            let pattern = if !over && self.eat_word("else") {
                Pattern::Wild
            } else {
                self.parse_pattern()?
            };
            let guard = if self.eat_word("when") { Some(self.parse_expr()?) } else { None };
            if *self.peek() == Tok::Assign && *self.peek_at(1) == Tok::Gt {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_SYNTAX",
                    "match implementations use the slim arrow '->'; '=>' is reserved for type definitions",
                ));
            }
            if !self.eat(&Tok::Arrow) && !braced {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "match arms in 'over ... end' use '->'"));
            }
            let body = self.parse_block()?;
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                pos: apos,
            });
        }
        if braced {
            self.expect(Tok::RBrace, "'}' to close braced match")?;
        } else if !self.eat_word("end") {
            return Err(Diagnostic::new(
                self.pos(),
                if *self.peek() == Tok::Eof { "E_EOF" } else { "E_SYNTAX" },
                "expected 'end' to close match",
            ));
        }
        self.height -= arms.len() as u32;
        if arms.is_empty() {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "match requires at least one arm"));
        }
        Ok(Stmt::Match { subject, arms, pos })
    }

    /// A return-position match expression:
    /// `return match value over on P -> expr, default -> expr, end`.
    ///
    /// Lowering to statement match deliberately reuses the existing
    /// once-only subject evaluation, exhaustive pattern checker, strict return
    /// typing, unreachable-arm detection and Wasm branches. It does not
    /// pretend that arbitrary expressions are value matches.
    fn parse_conditional_return(&mut self, pos: Pos, explicit: bool) -> R<Stmt> {
        if self.in_generator {
            return Err(Diagnostic::new(pos, "E_RETURN",
                "conditional value return is not allowed in a generator"));
        }
        let selectors = if explicit {
            let list = self.eat(&Tok::LBracket);
            let mut ints = Vec::new();
            let mut bools = Vec::new();
            loop {
                let at = self.pos();
                if ints.len() + bools.len() >= 64 {
                    return Err(Diagnostic::new(at, "E_SOURCE_LIMIT", "conditional return selector limit"));
                }
                if self.is_word("true") || self.is_word("false") {
                    let b = self.is_word("true");
                    self.advance();
                    if bools.contains(&b) {
                        return Err(Diagnostic::new(at, "E_MATCH", "duplicate conditional return selector"));
                    }
                    bools.push(b);
                } else {
                    let negative = self.eat(&Tok::Minus);
                    let value = match self.peek() {
                        Tok::Int(Some(v)) if negative => -(*v as i64),
                        Tok::Int(Some(v)) => *v as i64,
                        Tok::Int(None) if negative => i64::MIN,
                        Tok::Int(None) => return Err(Diagnostic::new(at, "E_INTEGER_RANGE", "conditional return selector out of range")),
                        _ => return Err(Diagnostic::new(at, "E_SYNTAX", "expected int or bool conditional return selector")),
                    };
                    self.advance();
                    if ints.contains(&value) {
                        return Err(Diagnostic::new(at, "E_MATCH", "duplicate conditional return selector"));
                    }
                    ints.push(value);
                }
                if !list || self.eat(&Tok::RBracket) { break; }
                self.expect(Tok::Comma, "',' between conditional return selectors")?;
            }
            Some((ints, bools))
        } else { None };
        if self.is_word("match") {
            return Err(unsupported(pos, "conditional return of value match requires typed value-match lowering"));
        }
        let subject = self.parse_expr()?;
        self.terminator()?;
        let binding = format!("\0conditional_return_{}", self.i);
        let value = Expr { kind: ExprKind::Var(binding.clone()), pos };
        self.grow(2)?;
        self.height -= 2;
        Ok(Stmt::Match { subject, pos, arms: vec![
            MatchArm { pattern: Pattern::Approval { binding, selectors },
                guard: None, body: vec![Stmt::Return(Some(value), pos)], pos },
            MatchArm { pattern: Pattern::Wild, guard: None, body: Vec::new(), pos },
        ] })
    }

    fn parse_return_match(&mut self, pos: Pos) -> R<Stmt> {
        self.expect_word("match")?;
        let subject = self.parse_expr()?;
        self.expect_word("over")?;
        let mut arms = Vec::new();
        while !self.is_word("end") {
            if *self.peek() == Tok::Eof {
                return Err(Diagnostic::new(self.pos(), "E_EOF", "expected 'end' to close return match"));
            }
            self.grow(1)?;
            let apos = self.pos();
            let pattern = if self.eat_word("default") {
                Pattern::Wild
            } else {
                self.expect_word("on")?;
                self.parse_pattern()?
            };
            // The guard sees a pattern binding only after that pattern
            // matches. A guarded catch-all does not prove exhaustiveness.
            // The existing match type checker enforces these properties.
            let guard = if self.eat_word("when") {
                Some(self.parse_expr()?)
            } else {
                None
            };
            self.expect(Tok::Arrow, "'->' in a return match arm")?;
            let braced = *self.peek() == Tok::LBrace;
            let body = if braced {
                let body = self.parse_block()?;
                if !guard_failure_exits(&body) {
                    return Err(Diagnostic::new(apos, "E_RETURN",
                        "braced return match arm must return or throw on every path"));
                }
                body
            } else {
                let value = self.parse_expr()?;
                vec![Stmt::Return(Some(value), apos)]
            };
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                pos: apos,
            });
            // Expression arms require comma separators. Braced arms are
            // self-delimiting, including before another 'on' or 'default'.
            // A trailing comma is permitted in either form.
            if braced {
                self.eat(&Tok::Comma);
            } else if !self.eat(&Tok::Comma) && !self.is_word("end") {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "expected ',' between return match value arms"));
            }
        }
        self.expect_word("end")?;
        self.height -= arms.len() as u32;
        if arms.is_empty() {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "return match requires at least one arm"));
        }
        self.terminator()?;
        Ok(Stmt::Match { subject, arms, pos })
    }

    /// Java Parser.parsePattern, restricted to the forms this compiler lowers.
    fn parse_pattern(&mut self) -> R<Pattern> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Int(Some(v)) => {
                self.advance();
                Ok(Pattern::Int(v as i64))
            }
            Tok::Int(None) => Err(Diagnostic::new(
                pos,
                "E_INTEGER_RANGE",
                "integer literal does not fit in a signed 64-bit int",
            )),
            Tok::Float(_) => Err(unsupported(pos, "float literal patterns")),
            Tok::Str(_) => Err(unsupported(pos, "string literal patterns")),
            // V2 rests and counted groups have a dedicated token. Reject
            // them deliberately until checked sequence AST and runtime
            // lowering exist; never reinterpret as a binding or an enum.
            Tok::Ellipsis => Err(unsupported(pos, "sequence rest/count patterns")),
            Tok::LParen => Err(unsupported(pos, "tuple patterns")),
            Tok::LBracket => Err(Diagnostic::new(
                pos,
                "E_SYNTAX",
                "list patterns are not supported; use tuples for fixed structural matching",
            )),
            Tok::Ident(w) => match w.as_str() {
                "true" | "false" => {
                    self.advance();
                    Ok(Pattern::Bool(w == "true"))
                }
                "None" => {
                    self.advance();
                    if *self.peek() == Tok::LParen {
                        return Err(Diagnostic::new(self.pos(), "E_ARITY",
                            "None is a zero-payload variant; write 'on None'"));
                    }
                    Ok(Pattern::Adt(w, None))
                }
                "Some" | "Ok" | "Err" => {
                    self.advance();
                    self.expect(Tok::LParen, "'(' after payload variant")?;
                    let (name, _) = self.ident("a payload binding name")?;
                    self.expect(Tok::RParen, "')' after payload binding")?;
                    Ok(Pattern::Adt(w, Some(name)))
                },
                "_" => {
                    self.advance();
                    Ok(Pattern::Wild)
                }
                "is" | "structural" => Err(unsupported(pos, "type patterns")),
                _ => {
                    self.advance();
                    if *self.peek() == Tok::Dot {
                        self.advance();
                        // `of` is reserved, so this check must run BEFORE
                        // ident("an enum variant") performs reserved-word
                        // validation. The v2 collection forms are not enum
                        // variants and may not create a guest artifact yet.
                        if matches!(w.as_str(), "List" | "Array" | "Tuple")
                            && self.is_word("of") && *self.peek_at(1) == Tok::LParen
                        {
                            return Err(unsupported(pos, "structural sequence patterns"));
                        }
                        let (variant, _) = self.ident("an enum variant")?;
                        if self.is_word("as") || *self.peek() == Tok::Dot {
                            return Err(unsupported(self.pos(), "variant payload patterns"));
                        }
                        return Ok(Pattern::Variant(w, variant));
                    }
                    if *self.peek() == Tok::LParen {
                        return Err(unsupported(pos, "constructor patterns"));
                    }
                    if let Tok::Ident(next) = self.peek() {
                        if next != "when" && next != "_" {
                            return Err(unsupported(pos, "typed binding patterns ('Type name')"));
                        }
                    }
                    if w.chars().next().is_some_and(|c| c.is_uppercase()) {
                        return Err(unsupported(pos, "constructor patterns"));
                    }
                    if is_reserved(&w) {
                        return Err(Diagnostic::new(pos, "E_RESERVED", format!("'{w}' is a reserved word")));
                    }
                    Ok(Pattern::Bind(w))
                }
            },
            _ => Err(Diagnostic::new(pos, "E_SYNTAX", "expected match pattern")),
        }
    }

    fn parse_for(&mut self) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("for")?;
        if matches!(self.peek(), Tok::Ident(_)) && self.word_at(1) == Some("in") {
            let (name, _) = self.ident("an iteration variable")?;
            self.expect_word("in")?;
            let source = self.parse_expr()?;
            let body = self.parse_loop_body()?;
            return Ok(Stmt::ForIn { name, source, body, pos });
        }
        let paren = self.eat(&Tok::LParen);
        if matches!(self.word_at(0), Some("const" | "let")) && self.word_at(2) == Some("of") {
            return Err(unsupported(self.pos(), "'for ... of' loops"));
        }
        let init = if *self.peek() == Tok::Semi {
            None
        } else if matches!(self.word_at(0), Some("val" | "const" | "let")) {
            Some(Box::new(self.parse_binding()?))
        } else if self.is_type_word(0) && matches!(self.peek_at(1), Tok::Ident(_)) {
            // grammar.ebnf for_init: type_ref IDENT "=" expression (immutable loop variable is useless; treat as let)
            let pos = self.pos();
            let ty = self.parse_type()?;
            let (name, _) = self.ident("a loop variable")?;
            self.expect(Tok::Assign, "'='")?;
            let init = self.parse_expr()?;
            Some(Box::new(Stmt::Bind {
                kind: BindKind::Let,
                name,
                ty: Some(ty),
                init,
                pos,
            }))
        } else {
            Some(Box::new(self.parse_simple_assign()?))
        };
        self.expect(Tok::Semi, "';'")?;
        let cond = if *self.peek() == Tok::Semi {
            None
        } else {
            Some(self.parse_cond()?)
        };
        self.expect(Tok::Semi, "';'")?;
        let update_end = if paren { Tok::RParen } else { Tok::LBrace };
        let update = if *self.peek() == update_end || (!paren && self.is_word("do")) {
            None
        } else if !self.implicit_local_loan_profile && self.explicit_scalar_set_at(0) {
            let mut staged = Vec::new();
            let _ = self.stage_scalar_set(&mut staged)?;
            Some(Box::new(Stmt::Block(staged)))
        } else {
            let upos = self.pos();
            let (name, _) = self.ident("a loop variable")?;
            if self.eat(&Tok::PlusPlus) {
                Some(Box::new(incr(name, upos, BinOp::Add)))
            } else if self.eat(&Tok::MinusMinus) {
                Some(Box::new(incr(name, upos, BinOp::Sub)))
            } else {
                self.expect(Tok::Assign, "'++', '--' or '='")?;
                let value = self.parse_expr()?;
                Some(Box::new(Stmt::Assign { name, value, pos: upos }))
            }
        };
        if paren {
            self.expect(Tok::RParen, "')'")?;
        }
        let body = self.parse_loop_body()?;
        Ok(Stmt::For {
            init,
            cond,
            update,
            body,
            pos,
        })
    }

    fn parse_simple_assign(&mut self) -> R<Stmt> {
        let pos = self.pos();
        let (name, _) = self.ident("a variable name")?;
        self.expect(Tok::Assign, "'='")?;
        let value = self.parse_expr()?;
        Ok(Stmt::Assign { name, value, pos })
    }

    // ---------------------------------------------------------- expressions

    fn parse_cond_head(&mut self) -> R<Expr> {
        let c = self.parse_cond()?;
        if *self.peek() == Tok::Assign {
            return Err(Diagnostic::new(
                self.pos(),
                "E_ASSIGN_CONDITION",
                "assignment is not allowed in a condition; use 'eq' to compare",
            ));
        }
        if self.is_word("as") {
            return Err(unsupported(self.pos(), "conditional 'as let' bindings"));
        }
        Ok(c)
    }

    /// `condition = condition_and { "|" condition_and } ;
    ///  condition_and = equality { "," equality } ;`
    fn parse_cond(&mut self) -> R<Expr> {
        self.cond += 1;
        let r = (|| {
            let mut links = 0;
            let mut left = self.parse_cond_and()?;
            while *self.peek() == Tok::Pipe {
                let pos = self.pos();
                self.advance();
                self.grow(1)?;
                links += 1;
                let right = self.parse_cond_and()?;
                left = Expr {
                    kind: ExprKind::Binary(BinOp::Or, Box::new(left), Box::new(right)),
                    pos,
                };
            }
            self.height -= links;
            Ok(left)
        })();
        self.cond -= 1;
        r
    }

    fn parse_cond_and(&mut self) -> R<Expr> {
        let mut links = 0;
        let mut left = self.parse_logical_or()?;
        while *self.peek() == Tok::Comma {
            let pos = self.pos();
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_logical_or()?;
            left = Expr {
                kind: ExprKind::Binary(BinOp::And, Box::new(left), Box::new(right)),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    // Root-only invocation: commas cannot escape into conventional
    // argument lists. The old callable-value .call marker retains its
    // checked resolution; literal-led direct calls use ordinary Call ASTs.
    fn parse_bare_root(&mut self, grouped: bool) -> R<Expr> {
        let pos = self.pos();
        let receiver = match self.peek() {
            Tok::Ident(name) if !is_reserved(name) => name.clone(),
            _ => return self.parse_expr(),
        };
        if self.erlang_body && !grouped {
            return self.parse_expr();
        }
        let callable_value = *self.peek_at(1) == Tok::Dot
            && self.word_at(2) == Some("call")
            && bare_call_operand_start(&self.toks[self.i + 2..]);
        let direct = bare_direct_operand_start(&self.toks[self.i..]);
        if !callable_value && !direct {
            return self.parse_expr();
        }
        let root = self.i;
        let signed = callable_value && matches!(self.peek_at(3), Tok::Plus | Tok::Minus);
        let member_line = if callable_value { self.toks[self.i + 2].pos.line } else { pos.line };
        for _ in 0..if callable_value { 3 } else { 1 } { self.advance(); }
        let mut args = Vec::new();
        loop {
            if args.len() >= MAX_PARAMS {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "bare call exceeds the call limit"));
            }
            if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
                return Err(unsupported(self.pos(), "named arguments"));
            }
            let start = self.i;
            let arg = self.parse_expr()?;
            let mut groups = 0usize;
            let mut boundary_error = None;
            for token in &self.toks[start..self.i] {
                match token.tok {
                    Tok::LParen | Tok::LBracket | Tok::LBrace => groups += 1,
                    Tok::RParen | Tok::RBracket | Tok::RBrace => groups = groups.saturating_sub(1),
                    Tok::PipeGt | Tok::PipeLt if groups == 0 => {
                        boundary_error = Some(Diagnostic::new(token.pos, "E_SYNTAX",
                            "group a pipeline argument or the whole bare call")); break;
                    }
                    // Preserve signed-first ambiguity policy independently of
                    // the new ordinary multiline literal-list admission.
                    _ if signed && args.is_empty() && groups == 0 && token.pos.line != member_line => {
                        boundary_error = Some(Diagnostic::new(token.pos, "E_SYNTAX",
                            "signed first operand requires same logical line")); break;
                    }
                    _ => {}
                }
            }
            if let Some(err) = boundary_error {
                if signed && args.is_empty() && *self.peek() != Tok::Comma {
                    if let Some(ordinary) = self.signed_member_alternative(root, self.i, None) {
                        return Ok(ordinary);
                    }
                }
                return Err(err);
            }
            args.push(arg);
            if !self.eat(&Tok::Comma) { break; }
        }
        // Unlike ordinary statements, a recognized bare call is not
        // terminated implicitly by a newline, brace, or EOF.
        let expected = if grouped { Tok::RParen } else { Tok::Semi };
        if *self.peek() != expected {
            // A preexisting ordinary numeric-member expression may retain
            // its ordinary terminator rules; this path never emits a bare
            // call AST or retries after a callable type-check failure.
            if signed && args.len() == 1 && !grouped {
                if let Some(ordinary) = self.signed_member_alternative(root, self.i, None) {
                    return Ok(ordinary);
                }
            }
            return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                if grouped { "grouped bare call requires ')'" }
                else { "bare call statement requires an explicit ';'" }));
        }
        let mut marker = "$atto_bare_call";
        if signed && args.len() == 1 {
            if let Some(ordinary) = self.signed_member_alternative(root, self.i, None) {
                args.insert(0, ordinary);
                marker = SIGNED_BARE_CALL;
            }
        }
        let kind = if callable_value {
            ExprKind::MethodCall(Box::new(Expr { kind: ExprKind::Var(receiver), pos }),
                marker.into(), args)
        } else {
            ExprKind::Call(receiver, args)
        };
        Ok(Expr { kind, pos })
    }

    // Reuse the ordinary expression parser, not a hand-reassociated tree:
    // parentheses, unary precedence and infix precedence are distinct. The
    // bounded alternative work permits nested signed groups without
    // unbounded binary parsing. Charge all descendants, including failures.
    fn signed_member_alternative(&mut self, start: usize, end: usize, tuple: Option<(&str, Pos)>) -> Option<Expr> {
        let span = self.toks.get(start..end)?;
        let cost = span.len();
        if cost > 256 || self.struct_value_bindings.is_some()
            || self.signed_alternative_depth >= 4 || cost > self.signed_alternative_budget {
            return None;
        }
        self.signed_alternative_budget -= cost;
        let mut tokens = span.to_vec();
        tokens.push(Token { tok: Tok::Eof, pos: self.toks.get(end)?.pos });
        let mut p = Self::new(tokens);
        p.depth = self.depth;
        p.height = self.height;
        p.ascription_colon = self.ascription_colon;
        p.lambda_nesting = self.lambda_nesting;
        p.type_names = self.type_names.clone();
        p.array_types = self.array_types.clone();
        p.in_generator = self.in_generator;
        p.in_suspending = self.in_suspending;
        p.erlang_body = self.erlang_body;
        p.keyword_if_arm = self.keyword_if_arm;
        p.state_method = self.state_method;
        p.state_binder = self.state_binder.clone();
        p.implicit_local_loan_profile = self.implicit_local_loan_profile;
        p.signed_alternative_budget = self.signed_alternative_budget;
        p.signed_alternative_depth = self.signed_alternative_depth + 1;
        let result = (|| {
        let first = p.parse_expr().ok()?;
        let e = if let Some((shape, pos)) = tuple {
            let mut items = vec![first];
            while p.eat(&Tok::Comma) {
                if *p.peek() == Tok::Eof { break; }
                if items.len() >= 16 { return None; }
                items.push(p.parse_expr().ok()?);
            }
            Expr { kind: ExprKind::New(shape.to_owned(), items), pos }
        } else { first };
        if *p.peek() != Tok::Eof || p.type_names.len() != self.type_names.len()
            || p.array_types.len() != self.array_types.len() { return None; }
        Some(e)
        })();
        self.signed_alternative_budget = p.signed_alternative_budget;
        result
    }

    /// Standalone syntax-only scheduling clause; never returns an executable
    /// task or actor node. Expressions remain untyped and unevaluated.
    pub fn parse_placement_preview(&mut self, actor: bool) -> R<PlacementSyntax> {
        self.expect_word("with")?;
        let result = if self.eat(&Tok::LBrace) {
            let mut fields = Vec::with_capacity(3);
            let mut seen = 0u8;
            while *self.peek() != Tok::RBrace {
                let (key, pos) = self.ident("a scheduling field")?;
                let field = match key.as_str() {
                    "affinity" => PlacementField::Affinity,
                    "telemetry" => PlacementField::Telemetry,
                    "max_parallelism" if actor => PlacementField::MaxParallelism,
                    "max_parallelism" => return Err(Diagnostic::new(pos,
                        "E_PLACEMENT_ACTOR_ONLY", "max_parallelism is actor-only")),
                    _ => return Err(Diagnostic::new(pos, "E_PLACEMENT_FIELD",
                        "unknown scheduling field")),
                };
                let bit = 1u8 << (field as u8);
                if seen & bit != 0 {
                    return Err(Diagnostic::new(pos, "E_PLACEMENT_DUPLICATE",
                        "duplicate scheduling field"));
                }
                seen |= bit;
                self.expect(Tok::Colon, "':' after scheduling field")?;
                fields.push((field, self.parse_expr()?));
                if !self.eat(&Tok::Comma) { break; }
            }
            self.expect(Tok::RBrace, "'}' after scheduling fields")?;
            PlacementSyntax::Fields(fields)
        } else if self.eat(&Tok::LParen) {
            let policy = self.parse_expr()?;
            self.expect(Tok::RParen, "')' after scheduling policy")?;
            PlacementSyntax::Policy(policy)
        } else {
            let (name, pos) = self.ident("a typed scheduling policy")?;
            PlacementSyntax::Policy(Expr { kind: ExprKind::Var(name), pos })
        };
        if *self.peek() != Tok::Eof {
            return Err(self.expected("end of scheduling clause"));
        }
        Ok(result)
    }

    pub fn parse_expr(&mut self) -> R<Expr> {
        self.enter()?;
        let saved = self.cond;
        self.cond = 0;
        let r = (|| -> R<Expr> {
            let mut expr = self.parse_ternary()?;
            let mut links = 0u32;
            loop {
                let pos = self.pos();
                let is_cast = if self.eat_word("as") {
                    true
                } else if self.ascription_colon && self.eat(&Tok::Colon) {
                    false
                } else {
                    break;
                };
                let want = self.parse_type()?;
                if want == Type::Void {
                    return Err(Diagnostic::new(pos, "E_TYPE", "a value expression cannot be ascribed void"));
                }
                self.grow(1)?;
                links += 1;
                expr = Expr { kind: ExprKind::Ascribe(Box::new(expr), want, is_cast), pos };
            }
            self.height -= links;
            Ok(expr)
        })();
        self.cond = saved;
        self.leave();
        r
    }

    /// The current stage lowering does not participate in the token-based
    /// routine, module, generic or callback passes. Reject mixed profiles
    /// before any of those passes can rewrite the lexical self-name.
    pub(crate) fn has_named_stage(tokens: &[Token]) -> bool {
        tokens.windows(2).any(|w| w[0].tok == Tok::PipeGt
            && matches!(&w[1].tok, Tok::Ident(n) if n == "fnc"))
    }

    pub(crate) fn check_named_stage_profile(tokens: &[Token]) -> R<()> {
        let stage = tokens.windows(2).find(|w| w[0].tok == Tok::PipeGt
            && matches!(&w[1].tok, Tok::Ident(n) if n == "fnc"));
        let Some(stage) = stage else { return Ok(()); };
        if tokens.iter().any(|t| matches!(&t.tok, Tok::Ident(n)
            if matches!(n.as_str(), "routine" | "Fnc" | "module" | "namespace"
                | "import" | "class" | "actor" | "struct" | "enum" | "type"
                | "declare" | "export" | "extern" | "state" | "denote"
                | "susp" | "suspends" | "defer" | "recover" | "dimension" | "unit")))
            || tokens.iter().any(|t| matches!(&t.tok, Tok::At | Tok::CheckedFileExport))
            || tokens.windows(3).any(|w| matches!(&w[0].tok, Tok::Ident(n) if n == "fnc")
                && matches!(&w[1].tok, Tok::Ident(_)) && w[2].tok == Tok::Lt)
        {
            return Err(unsupported(stage[0].pos,
                "named pipeline stages require flat ordinary functions without mixed lowering profiles"));
        }
        Ok(())
    }

    /// Initial direct AOT slice: an explicitly typed unary int function,
    /// one return expression or exhaustive scalar return-match, no captures,
    /// no arbitrary calls, and no escaping callable value. Reuse ordinary
    /// function checking and Wasm recursive-call quota, not a host evaluator.
    fn parse_closed_named_stage(&mut self) -> R<String> {
        let pos = self.pos();
        if !self.named_stage_allowed || self.lambda_nesting != 0 || self.in_suspending || self.erlang_body
            || self.state_method || self.struct_value_bindings.is_some() {
            return Err(unsupported(pos, "nested or non-function named pipeline stage"));
        }
        if self.named_stage_helpers.len() >= 64 {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many named pipeline stages"));
        }
        self.expect_word("fnc")?;
        let (name, _) = self.ident("a named pipeline callable")?;
        self.expect(Tok::LParen, "'(' after named stage")?;
        let params = self.parse_params()?;
        if params.len() != 1 || params[0].ty != Type::Int || params[0].mutable
            || params[0].omittable || params[0].none_default.is_some() || params[0].omission_default.is_some() {
            return Err(unsupported(pos, "named stage requires one immutable int parameter"));
        }
        if params[0].name == name {
            return Err(Diagnostic::new(pos, "E_DUPLICATE", "parameter duplicates recursive self-name"));
        }
        if !(self.eat(&Tok::Colon) || self.eat(&Tok::Arrow)) {
            return Err(Diagnostic::new(self.pos(), "E_RETURN_ANNOTATION", "named stage requires an explicit result type"));
        }
        self.expect_word("int")?;
        let hidden = format!("$named_stage_{}", self.named_stage_helpers.len());
        // Disable recursive parsing of this special stage production in its
        // own body; only its ordinary lexical self-call is admitted.
        let previous = self.named_stage_allowed;
        self.named_stage_allowed = false;
        let parsed = (|| -> R<Stmt> {
            self.expect(Tok::LBrace, "'{' after named stage result type")?;
            if !self.eat_word("return") && !self.eat(&Tok::Caret) {
                return Err(self.expected("return or '^' in named stage"));
            }
            let statement = if self.is_word("match") {
                self.parse_return_match(pos)?
            } else {
                let value = self.parse_expr()?;
                self.terminator()?;
                Stmt::Return(Some(value), pos)
            };
            self.expect(Tok::RBrace, "'}' after named stage return")?;
            Ok(statement)
        })();
        self.named_stage_allowed = previous;
        let mut body = parsed?;
        let param = params[0].name.as_str();
        // Prove the entire accepted body is closed BEFORE hoisting.
        // Free variables and other calls may not fall through to globals
        // with the same spelling; the ordinary typed checker then checks
        // arithmetic, return types, arity, match patterns and exhaustiveness.
        fn closed(e: &mut Expr, param: &str, name: &str, hidden: &str, depth: usize) -> R<()> {
            if depth >= 128 {
                return Err(Diagnostic::new(e.pos, "E_NESTING", "named stage expression nesting limit"));
            }
            match &mut e.kind {
                ExprKind::Int(_) => Ok(()),
                ExprKind::Var(n) if n == param => Ok(()),
                ExprKind::Unary(UnOp::Neg | UnOp::Plus, inner) =>
                    closed(inner, param, name, hidden, depth + 1),
                ExprKind::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, left, right) => {
                    closed(left, param, name, hidden, depth + 1)?;
                    closed(right, param, name, hidden, depth + 1)
                }
                ExprKind::Call(target, args) if target == name => {
                    if args.len() != 1 {
                        return Err(Diagnostic::new(e.pos, "E_ARITY", "recursive named stage requires one argument"));
                    }
                    closed(&mut args[0], param, name, hidden, depth + 1)?;
                    *target = hidden.to_owned();
                    Ok(())
                }
                _ => Err(Diagnostic::new(e.pos, "E_UNSUPPORTED",
                    "named stage admits only closed integer expressions and direct self-calls")),
            }
        }
        match &mut body {
            Stmt::Return(Some(value), _) => closed(value, param, &name, &hidden, 0)?,
            Stmt::Match { subject, arms, .. } => {
                closed(subject, param, &name, &hidden, 0)?;
                for arm in arms {
                    if !matches!(&arm.pattern, Pattern::Int(_) | Pattern::Wild) || arm.guard.is_some() {
                        return Err(unsupported(arm.pos, "named stage scalar match pattern or guard"));
                    }
                    match arm.body.as_mut_slice() {
                        [Stmt::Return(Some(value), _)] => closed(value, param, &name, &hidden, 0)?,
                        _ => return Err(unsupported(arm.pos, "named stage match arm body")),
                    }
                }
            }
            _ => return Err(unsupported(pos, "named stage body")),
        }
        self.named_stage_helpers.push(Func {
            name: hidden.clone(), pos, is_generator: false, is_suspending: false, is_pure: true,
            declared_effects: None, params, ret: Type::Int, body: vec![body],
        });
        Ok(hidden)
    }

    fn parse_ternary(&mut self) -> R<Expr> {
        let mut c = self.parse_logical_or()?;
        // Functional pipeline: value |> f |> g(extra) lowers to g(f(value), extra).
        // Only ordinary named functions are admitted: no computed callees,
        // receiver calls or actor piping. This preserves argument evaluation
        // order and leaves arity/type checking to the existing call checker.
        let mut links = 0;
        while *self.peek() == Tok::PipeGt {
            let pos = self.pos();
            self.advance();
            // Preserve the historical explicit ready-value pipeline spelling.
            // Use the same checked suspension AST as prefix await; never
            // lower an unmarked caller to a plain int cast.
            if self.eat_word("await") {
                if !self.in_suspending {
                    return Err(Diagnostic::new(pos, "E_SUSPEND",
                        "await requires an explicit suspending callable"));
                }
                if matches!(self.peek(), Tok::LParen | Tok::Lt | Tok::Dot) {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "pipeline await takes only the left-hand value"));
                }
                self.grow(1)?;
                links += 1;
                c = Expr { kind: ExprKind::Await(Box::new(c)), pos };
                continue;
            }
            if self.is_word("fnc") {
                let name = self.parse_closed_named_stage()?;
                self.grow(1)?;
                links += 1;
                c = Expr { kind: ExprKind::Call(name, vec![c]), pos };
                continue;
            }
            let stage = self.parse_postfix()?;
            let (name, mut args) = match stage.kind {
                ExprKind::Var(name) => (name, Vec::new()),
                ExprKind::Call(name, args) => (name, args),
                _ => return Err(unsupported(pos, "pipeline stages other than named function calls")),
            };
            if args.len() >= MAX_PARAMS {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "pipeline exceeds the call argument limit"));
            }
            self.grow(1)?;
            links += 1;
            args.insert(0, c);
            c = Expr { kind: ExprKind::Call(name, args), pos };
        }
        self.height -= links;
        // Right-associative application: f <| g <| x == f(g(x)).
        // Lower only ordinary named calls; reject computed, receiver, actor
        // and dynamic callees rather than generating an unverified ABI.
        if *self.peek() == Tok::PipeLt {
            let pos = self.pos();
            let (name, mut args) = match c.kind {
                ExprKind::Var(name) => (name, Vec::new()),
                ExprKind::Call(name, args) if links == 0 => (name, args),
                _ => return Err(unsupported(pos, "reverse-pipeline callee other than an ordinary named function")),
            };
            if args.len() >= MAX_PARAMS {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "pipeline exceeds the call argument limit"));
            }
            self.advance();
            let rhs_start = self.i;
            self.enter()?;
            let argument = self.parse_ternary();
            self.leave();
            let argument = argument?;
            // A reverse right operand may contain a grouped forward pipe,
            // but an unparenthesized mixed chain has no defined ordering.
            let mut group_depth = 0usize;
            for token in &self.toks[rhs_start..self.i] {
                match &token.tok {
                    Tok::LParen | Tok::LBracket | Tok::LBrace => group_depth += 1,
                    Tok::RParen | Tok::RBracket | Tok::RBrace => {
                        group_depth = group_depth.saturating_sub(1);
                    }
                    Tok::PipeGt if group_depth == 0 => return Err(Diagnostic::new(
                        token.pos, "E_SYNTAX",
                        "mixed '<|' and '|>' chains require explicit parentheses",
                    )),
                    _ => {}
                }
            }
            self.grow(1)?;
            args.insert(0, argument);
            c = Expr { kind: ExprKind::Call(name, args), pos };
            self.height -= 1;
        }
        match self.peek() {
            Tok::Pipe => {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_UNSUPPORTED",
                    "'|' is a boolean OR only inside an if/while condition; use Or(a, b) elsewhere",
                ))
            }
            Tok::Question => {
                let pos = self.pos();
                self.advance();
                // The first ':' belongs to `?:`, not an expression ascription.
                // `as T` remains available in the middle arm; `: T` can be
                // written inside an explicitly parenthesized subexpression.
                let old = self.ascription_colon;
                self.ascription_colon = false;
                let a = self.parse_expr();
                self.ascription_colon = old;
                let a = a?;
                self.expect(Tok::Colon, "':'")?;
                self.enter()?;
                let b = self.parse_ternary();
                self.leave();
                return Ok(Expr {
                    kind: ExprKind::Ternary(Box::new(c), Box::new(a), Box::new(b?)),
                    pos,
                });
            }
            _ => {}
        }
        Ok(c)
    }

    /// Short-circuit logical operators are distinct from comma/pipe condition
    /// operators, which are eagerly evaluated. The lexer deliberately keeps
    /// paired pipes as two tokens: initial || still starts a zero-arg lambda.
    /// In infix position only, a pair is logical OR.
    fn parse_logical_or(&mut self) -> R<Expr> {
        let mut left = self.parse_logical_and()?;
        let mut links = 0;
        while *self.peek() == Tok::Pipe && *self.peek_at(1) == Tok::Pipe {
            let pos = self.pos();
            self.advance();
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_logical_and()?;
            left = Expr {
                kind: ExprKind::Ternary(
                    Box::new(left),
                    Box::new(Expr { kind: ExprKind::Bool(true), pos }),
                    Box::new(right),
                ),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    /// a && b lowers to a ? b : false. The normal typed ternary emitter
    /// evaluates a exactly once and b only when a is true. No eager builtin
    /// and no changed meaning for unary & (reserved ownership/borrow form).
    fn parse_logical_and(&mut self) -> R<Expr> {
        let mut left = self.parse_bitwise_or()?;
        let mut links = 0;
        while *self.peek() == Tok::Amp && *self.peek_at(1) == Tok::Amp {
            let pos = self.pos();
            self.advance();
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_bitwise_or()?;
            left = Expr {
                kind: ExprKind::Ternary(
                    Box::new(left),
                    Box::new(right),
                    Box::new(Expr { kind: ExprKind::Bool(false), pos }),
                ),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    // A single '|' in an unparenthesized if/while condition is the legacy
    // boolean OR separator. Parentheses reset that condition context, so
    // (flags | mask) eq expected compiles as integer bitwise OR followed by
    // equality, per atto-spec/language/bitwise-and-stream-operators-v1.md.
    // Do not reinterpret an unparenthesized conditional '|' as bitwise OR.
    fn parse_bitwise_or(&mut self) -> R<Expr> {
        let mut left = self.parse_bitwise_xor()?;
        let mut links = 0;
        while self.cond == 0 && *self.peek() == Tok::Pipe && *self.peek_at(1) != Tok::Pipe {
            let pos = self.pos();
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_bitwise_xor()?;
            left = Expr { kind: ExprKind::Binary(BinOp::BitOr, Box::new(left), Box::new(right)), pos };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_bitwise_xor(&mut self) -> R<Expr> {
        let mut left = self.parse_bitwise_and()?;
        let mut links = 0;
        while *self.peek() == Tok::Caret && *self.peek_at(1) == Tok::Caret && self.joined_at(0) {
            let pos = self.pos();
            self.advance();
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_bitwise_and()?;
            left = Expr { kind: ExprKind::Binary(BinOp::BitXor, Box::new(left), Box::new(right)), pos };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_bitwise_and(&mut self) -> R<Expr> {
        let mut left = self.parse_equality()?;
        let mut links = 0;
        while *self.peek() == Tok::Amp && *self.peek_at(1) != Tok::Amp {
            let pos = self.pos();
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_equality()?;
            left = Expr { kind: ExprKind::Binary(BinOp::BitAnd, Box::new(left), Box::new(right)), pos };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_equality(&mut self) -> R<Expr> {
        let mut links = 0;
        let mut left = self.parse_comparison()?;
        loop {
            let pos = self.pos();
            let op = match self.peek() {
                Tok::EqEq => BinOp::Eq,
                Tok::NotEq => BinOp::Ne,
                Tok::Ident(s) if s == "eq" => BinOp::Eq,
                Tok::Ident(s) if s == "neq" => BinOp::Ne,
                Tok::Bang if self.word_at(1) == Some("eq") => {
                    self.advance();
                    BinOp::Ne
                }
                Tok::Ident(s) if s == "is" => return Err(unsupported(pos, "a type test using 'is' (requires a statically proven type tag in this backend)")),
                _ => break,
            };
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_comparison()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_comparison(&mut self) -> R<Expr> {
        let mut links = 0;
        let mut left = self.parse_shift()?;
        loop {
            let pos = self.pos();
            let op = match self.peek() {
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                // `as T` is consumed by parse_expr after the complete
                // value expression, not rejected here as a comparison.
                Tok::Ident(s) if s == "matches" => return Err(unsupported(pos, &format!("'{s}'"))),
                _ => break,
            };
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_shift()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    // Keep angle brackets as individual tokens for nested generic types
    // and legacy I/O '<<' / '>>'. Only THREE contiguous brackets are shifts.
    fn joined_at(&self, offset: usize) -> bool {
        let Some(a) = self.toks.get(self.i + offset) else { return false; };
        let Some(b) = self.toks.get(self.i + offset + 1) else { return false; };
        a.pos.line == b.pos.line && a.pos.col.checked_add(1) == Some(b.pos.col)
    }

    fn triple_at(&self, offset: usize, kind: &Tok) -> bool {
        (0..3).all(|n| self.peek_at(offset + n) == kind)
            && self.joined_at(offset) && self.joined_at(offset + 1)
    }

    fn parse_shift(&mut self) -> R<Expr> {
        let mut left = self.parse_additive()?;
        let mut links = 0;
        loop {
            let pos = self.pos();
            let (op, width) = if self.triple_at(0, &Tok::Lt) {
                (BinOp::Shl, 3)
            } else if self.triple_at(0, &Tok::Gt) {
                (BinOp::LShr, 3)
            } else if self.is_word("ashr") {
                (BinOp::AShr, 1)
            } else {
                break;
            };
            for _ in 0..width { self.advance(); }
            self.grow(1)?;
            links += 1;
            let right = self.parse_additive()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), pos };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_additive(&mut self) -> R<Expr> {
        let mut links = 0;
        let mut left = self.parse_multiplicative()?;
        loop {
            let pos = self.pos();
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_multiplicative()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> R<Expr> {
        let mut links = 0;
        let mut left = self.parse_unary()?;
        loop {
            let pos = self.pos();
            let op = match self.peek() {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                _ => break,
            };
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_unary()?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                pos,
            };
        }
        self.height -= links;
        Ok(left)
    }

    fn parse_unary(&mut self) -> R<Expr> {
        self.enter()?;
        let r = self.parse_unary_inner();
        self.leave();
        r
    }

    fn parse_unary_inner(&mut self) -> R<Expr> {
        let pos = self.pos();
        if self.nested_set_enabled && *self.peek() == Tok::LParen &&
            self.explicit_scalar_set_at(1) {
            return self.parse_nested_set_marker();
        }
        let op = match self.peek() {
            Tok::Minus => UnOp::Neg,
            Tok::Plus => UnOp::Plus,
            Tok::Bang => UnOp::Not,
            Tok::Tilde => UnOp::BitNot,
            Tok::Amp | Tok::Star => return Err(Diagnostic::new(
                pos,
                "E_POINTER_SYNTAX",
                "pointer address-of and dereference cannot use unary '&' or '*'; use checked Pointer<T> methods and ownership operations",
            )),
            Tok::PlusPlus | Tok::MinusMinus => {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    "'++' and '--' exist only in a for update clause",
                ))
            }
            Tok::Ident(s) if (s == "susp" || s == "suspends") && *self.peek_at(1) == Tok::Pipe => {
                if !self.in_suspending {
                    return Err(Diagnostic::new(pos, "E_SUSPEND",
                        "a suspending lambda is only valid inside a susp/suspends callable"));
                }
                self.advance();
                return Ok(Expr { kind: self.parse_susp_lambda()?, pos });
            }
            // A sole-default closed scalar has no registration, capture,
            // owned payload or pending completion. Inline only the checked
            // scalar expression; never erase a potentially trapping operation.
            Tok::Ident(s) if s == "await" && self.in_suspending
                && self.word_at(1) == Some("select") => {
                self.advance();
                self.advance();
                self.expect(Tok::Lt, "'<' after select")?;
                let ty = self.parse_type()?;
                if !matches!(ty, Type::Int | Type::Bool) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "ready select supports only int or bool"));
                }
                self.expect(Tok::Gt, "'>' after select result type")?;
                let braced = self.eat(&Tok::LBrace);
                if !braced { self.expect_word("over")?; }
                self.expect_word("default")?;
                self.expect(Tok::Colon, "':' after default")?;
                self.expect(Tok::Arrow, "'->' before default value")?;
                let arm_start = self.i;
                let value = self.parse_expr()?;
                // Check original tokens before the closed-expression walk:
                // a nested immediate select can already have been erased to
                // a literal by its own parser lane. Do not mistake that for
                // a source arm with no nested suspension/effect.
                if self.toks[arm_start..self.i].iter().any(|t|
                    matches!(&t.tok, Tok::Ident(name) if name == "await" || name == "select" || name == "task")) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED", "closed ready select does not admit nested selection or suspension"));
                }
                // Limit this profile to closed scalar expressions with no calls,
                // ownership operations, suspension, or captures. Bound the
                // independent structural walk as well as the parser itself.
                fn closed(e: &Expr, depth: usize) -> bool {
                    if depth > 64 { return false; }
                    match &e.kind {
                        ExprKind::Int(_) | ExprKind::Bool(_) => true,
                        ExprKind::Unary(_, a) => closed(a, depth + 1),
                        ExprKind::Binary(_, a, b) => closed(a, depth + 1) && closed(b, depth + 1),
                        _ => false,
                    }
                }
                if !closed(&value, 0) {
                    return Err(Diagnostic::new(value.pos, "E_UNSUPPORTED", "ready select requires a closed scalar expression"));
                }
                if braced { self.expect(Tok::RBrace, "'}' after sole default value")?; }
                else { self.expect_word("end")?; }
                // Static ascription is not a conversion. The ordinary checker
                // enforces the arm result even when the caller discards it.
                if matches!((&value.kind, ty), (ExprKind::Int(Some(_)), Type::Int) | (ExprKind::Bool(_), Type::Bool)) {
                    return Ok(Expr { kind: value.kind, pos });
                }
                return Ok(Expr { kind: ExprKind::Ascribe(Box::new(value), ty, false), pos });
            }
            Tok::Ident(s) if s == "await" && self.in_suspending => {
                self.advance();
                let operand = self.parse_unary()?;
                return Ok(Expr { kind: ExprKind::Await(Box::new(operand)), pos });
            }
            Tok::Ident(s) if s == "await" => return Err(Diagnostic::new(pos, "E_SUSPEND", "await requires an explicit suspending callable")),
            Tok::Ident(s) if s == "task" && self.in_suspending && *self.peek_at(1) == Tok::LBrace => {
                self.advance();
                let body = self.parse_block()?;
                return Ok(Expr { kind: ExprKind::Task { body, detached: false }, pos });
            }
            // Distinguish unavailable typed task syntax from missing suspension.
            // No typed or synchronous task may fall through to ordinary calls.
            Tok::Ident(s) if s == "task" && matches!(self.peek_at(1), Tok::Lt | Tok::LBrace) => {
                if !self.in_suspending {
                    return Err(Diagnostic::new(pos, "E_SUSPEND", "task requires an explicit suspending callable"));
                }
                return Err(unsupported(pos, "typed task expressions"));
            }
            Tok::Ident(s) if s == "sync" && self.word_at(1) == Some("task") => {
                return Err(unsupported(pos, "inline synchronous task expressions"));
            }
            // Ownership is a prefix unary expression, like trap. Its operand
            // may be a name, postfix chain, or a grouped expression; the
            // canonical spelling never requires parentheses around a name.
            Tok::Ident(s) if matches!(s.as_str(), "borrow" | "copy" | "take" | "move" | "share" | "freeze" | "weak" | "pin" | "drop")
                && *self.peek_at(1) == Tok::Bang =>
            {
                let action = match s.as_str() {
                    "borrow" => OwnershipOp::Borrow,
                    "copy" => OwnershipOp::Copy,
                    "take" | "move" => OwnershipOp::Take,
                    "share" => OwnershipOp::Share,
                    "freeze" => OwnershipOp::Freeze,
                    "weak" => OwnershipOp::Weak,
                    "pin" => OwnershipOp::Pin,
                    "drop" => OwnershipOp::Drop,
                    _ => unreachable!(),
                };
                self.advance(); // name
                let first_bang = self.advance(); // !
                // 'copy!!' is a single canonical operator only when the word
                // and both bangs are adjacent. 'copy! !x' stays a shallow copy
                // of the logical negation, never a deep copy.
                let copy_word_is_adjacent = first_bang.pos.line == pos.line
                    && first_bang.pos.col == pos.col + 4;
                let second_bang_is_adjacent = *self.peek() == Tok::Bang
                    && self.pos().line == first_bang.pos.line
                    && self.pos().col == first_bang.pos.col + 1;
                let action = if action == OwnershipOp::Copy && copy_word_is_adjacent
                    && second_bang_is_adjacent {
                    self.advance();
                    OwnershipOp::DeepCopy
                } else {
                    action
                };
                let mutable = action == OwnershipOp::Borrow && self.eat_word("mut");
                if action != OwnershipOp::Borrow && self.is_word("mut") {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "only borrow! permits a mut qualifier"));
                }
                let inner = self.parse_unary()?;
                return Ok(Expr { kind: ExprKind::Ownership(action, mutable, Box::new(inner)), pos });
            },
            Tok::Ident(s) if matches!(s.as_str(), "lt" | "lifetime")
                && *self.peek_at(1) == Tok::Bang =>
            {
                // Lifetime binders are type-level. Do not emit guest values.
                return Err(Diagnostic::new(pos, "E_LIFETIME_CONTEXT",
                    "lt! a / lifetime! a binds a lifetime, not an expression; lifetime generic lowering is unavailable in this browser subset"));
            }
            Tok::Ident(s) if s == "trap" => {
                self.advance();
                let inner = self.parse_unary()?;
                return Ok(Expr { kind: ExprKind::Trap(Box::new(inner)), pos });
            }
            _ => return self.parse_postfix(),
        };
        self.advance();
        let inner = self.parse_unary()?;
        Ok(Expr {
            kind: ExprKind::Unary(op, Box::new(inner)),
            pos,
        })
    }

    /// Call arguments after `(` up to and including `)`.
    fn parse_args(&mut self) -> R<Vec<Expr>> {
        self.expect(Tok::LParen, "'('")?;
        let mut args = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                // Both explicit call-label spellings belong to the same
                // unsupported lowering slice. Do not mistake == for a label,
                // or let equals labels fall through as positional expressions.
                if matches!(self.peek(), Tok::Ident(w) if !RESERVED.contains(&w.as_str())) {
                    if *self.peek_at(1) == Tok::Colon && *self.peek_at(2) == Tok::Assign {
                        return Err(unsupported(self.pos(), "Pair expressions in call arguments"));
                    }
                    if matches!(self.peek_at(1), Tok::Colon | Tok::Assign) {
                        return Err(unsupported(self.pos(), "named arguments"));
                    }
                }
                if *self.peek() == Tok::Dot {
                    return Err(unsupported(self.pos(), "spread arguments"));
                }
                args.push(self.parse_expr()?);
                if args.len() > MAX_PARAMS {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many call arguments"));
                }
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        self.expect(Tok::RParen, "')' to close the call")?;
        Ok(args)
    }

    // The static-callable lowering already recognizes private Tuple/Record
    // operand markers. Recover only that existing immediate apply syntax.
    // Ordinary parenthesized values and methods retain the usual parser.
    fn apply_tuple_operand_ahead(&self) -> bool {
        if *self.peek() != Tok::LParen || *self.peek_at(1) != Tok::LParen {
            return false;
        }
        if *self.peek_at(2) == Tok::RParen { return true; }
        let mut stack = vec![Tok::RParen];
        for token in self.toks.iter().skip(self.i + 2) {
            match &token.tok {
                Tok::LParen => stack.push(Tok::RParen),
                Tok::LBracket => stack.push(Tok::RBracket),
                Tok::LBrace => stack.push(Tok::RBrace),
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    if stack.pop().as_ref() != Some(&token.tok) || stack.is_empty() {
                        return false;
                    }
                }
                Tok::Comma if stack.len() == 1 => return true,
                Tok::Eof => return false,
                _ => {}
            }
            if stack.len() > MAX_PARAMS { return false; }
        }
        false
    }

    fn parse_immediate_apply_args(&mut self) -> R<Vec<Expr>> {
        let tuple = self.apply_tuple_operand_ahead();
        let record = *self.peek_at(1) == Tok::LBrace;
        if !tuple && !record { return self.parse_args(); }
        self.expect(Tok::LParen, "'(' after apply")?;
        let pos = self.pos();
        let (open, close, marker) = if tuple {
            (Tok::LParen, Tok::RParen, APPLY_TUPLE_LITERAL_NAME)
        } else {
            (Tok::LBrace, Tok::RBrace, APPLY_RECORD_LITERAL_NAME)
        };
        self.expect(open, "immediate apply product")?;
        let mut fields = Vec::new();
        let mut count = 0;
        while self.peek() != &close {
            if count >= MAX_PARAMS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many apply product elements"));
            }
            if record {
                let (label, label_pos) = self.ident("a Record apply field label")?;
                if *self.peek() == Tok::Colon {
                    let colon = self.advance();
                    if *self.peek() == Tok::Assign {
                        // Preserve the existing historical Record-field := spelling
                        // only when contiguous; never turn separated tokens into it.
                        if self.pos().line != colon.pos.line || self.pos().col != colon.pos.col + 1 {
                            return Err(self.expected("an adjacent '=' or field expression"));
                        }
                        self.advance();
                    }
                } else {
                    self.expect(Tok::Assign, "':' or '=' after Record field label")?;
                }
                fields.push(Expr { kind: ExprKind::Str(label), pos: label_pos });
            }
            fields.push(self.parse_expr()?);
            count += 1;
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(close, "closing immediate apply product")?;
        if *self.peek() == Tok::Comma {
            return Err(Diagnostic::new(self.pos(), "E_ARITY", "apply expects exactly one fixed Product"));
        }
        self.expect(Tok::RParen, "')' to close apply")?;
        Ok(vec![Expr { kind: ExprKind::Call(marker.into(), fields), pos }])
    }

    fn parse_postfix(&mut self) -> R<Expr> {
        let mut chain = 0u32;
        let r = self.parse_postfix_chain(&mut chain);
        // member links nest one tree level each, like operator chain links
        self.height -= chain;
        r
    }

    // A '?' is ternary only when a top-level ':' follows its true arm.
    // Otherwise it is postfix propagation. Stop at the current expression
    // boundary and do not accidentally search into the next statement.
    fn question_opens_ternary(&self) -> bool {
        let mut depth = 0usize;
        for t in self.toks.iter().skip(self.i + 1) {
            match &t.tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace if depth == 0 => return false,
                Tok::RParen | Tok::RBracket | Tok::RBrace => depth -= 1,
                Tok::Colon if depth == 0 => return true,
                Tok::Semi | Tok::Comma | Tok::Eof if depth == 0 => return false,
                Tok::Ident(w) if depth == 0 && matches!(
                    w.as_str(), "fi" | "end" | "done" | "elif" | "elseif" | "else"
                ) => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_postfix_chain(&mut self, chain: &mut u32) -> R<Expr> {
        let pos = self.pos();
        let mut e = self.parse_primary()?;
        loop {
            match self.peek() {
                Tok::LParen => {
                    let name = match &e.kind {
                        ExprKind::Var(n) => n.clone(),
                        _ => return Err(unsupported(self.pos(), "calling a computed value")),
                    };
                    let args = self.parse_args()?;
                    e = Expr {
                        kind: ExprKind::Call(name, args),
                        pos,
                    };
                    if matches!(self.peek(), Tok::LParen) {
                        return Err(unsupported(self.pos(), "calling a computed value"));
                    }
                }
                Tok::Dot => {
                    let dot = self.pos();
                    if let ExprKind::Var(base) = &e.kind {
                        if base == "stdio" {
                            if let Some(m @ ("print" | "println")) = self.word_at(1) {
                                let qualified = format!("stdio.{m}");
                                self.advance();
                                self.advance();
                                if *self.peek() != Tok::LParen {
                                    return Err(self.expected("'('"));
                                }
                                e = Expr {
                                    kind: ExprKind::Var(qualified),
                                    pos,
                                };
                                continue;
                            }
                        }
                    }
                    if matches!(&e.kind, ExprKind::Var(b) if b == "stdio") {
                        return Err(unsupported(dot, "stdio members other than print and println"));
                    }
                    self.advance();
                    let member = match self.peek().clone() {
                        Tok::Ident(m) if !is_reserved(&m) => m,
                        Tok::Ident(m) if m == "of"
                            && matches!(&e.kind, ExprKind::Var(base) if matches!(base.as_str(), "Map" | "Set" | "Record" | "Entry"))
                            && *self.peek_at(1) == Tok::LParen => m,
                        _ => return Err(self.expected("a member name after '.'")),
                    };
                    self.advance();
                    self.grow(1)?;
                    *chain += 1;
                    if *self.peek() == Tok::LParen {
                        let args = if member == "apply" { self.parse_immediate_apply_args()? } else { self.parse_args()? };
                        e = Expr {
                            kind: ExprKind::MethodCall(Box::new(e), member, args),
                            pos: dot,
                        };
                    } else {
                        e = Expr {
                            kind: ExprKind::Member(Box::new(e), member),
                            pos: dot,
                        };
                    }
                }
                Tok::LBracket => return Err(unsupported(self.pos(), "indexing")),
                Tok::Question if !self.question_opens_ternary() => {
                    let question = self.pos();
                    self.advance();
                    self.grow(1)?;
                    *chain += 1;
                    e = Expr { kind: ExprKind::Propagate(Box::new(e)), pos: question };
                }
                Tok::Question => break, // true ternary: parsed by parse_ternary

                _ => break,
            }
        }
        if let ExprKind::Var(n) = &e.kind {
            if n.contains('.') {
                return Err(self.expected("'('"));
            }
        }
        Ok(e)
    }

    /// Lambda annotations use a full type spelling before the slim arrow:
    /// `|n| : Result<int, Error> -> ...`. Unlike executable browser types,
    /// this syntax-only annotation admits generic and qualified names.
    fn parse_lambda_type(&mut self) -> R<String> {
        if self.depth >= MAX_LAMBDA_TYPE_DEPTH {
            return Err(Diagnostic::new(self.pos(), "E_NESTING",
                "lambda type nesting exceeds the safe compiler stack budget"));
        }
        self.enter()?;
        let result = (|| {
            let mut name = match self.peek().clone() {
                Tok::Ident(s) if !is_reserved(&s) || s == "void" => {
                    self.advance();
                    s
                }
                _ => return Err(self.expected("a lambda return type")),
            };
            while self.eat(&Tok::Dot) {
                // Namespace/module segments may be spelled like keywords
                // (e.g. my.types.Response). After '.', the token is never
                // parsed as a control-flow keyword.
                let part = match self.peek().clone() {
                    Tok::Ident(part) => { self.advance(); part }
                    _ => return Err(self.expected("a qualified type name")),
                };
                name.push('.');
                name.push_str(&part);
            }
            if self.eat(&Tok::Lt) {
                name.push('<');
                loop {
                    name.push_str(&self.parse_lambda_type()?);
                    if !self.eat(&Tok::Comma) { break; }
                    name.push(',');
                }
                self.expect(Tok::Gt, "'>' after lambda type arguments")?;
                name.push('>');
            }
            Ok(name)
        })();
        self.leave();
        result
    }

    /// `|[T] p, ..| [: R] -> expression | { block }` after `susp`/`suspends`.
    fn parse_susp_lambda(&mut self) -> R<ExprKind> {
        if self.lambda_nesting >= MAX_LAMBDA_NESTING {
            return Err(Diagnostic::new(self.pos(), "E_NESTING",
                "nested lambda expressions exceed the safe compiler stack budget"));
        }
        self.lambda_nesting += 1;
        let parsed = self.parse_susp_lambda_inner();
        self.lambda_nesting -= 1;
        parsed
    }

    fn parse_susp_lambda_inner(&mut self) -> R<ExprKind> {
        self.expect(Tok::Pipe, "'|' to start suspending lambda parameters")?;
        let mut params: Vec<(String, Option<Type>)> = Vec::new();
        if !self.eat(&Tok::Pipe) {
            loop {
                if params.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many lambda parameters"));
                }
                // Typed `T name` when two identifiers precede ',' or '|'.
                let typed = matches!(self.peek_at(1), Tok::Ident(_));
                let ty = if typed { Some(self.parse_type()?) } else { None };
                let (name, pos) = self.ident("a lambda parameter")?;
                if params.iter().any(|(n, _)| *n == name) {
                    return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("duplicate lambda parameter '{name}'")));
                }
                params.push((name, ty));
                if self.eat(&Tok::Pipe) { break; }
                self.expect(Tok::Comma, "',' or '|' after lambda parameter")?;
            }
        }
        let ret = if self.eat(&Tok::Colon) { Some(self.parse_type()?) } else { None };
        self.expect(Tok::Arrow, "'->' before the suspending lambda body")?;
        let body = if *self.peek() == Tok::LBrace {
            self.parse_block()?
        } else {
            let pos = self.pos();
            vec![Stmt::Return(Some(self.parse_expr()?), pos)]
        };
        Ok(ExprKind::SuspLambda { params, ret, body })
    }

    fn parse_lambda(&mut self) -> R<ExprKind> {
        if self.lambda_nesting >= MAX_LAMBDA_NESTING {
            return Err(Diagnostic::new(self.pos(), "E_NESTING",
                "nested lambda expressions exceed the safe compiler stack budget"));
        }
        self.lambda_nesting += 1;
        let parsed = self.parse_lambda_inner();
        self.lambda_nesting -= 1;
        parsed
    }

    fn parse_lambda_inner(&mut self) -> R<ExprKind> {
        // A leading arrow denotes a zero-parameter lambda. Consume it below
        // so all forms share body parsing and the same active depth counter.
        let nullary = *self.peek() == Tok::Arrow;
        if !nullary { self.expect(Tok::Pipe, "lambda parameter list")?; }
        let mut params = Vec::new();
        let mut parameter_types = Vec::new();
        if !nullary && !self.eat(&Tok::Pipe) {
            loop {
                if params.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many lambda parameters"));
                }
                // Name-first `name: T`, type-first `T name`, or inferred name.
                // Use the existing bounded type parser, preserving source types
                // for the callable checker rather than inferring over them.
                let (name, pos, ty) = if *self.peek_at(1) == Tok::Colon {
                    let (name, pos) = self.ident("a lambda parameter")?;
                    self.expect(Tok::Colon, "':' before lambda parameter type")?;
                    (name, pos, Some(self.parse_lambda_type()?))
                } else if matches!(self.peek_at(1), Tok::Ident(_)) {
                    let ty = self.parse_lambda_type()?;
                    let (name, pos) = self.ident("a lambda parameter")?;
                    (name, pos, Some(ty))
                } else {
                    let (name, pos) = self.ident("a lambda parameter")?;
                    (name, pos, None)
                };
                if params.contains(&name) {
                    return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("duplicate lambda parameter '{name}'")));
                }
                params.push(name);
                parameter_types.push(ty);
                if self.eat(&Tok::Pipe) { break; }
                self.expect(Tok::Comma, "',' or '|' after lambda parameter")?;
            }
        }
        let mut return_type = if self.eat(&Tok::Colon) {
            Some(self.parse_lambda_type()?)
        } else { None };
        if self.eat(&Tok::FatArrow) {
            if return_type.is_some() {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "use ':' rather than combining a return annotation with '=>'"));
            }
            return_type = Some(self.parse_lambda_type()?);
            self.expect(Tok::Arrow, "'->' after legacy '=>' return type")?;
        } else {
            self.expect(Tok::Arrow, "'->' after lambda parameters and optional return type")?;
            if return_type.is_none() && matches!(self.peek(), Tok::Ident(_)) {
                // Legacy braced form: |n| -> int { return n; }.
                // Roll back for an ordinary expression body, e.g. |n| -> n * 2.
                let checkpoint = (self.i, self.depth, self.height);
                let candidate = self.parse_lambda_type();
                match candidate {
                    Ok(candidate) if *self.peek() == Tok::LBrace => {
                        return_type = Some(candidate);
                    }
                    result => {
                        // Speculative type recognition must never change the
                        // parser state when the tokens actually start an
                        // expression. In particular, an interrupted recursive
                        // type parse can leave the nesting counters elevated.
                        (self.i, self.depth, self.height) = checkpoint;
                        if let Err(err) = result {
                            // Resource/recursion limits are security gates;
                            // never downgrade them to a different expression.
                            if err.code == "E_NESTING" || err.code == "E_SOURCE_LIMIT" {
                                return Err(err);
                            }
                        }
                    }
                }
            }
        }
        let body = if *self.peek() == Tok::LBrace {
            LambdaBody::Block(self.parse_block()?)
        } else if self.is_word("return") {
            // Unlike ordinary statements, a braceless lambda's return must
            // have a literal semicolon. A newline before the closing ')' does
            // not terminate this lambda body.
            let pos = self.pos();
            self.advance();
            let value = if *self.peek() == Tok::Semi {
                None
            } else {
                Some(self.parse_expr()?)
            };
            if !self.eat(&Tok::Semi) {
                return Err(Diagnostic::new(self.pos(), "E_SEMICOLON",
                    "a braceless lambda return requires ';' before its closing delimiter"));
            }
            LambdaBody::Statement(Box::new(Stmt::Return(value, pos)))
        } else {
            LambdaBody::Expression(Box::new(self.parse_expr()?))
        };
        Ok(ExprKind::Lambda { parameter_types, params, return_type, body })
    }

    fn parse_array_literal(&mut self) -> R<ExprKind> {
        self.expect(Tok::LBracket, "'['")?;
        let mut items = Vec::new();
        if !self.eat(&Tok::RBracket) {
            loop {
                if items.len() >= 1024 {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "array literal exceeds 1024 elements"));
                }
                items.push(self.parse_expr()?);
                if !self.eat(&Tok::Comma) { break; }
                if *self.peek() == Tok::RBracket { break; }
            }
            self.expect(Tok::RBracket, "']' after array items")?;
        }
        Ok(ExprKind::Array(items))
    }

    fn parse_primary(&mut self) -> R<Expr> {
        let pos = self.pos();
        let t = self.peek().clone();
        let kind = match t {
            Tok::Int(v) => {
                self.advance();
                ExprKind::Int(v)
            }
            Tok::Str(s) => {
                self.advance();
                ExprKind::Str(s)
            }
            Tok::Float(bits) => {
                self.advance();
                ExprKind::Float(bits)
            }
            Tok::Duration(ms) => {
                self.advance();
                ExprKind::Duration(ms)
            }
            Tok::LParen => {
                self.advance();
                // Parenthesized *value* expressions reset the condition
                // grammar, distinguishing (flags | mask) eq expected from the
                // legacy unparenthesized condition separator: a | b.
                // Parentheses establish a new expression boundary, so a
                // deliberate `(value : T)` remains legal even as a ternary arm.
                let old = self.ascription_colon;
                self.ascription_colon = true;
                let inner = self.parse_bare_root(true);
                self.ascription_colon = old;
                let inner = inner?;
                if *self.peek() == Tok::Comma {
                    return Err(unsupported(self.pos(), "tuples"));
                }
                self.expect(Tok::RParen, "')'")?;
                return Ok(Expr { kind: inner.kind, pos });
            }
            Tok::Ident(s) => match s.as_str() {
                w if w.starts_with(SIGNED_TUPLE_CANDIDATE) => {
                    let shape = &w[SIGNED_TUPLE_CANDIDATE.len()..];
                    self.advance();
                    self.expect(Tok::LParen, "signed Tuple candidate")?;
                    let start = self.i;
                    let old = self.ascription_colon;
                    self.ascription_colon = true;
                    let candidate = self.parse_bare_root(true);
                    self.ascription_colon = old;
                    let candidate = candidate?;
                    let end = self.i;
                    self.expect(Tok::RParen, "closing signed Tuple candidate")?;
                    let ExprKind::MethodCall(receiver, member, mut args) = candidate.kind else {
                        return Err(Diagnostic::new(pos, "E_SYNTAX", "invalid signed Tuple candidate"));
                    };
                    if member != "$atto_bare_call" {
                        return Err(Diagnostic::new(pos, "E_SYNTAX", "invalid signed Tuple candidate marker"));
                    }
                    if let Some(ordinary) = self.signed_member_alternative(start, end, Some((shape, pos))) {
                        args.insert(0, ordinary);
                        ExprKind::MethodCall(receiver, SIGNED_BARE_CALL.into(), args)
                    } else {
                        ExprKind::MethodCall(receiver, member, args)
                    }
                }
                "borrow_mut" if *self.peek_at(1) == Tok::Bang => {
                    return Err(Diagnostic::new(pos, "E_SYNTAX", "use 'borrow! mut owner', not 'borrow_mut! owner'"));
                }
                "true" => {
                    self.advance();
                    ExprKind::Bool(true)
                }
                "false" => {
                    self.advance();
                    ExprKind::Bool(false)
                }
                "null" => return Err(Diagnostic::new(pos, "E_NULL", "AttoLang has no null value; use Option<T>")),
                "self" => {
                    if self.state_method {
                        return Err(Diagnostic::new(pos, "E_STATE_ACCESS",
                            "state fields are sealed; use a critical state lease"));
                    }
                    self.advance();
                    ExprKind::SelfRef
                }
                "handle_state" if self.state_method => self.parse_state_critical_read()?,
                "new" => {
                    self.advance();
                    let (class, _) = self.ident("a class name after 'new'")?;
                    if *self.peek() == Tok::Lt {
                        return Err(unsupported(self.pos(), "generic class instantiation"));
                    }
                    if *self.peek() != Tok::LParen {
                        return Err(self.expected("'(' after the class name"));
                    }
                    let args = self.parse_args()?;
                    ExprKind::New(class, args)
                }
                "spawn" => {
                    self.advance();
                    // Anonymous actor definitions require capture verification and
                    // sealed AOT lowering. Never reinterpret them as named spawns.
                    if self.is_word("actor") || ["serial", "shared", "isolated", "untrusted", "durable", "persistent"].iter().any(|word| self.is_word(word)) && *self.peek_at(1) != Tok::LParen {
                        return Err(Diagnostic::new(
                            self.pos(),
                            "E_ANONYMOUS_ACTOR_UNSUPPORTED",
                            "anonymous actor spawn requires verified capture and AOT actor lowering",
                        ));
                    }
                    let (actor, _) = self.ident("an actor name after 'spawn'")?;
                    self.expect(Tok::LParen, "'(' after the actor name")?;
                    if *self.peek() != Tok::RParen {
                        return Err(Diagnostic::new(
                            self.pos(),
                            "E_ACTOR",
                            format!(
                                "actor '{actor}' does not accept constructor/startup arguments; initialize actor-local state with fields"
                            ),
                        ));
                    }
                    self.advance();
                    ExprKind::Spawn(actor)
                }
                "nb" if self.word_at(1) == Some("select")
                    || (*self.peek_at(1) == Tok::Minus && self.word_at(2) == Some("select")) => {
                    return Err(Diagnostic::new(pos, "E_SELECT_RETIRED",
                        "'nb select' is retired; use 'select' or 'await select'"))
                }
                "await" | "nb" | "super" | "match" | "maybe" | "select" | "readch" | "writech" | "obj" | "arr" | "typeof" => {
                    return Err(unsupported(pos, &format!("'{s}' expressions")))
                }
                w if is_reserved(w) => {
                    return Err(Diagnostic::new(
                        pos,
                        "E_SYNTAX",
                        format!("expected an expression, found keyword '{w}'"),
                    ))
                }
                _ if self.state_binder.as_deref() == Some(s.as_str()) => {
                    if *self.peek_at(1) != Tok::Dot {
                        return Err(Diagnostic::new(pos, "E_ESCAPE",
                            "state borrow cannot escape or be passed by value"));
                    }
                    self.advance();
                    ExprKind::SelfRef
                }
                _ => {
                    self.advance();
                    if *self.peek() == Tok::Lt && self.looks_generic() {
                        return Err(unsupported(self.pos(), "generic calls"));
                    }
                    ExprKind::Var(s)
                }
            },
            Tok::Pipe | Tok::Arrow => self.parse_lambda()?,
            Tok::LBracket => self.parse_array_literal()?,
            Tok::LBrace => return Err(unsupported(pos, "record literals")),
            _ => return Err(self.expected("an expression")),
        };
        Ok(Expr { kind, pos })
    }

    /// `f<int>(..)` heuristic: `<` Type `>` `(`.
    fn looks_generic(&self) -> bool {
        matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Gt && *self.peek_at(3) == Tok::LParen
    }
}

fn incr(name: String, pos: Pos, op: BinOp) -> Stmt {
    let var = Expr {
        kind: ExprKind::Var(name.clone()),
        pos,
    };
    let one = Expr {
        kind: ExprKind::Int(Some(1)),
        pos,
    };
    Stmt::Assign {
        name,
        value: Expr {
            kind: ExprKind::Binary(op, Box::new(var), Box::new(one)),
            pos,
        },
        pos,
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) => format!("'{s}'"),
        Tok::Int(_) => "an integer".into(),
        Tok::Str(_) => "a string".into(),
        Tok::Eof => "end of input".into(),
        other => {
            let s = match other {
                Tok::LParen => "(",
                Tok::RParen => ")",
                Tok::LBrace => "{",
                Tok::RBrace => "}",
                Tok::LBracket => "[",
                Tok::RBracket => "]",
                Tok::Semi => ";",
                Tok::Comma => ",",
                Tok::Colon => ":",
                Tok::ColonColon => "::",
                Tok::Arrow => "->",
                Tok::LeftArrow => "<-",
                Tok::FatArrow => "=>",
                Tok::Dot => ".",
                Tok::Assign => "=",
                Tok::EqEq => "==",
                Tok::NotEq => "!=",
                Tok::Lt => "<",
                Tok::Le => "<=",
                Tok::Gt => ">",
                Tok::Ge => ">=",
                Tok::Plus => "+",
                Tok::PlusPlus => "++",
                Tok::PlusAssign => "+=",
                Tok::Minus => "-",
                Tok::MinusMinus => "--",
                Tok::Star => "*",
                Tok::YieldStar => "yield*",
                Tok::Slash => "/",
                Tok::Bang => "!",
                Tok::Question => "?",
                Tok::Pipe => "|",
                Tok::PipeGt => "|>",
                Tok::PipeLt => "<|",
                Tok::Amp => "&",
                Tok::Caret => "^",
                Tok::Tilde => "~",
                Tok::At => "@",
                _ => "?",
            };
            format!("'{s}'")
        }
    }
}
