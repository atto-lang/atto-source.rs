//! Recursive-descent parser for the browser AttoLang subset.
//!
//! The grammar follows `docs/grammar.ebnf` (Oreslang v0.6) in the Java
//! reference compiler and spec chapter 16. Constructs outside the admitted
//! subset are recognised and rejected with `E_UNSUPPORTED` rather than being
//! mis-parsed or silently approximated.

pub(crate) mod attached_options;
use attached_options::SlotDefaults;
mod sequence;
mod virtual_scalar;
mod named_line;
mod callable_alias;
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

/// Callable-body grammar compatibility mode. Legacy is the default for
/// existing source; the strict :: selector is *opt-in* via compiler APIs/CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageVersion {
    Legacy = 1,
    Explicit = 2,
}

impl LanguageVersion {
    pub fn from_number(number: u32) -> Option<Self> {
        match number {
            1 => Some(Self::Legacy),
            2 => Some(Self::Explicit),
            _ => None,
        }
    }
}

pub const MAX_DEPTH: u32 = 128;
/// Guard the much heavier recursive lambda-type / lambda-body frames on
/// small Rust test-worker stacks before generic parser depth is exhausted.
const MAX_LAMBDA_TYPE_DEPTH: u32 = 48;
// The expanded expression precedence stack can exhaust a default debug
// test-worker stack well before 32 nested lambda bodies. Keep a conservative
// backend-local bound, shared by ordinary and suspending lambdas.
const MAX_LAMBDA_NESTING: u32 = 8;
pub const MAX_FUNCS: usize = 1024;
pub const MAX_PARAMS: usize = 32;
/// Members (fields, methods, constructor, receive) in one class or actor,
/// and variants in one enum.
pub const MAX_MEMBERS: usize = 256;
/// Enums with written type arguments in one source.
const MAX_ENUM_TYPES: usize = 4096;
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
    "sync",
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
    "ifnot",
    "unless",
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
    "serial",
    "shared",
    "untrusted",
    "spawn",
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
    "serial",
    "shared",
    "untrusted",
    "define",
    "import",
    "async",
    "sync",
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

// Nominal admission runs before parser lowering. Share the exact type vocabulary.
pub(crate) fn is_builtin_type_word(name: &str) -> bool {
    matches!(name, "int" | "bool" | "boolean" | "void" | "float" | "f64" | "string" | "String" | "fnc")
        || UNSUPPORTED_TYPES.contains(&name)
        || is_unlowered_ownership_intrinsic(name)
}

// Temporary syntax marker, consumed only by checked static callable lowering.
pub(crate) const APPLY_TUPLE_LITERAL_NAME: &str = "$atto_apply_tuple_literal";
// Alternating static string labels and expression operands; consumed only by checked callable lowering.
pub(crate) const APPLY_RECORD_LITERAL_NAME: &str = "$atto_apply_record_literal";
// Internal binding name cannot be lexed from source.
pub(crate) const SCALAR_SET_TEMP_PREFIX: &str = "$atto_set_value_";
const NESTED_SET_MARKER: &str = "$atto_nested_set";

// Shared with Tuple preprocessing: the token boundary rule must never
// disagree about which commas belong to a grouped bare invocation.
// Signed operands are handled by the separate receiver-aware follow-up.
// Do not intercept ordinary numeric member arithmetic in this slice.
pub(crate) const SIGNED_BARE_CALL: &str = "$atto_signed_bare_call";
pub(crate) const SIGNED_TUPLE_CANDIDATE: &str = "$atto_signed_tuple:";
pub(crate) fn bare_call_operand_start(tokens: &[Token]) -> bool {
    let [member, first, ..] = tokens else { return false; };
    let Tok::Ident(name) = &member.tok else { return false; };
    // `not ready` negates: it is no call of a function `not`.
    if is_reserved(name) || matches!(name.as_str(), "do" | "not") || name.ends_with('!') || first.pos.line < member.pos.line
        || (first.pos.line != member.pos.line && matches!(&first.tok, Tok::Ident(n) if n != "true" && n != "false"))
        || (first.pos.line == member.pos.line
            && first.pos.col <= member.pos.col.saturating_add(name.chars().count() as u32)) {
        return false;
    }
    // `Poll.Pending with <T=int>` is a variant, not a call.
    if matches!((&first.tok, tokens.get(2).map(|t| &t.tok)), (Tok::Ident(word), Some(Tok::Lt)) if word == "with") {
        return false;
    }
    match &first.tok {
        Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Duration(_) => true,
        Tok::Minus | Tok::Plus => name == "call" && first.pos.line == member.pos.line,
        Tok::Ident(n) => matches!(n.as_str(), "true" | "false" | "new" | "self" |
            "borrow" | "copy" | "take" | "share" | "freeze" | "weak" | "pin" | "drop" | "mut")
            || (!is_reserved(n) && !matches!(n.as_str(), "ashr" | "eq" | "neq" | "is" | "as" | "matches" | "and" | "or" | "xor")),
        _ => false,
    }
}

// A following identifier can start a new statement. Literal arguments
// support line breaks, and only .call can introduce signed alternatives.
pub(crate) fn bare_direct_operand_start(tokens: &[Token]) -> bool {
    bare_call_operand_start(tokens)
        && !matches!(tokens[1].tok, Tok::Minus | Tok::Plus)
}

pub(crate) fn bare_receiver(name: &str, member: bool) -> bool {
    (member && name == "self") || (!is_reserved(name) && name != "not" && !name.ends_with('!'))
}

pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}

/// Constructor delegation targets by constructor, and their certified ranks.
type DelegationPlan = (Vec<Option<usize>>, Vec<u8>);

#[derive(Clone, Copy)]
enum NamedPatternTemplate {
    Closed(i128, i128),
    Exact, Between, Below, Above, AtMost, AtLeast,
}

/// Resolved graph metadata for inspection only. This is not executable MIR.
#[derive(Clone, Debug)]
pub struct FlatActorMachine {
    pub pos: Pos,
    pub initial: usize,
    pub nodes: Vec<FlatMachineNode>,
}

#[derive(Clone, Debug)]
pub struct FlatMachineNode {
    pub name: String,
    pub terminal: bool,
    pub transitions: Vec<(String, usize)>,
}

/// Graph-local ordinal event slots, never a nominal event or durable identity.
#[derive(Clone, Debug)]
pub struct FlatMachineTable {
    initial: usize,
    names: Vec<String>,
    events: Vec<String>,
    rows: Vec<(bool, Vec<(usize, usize)>)>,
}

impl FlatActorMachine {
    pub fn transition_table(&self) -> R<FlatMachineTable> {
        use std::collections::{BTreeMap, BTreeSet};
        let reject = |reason| Diagnostic::new(self.pos, "E_MACHINE_TABLE", reason);
        let n = self.nodes.len();
        if n == 0 || n > MAX_MEMBERS || self.initial >= n {
            return Err(reject("node bound or initial index"));
        }
        let mut names = Vec::<String>::new();
        let mut events = BTreeSet::<String>::new();
        let mut count = 0;
        for node in &self.nodes {
            if node.name.is_empty() || names.last().is_some_and(|p| p >= &node.name) {
                return Err(reject("node name or order"));
            }
            names.push(node.name.clone());
            if node.terminal != node.transitions.is_empty() {
                return Err(reject("only terminal states may have no outgoing edges"));
            }
            let mut prev: Option<&str> = None;
            for (event, target) in &node.transitions {
                count += 1;
                if count > MAX_MEMBERS || event.is_empty() || prev.is_some_and(|p| p >= event.as_str()) || *target >= n {
                    return Err(reject("edge bound, name, order or target"));
                }
                events.insert(event.clone());
                prev = Some(event.as_str());
            }
        }
        let mut seen = vec![false; n];
        let mut pending = vec![self.initial];
        while let Some(node) = pending.pop() {
            if seen[node] { continue; }
            seen[node] = true;
            pending.extend(self.nodes[node].transitions.iter().map(|(_, target)| *target));
        }
        if seen.iter().any(|v| !v) {
            return Err(reject("unreachable node"));
        }
        let events: Vec<String> = events.into_iter().collect();
        let slots: BTreeMap<&str, usize> = events.iter().enumerate().map(|(i, e)| (e.as_str(), i)).collect();
        let rows = self.nodes.iter().map(|node| (node.terminal, node.transitions.iter()
            .map(|(event, target)| (slots[event.as_str()], *target)).collect())).collect();
        Ok(FlatMachineTable { initial: self.initial, names, events, rows })
    }
}

impl FlatMachineTable {
    pub fn initial(&self) -> usize { self.initial }
    pub fn names(&self) -> &[String] { &self.names }
    pub fn events(&self) -> &[String] { &self.events }
    pub fn terminal(&self, node: usize) -> Option<bool> { self.rows.get(node).map(|row| row.0) }
    /// Pure lookup, not actor admission or mutation.
    pub fn successor(&self, node: usize, slot: usize) -> Option<Option<usize>> {
        if slot >= self.events.len() { return None; }
        let (_, transitions) = self.rows.get(node)?;
        Some(transitions.iter().find(|(event, _)| *event == slot).map(|(_, target)| *target))
    }
}

/// File-local declaration indices only. Not a message ABI or a type-checker proof.
#[derive(Clone, Debug)]
pub struct NominalMachineInspection {
    pub actor: String,
    pub declarations: Vec<String>,
    pub declaration_ids: Vec<usize>,
    /// Indices into the production checker's source-order class table; never wire IDs.
    pub checker_class_ids: Vec<u32>,
    pub table: FlatMachineTable,
}

/// Actor-local declarations kept separate from legacy executable fields.
#[derive(Clone, Debug)]
pub struct ActorMachineInspection {
    pub actor: String,
    pub storage: Option<Vec<Field>>,
    pub machine: Option<FlatActorMachine>,
}

/// An actor written inside a spawn expression is called this and a number.
const INLINE_ACTOR: &str = "$inline_actor_";

pub(crate) fn is_inline_actor(name: &str) -> bool { name.starts_with(INLINE_ACTOR) }

/// The program does not contain that name, so a message does not either.
pub(crate) fn without_inline_actor_names(mut error: Diagnostic) -> Diagnostic {
    while let Some(at) = error.message.find(INLINE_ACTOR) {
        let digits = error.message[at + INLINE_ACTOR.len()..].bytes().take_while(u8::is_ascii_digit).count();
        let (mut from, mut to) = (at, at + INLINE_ACTOR.len() + digits);
        let (before, after) = (&error.message[..from], &error.message[to..]);
        let written = if after.starts_with('.') {
            to += 1;
            ""
        } else if after.starts_with('\'') && before.ends_with("actor '") {
            from -= "actor '".len();
            to += 1;
            "this inline actor"
        } else {
            "inline actor"
        };
        error.message.replace_range(from..to, written);
    }
    error
}

#[derive(Clone)]
pub struct Parser {
    language_version: LanguageVersion,
    toks: Vec<Token>,
    i: usize,
    depth: u32,
    /// Height of the tree path being built; see [`MAX_TREE_HEIGHT`].
    height: u32,
    /// Nonzero while parsing an if/while condition head, where `,` and `|` are
    /// boolean AND / OR (spec chapter 16).
    cond: u32,
    /// Exact token index of a standalone match subject's closing single bar.
    /// Recursive ternary parsing is not a grouping boundary.
    delimited_match_end: Option<usize>,
    /// A ternary's middle arm must leave ':' to its ternary separator.
    ascription_colon: bool,
    /// Explicit lambda nesting is independently bounded to avoid stack
    /// exhaustion before generic parser recursion counters can fire.
    lambda_nesting: u32,
    sequence_depth: u32,
    type_depth: u32,
    callable_aliases: std::collections::BTreeMap<String, Type>,
    /// Spellings of user type references, see `Type::Named`.
    type_names: Vec<(String, Pos)>,
    // Closed file-prefix scalar denotations, no nominal or generic erasure.
    scalar_denotations: std::collections::BTreeMap<String, (Type, Pos)>,
    denotation_targets: std::collections::BTreeMap<String, (String, Pos)>,
    /// Canonically interned nominal Array<T, layout=...> type parameters.
    array_types: Vec<ArrayType>,
    scalar_arrays: u8,
    /// The `Program::pairs` bits of the pairs read so far.
    pairs: u8,
    /// Whether this source declares its own type called Pair.
    own_pair: bool,
    has_array_literal: bool,
    /// Canonical ordinary-AST Result<Ok,Err> type applications, not backend erasure.
    generic_results: Vec<GenericResultType>,
    enum_types: Vec<EnumType>,
    /// The enums of this source that have type parameters.
    generic_enums: std::collections::BTreeSet<String>,
    /// Scope of an explicit generator function body.
    in_generator: bool,
    /// Parsing the body of a top-level susp/suspends callable.
    in_suspending: bool,
    /// Only the outer Erlang-style callable sequence accepts commas as
    /// statement terminators. Nested C blocks keep their own grammar.
    erlang_body: bool,
    // The nearest statement sequence owns a keyword conditional delimiter.
    keyword_if_arm: bool,
    /// Nesting of keyword-delimited ifs for ownership of a following 'else'.
    keyword_if_depth: u32,
    state_method: bool,
    /// What the callable being read declares after `using`: state.read, state.write.
    state_effects: Option<(bool, bool)>,
    /// Parsing an actor's members, where self.handle_state(...) is compiler-owned.
    in_actor: bool,
    /// Parsing an extension method, whose `self` is its first parameter.
    in_extension: bool,
    state_binder: Option<String>,
    inspect_machines: bool,
    machine_inspections: Vec<ActorMachineInspection>,
    struct_target: bool,
    has_named_calls: bool,
    scalar_vars: Vec<(String, Type, bool)>,
    scalar_owners: std::collections::BTreeSet<String>,
    struct_value_bindings: Option<Vec<Pos>>,
    // Compiler-private closed named scalar stages, lifted after source declarations.
    named_stage_allowed: bool,
    named_stage_helpers: Vec<Func>,
    /// Actors written inside a spawn expression, added after the source declarations.
    /// With the token each starts at; positions can repeat in linked files.
    inline_actors: Vec<(usize, ActorDecl)>,
    pattern_constants: std::collections::BTreeMap<String, (bool, Pattern)>,
    named_pattern_enums: std::collections::BTreeMap<String, std::collections::BTreeMap<String, NamedPatternTemplate>>,
    pattern_array_elements: std::collections::BTreeMap<String, Vec<Pattern>>,
    pattern_name_uses: std::collections::BTreeSet<usize>,
    pattern_type_spellings: std::collections::BTreeMap<String, Pos>,
    pattern_type_aliases: std::collections::BTreeMap<String, Vec<Type>>,
    pattern_alias_uses: std::collections::BTreeSet<usize>,
    // Enabled only while reading an ordinary direct binding/return expression.
    nested_set_enabled: bool,
    nested_set_seen: usize,
    implicit_local_loan_profile: bool,
    signed_alternative_budget: usize,
    signed_alternative_depth: u8,
    warnings: Vec<Diagnostic>,
    // Prior, file-local public-field scalar constructors proven to be bijective.
    contextual_new_fields: std::collections::BTreeMap<String, Vec<(String, Type)>>,
    // Ordered temporaries a contextual new needs before its own statement.
    contextual_new_prefix: Option<Vec<Stmt>>,
    // Opt-in host exporter provenance; never needed for guest lowering.
    return_clause_sites: Option<Vec<ReturnClauseSite>>,
}

#[derive(Clone, Debug)]
pub(crate) struct ReturnClauseSite {
    pub name: String,
    pub spelling: &'static str,
    pub clause_start: Pos,
    pub type_start: Pos,
    pub type_text: &'static str,
    pub body_start: Pos,
    pub body_close: Pos,
}

struct TypeFirstField {
    field: Field,
    /// `T name: e` (class field spelling) rather than `T name = e`.
    init_was_colon: bool,
}

/// A receiver written in a method header. `alias` is its name when not `self`.
struct WrittenReceiver {
    mutable: bool,
    alias: Option<String>,
}

/// Canonical name/return spelling after parsing any callable header.
/// Keep result inference and body-style markers explicit instead of an
/// eight-tuple that can be destructured in the wrong order.
struct CallableHeader {
    name: String,
    pos: Pos,
    receiver: Option<WrittenReceiver>,
    params: Vec<Param>,
    ret: Type,
    infer: bool,
    arrow_type: bool,
    colon_type: bool,
    return_first: bool,
}

pub(crate) const STRUCT_SHAPE_PREFIX: &str = "\0struct_shape:";
pub(crate) const STRUCT_MAKE_PREFIX: &str = "\0struct_make:";
/// Parse-only nominal struct target; never lowered as an identity-bearing class.
#[derive(Clone, Debug)]
pub struct StructWithTarget {
    pub name: String,
    pub pos: Pos,
    pub fields: Vec<(String, Type)>,
    pub constructors: Vec<(bool, Constructor)>,
    pub(crate) delegations: Vec<Option<Vec<Expr>>>,
    // Preserve holes so named calls can skip a default before a required formal.
    pub(crate) ctor_defaults: Vec<SlotDefaults>,
    pub(crate) method_defaults: Vec<SlotDefaults>,
    pub methods: Vec<Method>,
    pub mutable_methods: Vec<usize>,
}

/// All candidates already match the explicitly supplied types. Only a fully
/// supplied signature outranks another. Never break ties by declaration order.
pub(crate) fn attached_overload<T>(
    candidates: impl IntoIterator<Item = (T, bool)>, pos: Pos, kind: &str,
) -> R<Option<T>> {
    let mut exact = None;
    let mut omitted = None;
    let mut tied = false;
    for (candidate, complete) in candidates {
        if complete {
            if exact.replace(candidate).is_some() {
                // Duplicates are rejected at declaration time. A supplied
                // None can match distinct fully supplied Option signatures.
                return Err(Diagnostic::new(pos, "E_AMBIGUOUS", format!("ambiguous {kind} overload")));
            }
        } else if omitted.replace(candidate).is_some() {
            tied = true;
        }
    }
    if exact.is_none() && tied {
        return Err(Diagnostic::new(pos, "E_AMBIGUOUS", format!("ambiguous {kind} overload")));
    }
    Ok(exact.or(omitted))
}

// A label is private syntax metadata, never a source-callable function.
const STRUCT_HOLE: &str = "\0attached_hole";
pub(crate) const STRUCT_LABEL: &str = "\0attached_arg:";
pub(crate) fn supplied_value(arg: &Expr) -> &Expr {
    match &arg.kind {
        ExprKind::Call(marker, args) if marker.starts_with(STRUCT_LABEL) => &args[0],
        _ => arg,
    }
}

// Keep this permutation in lexical order, not formal order. Resolve labels
// over the entire family before filtering on argument count or type.
pub(crate) fn supplied_slots<'a>(
    args: &[Expr], family: impl Iterator<Item = &'a [Param]>, pos: Pos,
) -> R<Vec<usize>> {
    if args.iter().all(|a| !matches!(&a.kind, ExprKind::Call(m, _) if m.starts_with(STRUCT_LABEL))) {
        return Ok((0..args.len()).collect());
    }
    let mut labels: Vec<&str> = Vec::new();
    for params in family {
        for (i, p) in params.iter().enumerate() {
            if i == labels.len() { labels.push(&p.name); }
            else if labels[i] != p.name {
                return Err(Diagnostic::new(pos, "E_ARGUMENT_LABEL", "inconsistent labels across overloads"));
            }
        }
    }
    let mut slots = Vec::new();
    let mut named = false;
    for (i, arg) in args.iter().enumerate() {
        let label = match &arg.kind {
            ExprKind::Call(m, _) => m.strip_prefix(STRUCT_LABEL),
            _ => None,
        };
        let slot = if let Some(label) = label {
            named = true;
            labels.iter().position(|&s| s == label).ok_or_else(||
                Diagnostic::new(arg.pos, "E_ARGUMENT_LABEL", "unknown label"))?
        } else {
            if named { return Err(Diagnostic::new(arg.pos, "E_SYNTAX", "positional after named argument")); }
            i
        };
        if slots.contains(&slot) {
            return Err(Diagnostic::new(arg.pos, "E_DUPLICATE", "duplicate argument"));
        }
        slots.push(slot);
    }
    Ok(slots)
}

// Validate labels and duplicates before removing holes. Retain the original
// argument count as a lower bound on candidate width, including trailing holes.
// A local or formal named omit or _ remains an ordinary argument.
pub(crate) fn attached_arguments<'a, 'p>(
    args: &'a [Expr], family: impl Iterator<Item = &'p [Param]>, pos: Pos,
    bound: impl Fn(&str) -> bool,
) -> R<(Vec<usize>, Vec<&'a Expr>)> {
    let slots = supplied_slots(args, family, pos)?;
    let mut supplied = Vec::new();
    let mut values = Vec::new();
    for (slot, arg) in slots.into_iter().zip(args) {
        let value = supplied_value(arg);
        let value = match &value.kind {
            ExprKind::Call(marker, inner) if marker == STRUCT_HOLE => {
                let [var @ Expr { kind: ExprKind::Var(name), .. }] = inner.as_slice() else {
                    return Err(Diagnostic::new(arg.pos, "E_SYNTAX", "invalid omission marker"));
                };
                if !bound(name) {
                    if matches!(&arg.kind, ExprKind::Call(m, _) if m.starts_with(STRUCT_LABEL)) {
                        return Err(Diagnostic::new(arg.pos, "E_ARGUMENT_LABEL", "named omission payload"));
                    }
                    continue;
                }
                var
            }
            _ => value,
        };
        supplied.push(slot);
        values.push(value);
    }
    Ok((supplied, values))
}

pub(crate) fn omitted_slots(slots: &[usize], count: usize, defaults: &SlotDefaults) -> Option<Vec<usize>> {
    if count > MAX_PARAMS || defaults.values.keys().any(|&slot| slot >= count) { return None; }
    let mut supplied = [false; MAX_PARAMS];
    for &slot in slots {
        if slot >= count || supplied[slot] { return None; }
        supplied[slot] = true;
    }
    let mut missing = Vec::new();
    for (slot, present) in supplied[..count].iter().enumerate() {
        if !present {
            defaults.values.get(&slot)?;
            missing.push(slot);
        }
    }
    Some(missing)
}

impl StructWithTarget {
    /// The experimental attached-value guest profile admits only literal or
    /// immutable scalar parameter arguments. No nominal flattening, self reads,
    /// computed expressions or effects are admitted on a delegation edge.
    pub(crate) fn delegation_plan(&self) -> R<Option<DelegationPlan>> {
        use crate::constructor_delegation_rank::{certify, validate, MAX_CONSTRUCTORS};
        let invalid = || Diagnostic::new(self.pos, "E_STRUCT_INIT", "invalid or cyclic scalar constructor delegation");
        if self.delegations.len() != self.constructors.len() { return Err(invalid()); }
        if self.delegations.iter().all(Option::is_none) { return Ok(None); }
        if self.constructors.len() > MAX_CONSTRUCTORS {
            return Err(Diagnostic::new(self.pos, "E_SOURCE_LIMIT", "scalar delegation constructor family exceeds rank certificate limit"));
        }
        if self.fields.iter().any(|(_, ty)| !matches!(ty, Type::Int | Type::Bool))
            || self.constructors.iter().any(|(_, c)| c.params.iter().any(|p| p.mutable || !matches!(p.ty, Type::Int | Type::Bool))) {
            return Err(invalid());
        }
        let mut edges = Vec::with_capacity(self.constructors.len());
        for (i, args) in self.delegations.iter().enumerate() {
            let ctor = &self.constructors[i].1;
            let Some(args) = args else {
                let physical = self.ctor_defaults[i].physical(&ctor.params, ctor.pos)?;
                Parser::prove_struct_constructor(&self.fields, &physical, &ctor.body, ctor.pos)?;
                edges.push(None);
                continue;
            };
            if !ctor.body.is_empty() { return Err(invalid()); }
            let (target, _) = self.delegation_edge(i, args)?;
            edges.push(Some(target));
        }
        let ranks = certify(&edges).map_err(|_| invalid())?;
        validate(&edges, &ranks).map_err(|_| invalid())?;
        Ok(Some((edges, ranks)))
    }
}

/// Members collected from a class or actor body.
#[derive(Default)]
struct Members {
    fields: Vec<Field>,
    ctor: Option<Constructor>,
    methods: Vec<Method>,
    receive: Option<Receive>,
    persistence_hooks: Vec<ActorPersistenceHook>,
    machine: Option<FlatActorMachine>,
    storage: Option<(Pos, Vec<Field>)>,
}

type R<T> = Result<T, Diagnostic>;

fn unsupported(pos: Pos, what: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_UNSUPPORTED", format!("{what} is not supported by the browser compiler yet"))
}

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

/// Conservative guard proof (atto-spec chapter 29): every failure path must
/// return from the enclosing callable, or break/continue a loop around the
/// guard. A jump inside a nested loop never counts, because loops are not
/// searched here. An if without else, or a match without exhaustiveness
/// evidence, can fall through. The typed checker checks the return's type and
/// rejects a jump with no enclosing loop.
fn guard_failure_exits(stmts: &[Stmt]) -> bool {
    match stmts.last() {
        Some(Stmt::Return(..) | Stmt::Break(..) | Stmt::Continue(..)) => true,
        Some(Stmt::Block(inner) | Stmt::UsingTelemetry { body: inner, .. }) =>
            guard_failure_exits(inner),
        Some(Stmt::If { arms, otherwise: Some(other), .. }) =>
            !arms.is_empty()
                && arms.iter().all(|(_, branch)| guard_failure_exits(branch))
                && guard_failure_exits(other),
        _ => false,
    }
}

/// A throw/raise is never a guard exit and cannot be hidden by a trailing
/// return, including from nested arms. Statements after a break/continue in the
/// same block are unreachable and also rejected. Guard lowering must fail closed.
fn guard_has_invalid_exit(stmts: &[Stmt]) -> bool {
    stmts.iter().enumerate().any(|(i, stmt)| match stmt {
        Stmt::Throw(..) | Stmt::Raise(..) => true,
        Stmt::Break(..) | Stmt::Continue(..) => i + 1 != stmts.len(),
        Stmt::Block(body) | Stmt::StateWrite { body, .. } | Stmt::UsingTelemetry { body, .. }
        | Stmt::While { body, .. } | Stmt::Loop { body, .. }
        | Stmt::ForIn { body, .. } | Stmt::Defer { body, .. }
        | Stmt::Recover { body, .. } =>
            guard_has_invalid_exit(body),
        Stmt::For { init, update, body, .. } =>
            guard_has_invalid_exit(body)
                || init.as_ref().is_some_and(|s| guard_has_invalid_exit(std::slice::from_ref(s.as_ref())))
                || update.as_ref().is_some_and(|s| guard_has_invalid_exit(std::slice::from_ref(s.as_ref()))),
        Stmt::Try { body, catch, finally, .. } =>
            guard_has_invalid_exit(body)
                || catch.as_ref().is_some_and(|(_, b)| guard_has_invalid_exit(b))
                || finally.as_ref().is_some_and(|b| guard_has_invalid_exit(b)),
        Stmt::If { arms, otherwise, .. } =>
            arms.iter().any(|(_, b)| guard_has_invalid_exit(b))
                || otherwise.as_ref().is_some_and(|b| guard_has_invalid_exit(b)),
        Stmt::Match { arms, .. } =>
            arms.iter().any(|arm| guard_has_invalid_exit(&arm.body)),
        _ => false,
    })
}

/// Whether evaluating this index a second time changes nothing.
fn reads_twice(index: &Expr) -> bool {
    match &index.kind {
        ExprKind::Int(_) | ExprKind::Var(_) => true,
        ExprKind::Unary(_, a) | ExprKind::Member(a, _) => reads_twice(a),
        ExprKind::Binary(_, a, b) => reads_twice(a) && reads_twice(b),
        _ => false,
    }
}

impl Parser {
    pub fn new(toks: Vec<Token>) -> Self {
        Self::with_version(toks, LanguageVersion::Legacy)
    }

    pub fn with_version(toks: Vec<Token>, language_version: LanguageVersion) -> Self {
        let own_pair = crate::pair_value::shadowed(&toks);
        let generic_enums = toks.windows(3).filter_map(|t| match (&t[0].tok, &t[1].tok, &t[2].tok) {
            (Tok::Ident(word), Tok::Ident(name), Tok::Lt) if word == "enum" => Some(name.clone()),
            _ => None,
        }).collect();
        Parser {
            language_version,
            own_pair,
            pairs: 0,
            toks,
            i: 0,
            depth: 0,
            height: 0,
            cond: 0,
            delimited_match_end: None,
            ascription_colon: true,
            lambda_nesting: 0,
            sequence_depth: 0,
            type_depth: 0,
            callable_aliases: Default::default(),
            type_names: Vec::new(),
            scalar_denotations: std::collections::BTreeMap::new(),
            denotation_targets: std::collections::BTreeMap::new(),
            array_types: Vec::new(),
            scalar_arrays: 0,
            has_array_literal: false,
            generic_results: Vec::new(),
            enum_types: Vec::new(),
            generic_enums,
            in_generator: false,
            in_suspending: false,
            erlang_body: false,
            keyword_if_arm: false,
            keyword_if_depth: 0,
            state_method: false,
            state_effects: None,
            in_actor: false,
            in_extension: false,
            state_binder: None,
            inspect_machines: false,
            machine_inspections: Vec::new(),
            has_named_calls: false, struct_target: false, scalar_vars: Vec::new(), scalar_owners: Default::default(),
            struct_value_bindings: None,
            named_stage_allowed: false,
            named_stage_helpers: Vec::new(),
            inline_actors: Vec::new(),
            pattern_constants: Default::default(),
            named_pattern_enums: Default::default(),
            pattern_array_elements: Default::default(),
            pattern_name_uses: Default::default(),
            pattern_type_spellings: Default::default(),
            pattern_type_aliases: Default::default(),
            pattern_alias_uses: Default::default(),
            implicit_local_loan_profile: false,
            signed_alternative_budget: 65536,
            signed_alternative_depth: 0,
            warnings: Vec::new(),
            return_clause_sites: None,
            nested_set_enabled: false,
            nested_set_seen: 0,
            contextual_new_fields: std::collections::BTreeMap::new(),
            contextual_new_prefix: None,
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

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn collect_return_clause_sites(&mut self) {
        self.return_clause_sites = Some(Vec::new());
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn return_clause_sites(&self) -> &[ReturnClauseSite] {
        self.return_clause_sites.as_deref().unwrap_or(&[])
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

    fn is_state_intrinsic(name: &str) -> bool {
        matches!(name, "handle_state" | "state_ro" | "state_w" | "handle_state_ro" | "handle_state_w")
    }

    fn ident(&mut self, what: &str) -> R<(String, Pos)> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Ident(s) => {
                if self.state_method && Self::is_state_intrinsic(&s) {
                    return Err(Diagnostic::new(pos, "E_STATE_BORROW", "compiler-owned state intrinsic cannot be used as an identifier in a state method"));
                }
                if is_reserved(&s) {
                    return Err(Diagnostic::new(
                        pos,
                        "E_RESERVED",
                        format!("'{s}' is a reserved word and cannot be used as {what}"),
                    ));
                }
                // Operator words may name a callable (`option.or`), never a
                // variable or parameter: `a xor b` must not depend on scope.
                // Nor may a function be called `not`: `not (x)` negates.
                if matches!(s.as_str(), "and" | "or" | "xor") && ["variable", "parameter", "binding", "local"].iter().any(|w| what.contains(w))
                    || s == "not" && ["variable", "parameter", "binding", "local", "function"].iter().any(|w| what.contains(w)) {
                    return Err(Diagnostic::new(pos, "E_RESERVED",
                        format!("'{s}' is a Boolean operator and cannot be used as {what}")));
                }
                self.advance();
                Ok((s, pos))
            }
            _ => Err(self.expected(what)),
        }
    }

    // ---------------------------------------------------------------- types

    fn is_type_word(&self, n: usize) -> bool {
        self.word_at(n).is_some_and(|w| self.callable_aliases.contains_key(w) || self.scalar_denotations.contains_key(w) || is_builtin_type_word(w))
    }

    /// Parser-internal identity for generic argument interning. Type::Named
    /// indexes SOURCE OCCURRENCES, not distinct nominal declarations; two
    /// occurrences with the same spelling in this module are one type name.
    /// Final module-qualified identity is still checked independently.
    fn same_generic_arg(&self, a: Type, b: Type) -> bool {
        match (a, b) {
            (Type::Named(i), Type::Named(j)) => {
                self.type_names.get(i as usize).map(|x| &x.0)
                    == self.type_names.get(j as usize).map(|x| &x.0)
            }
            _ => a == b,
        }
    }

    fn scalar_parameter(&mut self) -> R<String> {
        let (name, pos) = self.ident("a scalar type parameter")?;
        if matches!(name.as_str(), "int" | "bool" | "boolean" | "void" | "Option" | "Result" | "string" | "String" | "float" | "f64")
            || UNSUPPORTED_TYPES.contains(&name.as_str())
            || self.scalar_vars.iter().any(|v| v.0 == name) || self.scalar_owners.contains(&name) {
            return Err(Diagnostic::new(pos, "E_TYPE", "invalid scalar type parameter"));
        }
        Ok(name)
    }

    fn specialized_owner(&mut self, name: String) -> R<String> {
        if !self.scalar_owners.contains(&name) { return Ok(name); }
        self.expect(Tok::Lt, "explicit scalar argument")?;
        let arg = match self.word_at(0) {
            Some("int") => "int",
            Some("bool") => "bool",
            Some(n) if self.scalar_vars.iter().any(|v| v.0 == n && v.1 == Type::Int) => "int",
            Some(n) if self.scalar_vars.iter().any(|v| v.0 == n && v.1 == Type::Bool) => "bool",
            _ => return Err(self.expected("int or bool")),
        };
        self.advance();
        self.expect(Tok::Gt, "'>' after scalar argument")?;
        Ok(format!("{name}<{arg}>"))
    }

    fn parse_type(&mut self) -> R<Type> {
        self.parse_type_until(false)
    }

    fn parse_type_until(&mut self, pipe_terminator: bool) -> R<Type> {
        self.parse_type_in_context(pipe_terminator, false)
    }

    fn parse_type_in_context(&mut self, pipe_terminator: bool, formal: bool) -> R<Type> {
        if self.type_depth >= 32 {
            return Err(Diagnostic::new(self.pos(), "E_NESTING", "type nesting limit"));
        }
        self.type_depth += 1;
        let result = self.parse_type_inner(pipe_terminator, formal);
        self.type_depth -= 1;
        result
    }

    fn parse_type_inner(&mut self, pipe_terminator: bool, formal: bool) -> R<Type> {
        let pos = self.pos();
        if self.eat(&Tok::Pipe) {
            return self.parse_callable_delimited(Tok::Pipe, pos, false);
        }
        if self.eat(&Tok::LParen) {
            return self.parse_callable_delimited(Tok::RParen, pos, false);
        }
        if let Some(ty) = self.word_at(0).and_then(|n| self.callable_aliases.get(n)).copied() {
            self.advance();
            return Ok(ty);
        }
        let name = match self.peek() {
            Tok::Ident(s) => s.clone(),
            _ => return Err(self.expected("a type")),
        };
        self.advance();
        // A locally declared scalar Box<T> has a value layout and no ownership operations.
        if name != "Box" || !self.scalar_owners.contains(&name) {
            reject_intrinsic_type_name(&name, pos)?;
        }
        let ty = match name.as_str() {
            n if self.scalar_vars.iter().any(|v| v.0 == n) => {
                let v = self.scalar_vars.iter_mut().find(|v| v.0 == n).unwrap();
                v.2 = true;
                v.1
            }
            n if self.scalar_owners.contains(n) => {
                let owner = self.specialized_owner(name.clone())?;
                Type::Named(self.type_name(owner, pos))
            }
            "int" => Type::Int,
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
                if specialization.layout == crate::collection_layout_plan::Storage::Aos {
                    if let Some((class, bit)) = crate::scalar_array::class_of(&specialization.element) {
                        self.scalar_arrays |= bit;
                        return Ok(Type::Named(self.type_name(class.into(), pos)));
                    }
                }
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
            "Pair" if *self.peek() == Tok::Lt && !self.own_pair => {
                let class = self.parse_pair_type()?;
                Type::Named(self.type_name(class.into(), pos))
            }
            "fnc" => {
                if self.eat(&Tok::Pipe) {
                    return self.parse_callable_delimited(Tok::Pipe, pos, false);
                }
                self.expect(Tok::LParen, "'(' after fnc callable type")?;
                self.parse_callable_delimited(Tok::RParen, pos, true)?
            }
            "Option" => {
                self.expect(Tok::Lt, "'<' after Option")?;
                let inner = self.parse_type()?;
                self.expect(Tok::Gt, "'>' after Option payload")?;
                match inner {
                    Type::Int => Type::OptionInt,
                    Type::Str => Type::OptionStr,
                    Type::ResultIntStr => Type::OptionResultIntStr,
                    _ => return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                        "browser ADT admits Option<int>, Option<string> and Option<Result<int,string>>")),
                }
            }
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
                if good == Type::Int && bad == Type::Str {
                    Type::ResultIntStr
                } else if good == Type::Int && bad == Type::Int {
                    Type::ResultIntInt
                } else if let Some(ok) = ErrorOk::of(good).filter(|_| self.is_error_type(bad)) {
                    Type::ResultError(ok)
                } else {
                    // Intern full generic arguments in the PRODUCTION AST.
                    // Checking and ABI admission remain separate phases.
                    let at = self.generic_results.iter().position(|r|
                        self.same_generic_arg(r.ok, good) && self.same_generic_arg(r.err, bad));
                    let id = match at {
                        Some(i) => i as u32,
                        None => {
                            if self.generic_results.len() >= 128 {
                                return Err(Diagnostic::new(pos,"E_SOURCE_LIMIT",
                                    "too many concrete Result type specializations"));
                            }
                            let id = self.generic_results.len() as u32;
                            self.generic_results.push(GenericResultType { ok: good, err: bad, pos });
                            id
                        }
                    };
                    Type::GenericResult(id)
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
            n if self.scalar_denotations.contains_key(n) => self.scalar_denotations[n].0,
            n if is_reserved(n) => return Err(Diagnostic::new(pos, "E_UNKNOWN_TYPE", format!("unknown type '{n}'"))),
            n if *self.peek() == Tok::Lt && self.generic_enums.contains(n) =>
                Type::EnumOf(self.enum_type_args(&name, pos)?),
            // A class or enum name; the checker resolves it.
            n => Type::Named(self.type_name(n.to_string(), pos)),
        };
        // Type-position '?' is Option sugar, never formal omission or
        // expression propagation. Reuse the existing executable ADT ABI only.
        let ty = if !(self.default_pair() || (formal && self.none_fallback())) && self.eat(&Tok::Question) {
            match ty {
                Type::Int => Type::OptionInt,
                Type::Str => Type::OptionStr,
                Type::ResultIntStr => Type::OptionResultIntStr,
                _ => return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
                    "type suffix '?' requires a supported Option payload in this backend")),
            }
        } else { ty };
        if matches!(self.peek(), Tok::Lt | Tok::LBracket)
            || (!pipe_terminator && *self.peek() == Tok::Pipe)
            || (*self.peek() == Tok::Question && !(self.default_pair() || (formal && self.none_fallback()))) {
            return Err(unsupported(self.pos(), "generic, nested optional, union and sequence types"));
        }
        Ok(ty)
    }

    /// The built-in Error, which a program may not redeclare next to Result<T,Error>.
    fn is_error_type(&self, ty: Type) -> bool {
        matches!(ty, Type::Named(i) if self.type_names[i as usize].0 == "Error")
    }

    /// `<int>`, `<T=int>` or a mix of both after the name of an enum.
    fn enum_type_args(&mut self, name: &str, pos: Pos) -> R<u32> {
        self.expect(Tok::Lt, "'<'")?;
        let mut args: Vec<(Option<String>, Type, Pos)> = Vec::new();
        loop {
            let at = self.pos();
            let label = if *self.peek_at(1) == Tok::Assign {
                let (label, _) = self.ident("the name of a type parameter")?;
                self.advance();
                Some(label)
            } else if args.iter().any(|arg| arg.0.is_some()) {
                return Err(Diagnostic::new(at, "E_SYNTAX", "a type argument without a name cannot follow one with a name"));
            } else { None };
            args.push((label, self.parse_type()?, at));
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(Tok::Gt, "'>' after type arguments")?;
        if self.enum_types.len() >= MAX_ENUM_TYPES {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", format!("more than {MAX_ENUM_TYPES} enums with type arguments")));
        }
        self.enum_types.push(EnumType { name: name.to_owned(), args, pos });
        Ok(self.enum_types.len() as u32 - 1)
    }

    /// `<int>.Ready` after `Poll`, with the fields of the variant.
    fn parse_generic_variant(&mut self, name: &str, pos: Pos) -> R<ExprKind> {
        let id = self.enum_type_args(name, pos)?;
        self.expect(Tok::Dot, "'.' and a variant after the type arguments of an enum")?;
        let (variant, _) = self.ident("an enum variant")?;
        let owner = format!("{name}#{id}");
        if *self.peek() == Tok::LBrace && matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Colon {
            return self.parse_variant_value(&owner, &variant);
        }
        Ok(ExprKind::New(crate::ast::variant_name(&owner, &variant, &[]), Vec::new()))
    }

    /// `Poll.Ready { value: 1 } with <T=int>` means `Poll<T=int>.Ready { value: 1 }`.
    fn parse_variant_with(&mut self, value: Expr) -> R<Expr> {
        let pos = self.pos();
        self.advance();
        let misplaced = || Diagnostic::new(pos, "E_SYNTAX", "'with <...>' can only follow a variant of an enum");
        let (owner, variant, labels, fields) = match value.kind {
            ExprKind::Member(base, variant) => match base.kind {
                ExprKind::Var(owner) => (owner, variant, Vec::new(), Vec::new()),
                _ => return Err(misplaced()),
            },
            ExprKind::New(name, fields) => {
                let Some((owner, variant, labels)) = crate::ast::variant_parts(&name) else { return Err(misplaced()) };
                (owner.to_owned(), variant.to_owned(), labels.into_iter().map(str::to_owned).collect(), fields)
            }
            _ => return Err(misplaced()),
        };
        if owner.contains('#') {
            return Err(Diagnostic::new(pos, "E_DUPLICATE", "the type arguments are written twice, after the enum and in 'with <...>'"));
        }
        let id = self.enum_type_args(&owner, pos)?;
        Ok(Expr { kind: ExprKind::New(crate::ast::variant_name(&format!("{owner}#{id}"), &variant, &labels), fields), pos: value.pos })
    }

    fn type_name(&mut self, name: String, pos: Pos) -> u32 {
        self.type_names.push((name, pos));
        (self.type_names.len() - 1) as u32
    }

    // Parse exactly one declaration at an existing token offset. This reuses
    // production nesting rules rather than scanning to the first stray 'end';
    // essential for Erlang-style methods inside a class or actor definition.
    pub(crate) fn target_arrow_end(toks: &[Token], offset: usize, version: LanguageVersion) -> R<usize> {
        let mut p = Self::with_version(toks.to_vec(), version);
        p.i = offset;
        p.parse_callable_body(true, false, false, Type::Int)?;
        Ok(p.i)
    }

    pub(crate) fn parse_target_class_at(toks: &[Token], offset: usize) -> R<(ClassDecl, usize)> {
        Self::parse_target_class_at_versioned(toks, offset, LanguageVersion::Legacy)
    }

    pub(crate) fn parse_target_class_at_versioned(toks: &[Token], offset: usize, version: LanguageVersion) -> R<(ClassDecl, usize)> {
        let mut p = Self::with_version(toks.to_vec(), version);
        p.i = offset;
        p.expect_word("define")?;
        p.expect_word("class")?;
        let decl = p.parse_class(false)?;
        Ok((decl, p.i))
    }

    pub(crate) fn parse_target_actor_at_versioned(toks: &[Token], offset: usize, version: LanguageVersion) -> R<(ActorDecl, usize)> {
        let mut p = Self::with_version(toks.to_vec(), version);
        p.i = offset;
        p.expect_word("define")?;
        let kind = if p.eat_word("serial") { ActorKind::Serial } else { ActorKind::Default };
        p.expect_word("actor")?;
        let decl = p.parse_actor(true, ActorPersistenceMode::Volatile, kind)?;
        Ok((decl, p.i))
    }

    // ------------------------------------------------------------ top level
    /// Parse via the production parser, returning only source metadata, never a Program.
    /// Inspection cannot be selected by a code-generation caller on an existing Parser.
    pub fn inspect_actor_machines(source: &str) -> R<Vec<ActorMachineInspection>> {
        if source.len() > crate::SOURCE_CAP {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_SOURCE_LIMIT", "source exceeds input cap"));
        }
        let (parser, _) = Self::parse_machine_inspection(source)?;
        Ok(parser.machine_inspections)
    }

    fn parse_machine_inspection(source: &str) -> R<(Self, Program)> {
        if source.len() > crate::SOURCE_CAP {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_SOURCE_LIMIT", "source exceeds input cap"));
        }
        let mut parser = Self::new(crate::lexer::lex(source)?);
        parser.inspect_machines = true;
        let program = parser.parse_program()?;
        Ok((parser, program))
    }

    /// Restricted file-root nominal declaration resolution. The source itself
    /// supplies the declarations; callers cannot provide their own type table.
    /// No type-checker, Sendable proof, runtime identity or executable IR.
    pub fn inspect_nominal_machines(source: &str) -> R<Vec<NominalMachineInspection>> {
        use std::collections::{BTreeMap, BTreeSet};
        let (parser, program) = Self::parse_machine_inspection(source)?;
        let at = Pos { line: 1, col: 1 };
        let reject = |reason| Diagnostic::new(at, "E_MACHINE_EVENT_TYPE", reason);
        // Deliberately restrict the scope until package/type resolution exists.
        if !program.enums.is_empty() || !program.funcs.is_empty() || program.actor_interface.is_some()
            || !program.contracts.is_empty() || !program.newtypes.is_empty() || !program.generic_results.is_empty() {
            return Err(reject("nominal machine inspection requires file-root class and actor declarations only"));
        }
        let mut seen = BTreeSet::new();
        let mut empty_classes = BTreeSet::new();
        for class in &program.classes {
            if !seen.insert(class.name.as_str()) {
                return Err(reject("duplicate nominal declaration"));
            }
            if class.machine_event_eligible() {
                empty_classes.insert(class.name.clone());
            }
        }
        for actor in &program.actors {
            if !seen.insert(actor.name.as_str()) {
                return Err(reject("duplicate nominal declaration"));
            }
        }
        let declarations: Vec<String> = empty_classes.into_iter().collect();
        let ids: BTreeMap<&str, usize> = declarations.iter().enumerate().map(|(i, name)| (name.as_str(), i)).collect();
        let mut result = Vec::new();
        for actor in parser.machine_inspections {
            if let Some(graph) = actor.machine {
                let table = graph.transition_table()?;
                let mut declaration_ids = Vec::new();
                let mut checker_class_ids = Vec::new();
                for event in table.events() {
                    let checked_id = crate::check::resolve_machine_event_class(&program, event, graph.pos)?;
                    let id = ids.get(event.as_str()).ok_or_else(|| reject("event must resolve to a unique empty ordinary class in this file"))?;
                    declaration_ids.push(*id);
                    checker_class_ids.push(checked_id);
                }
                result.push(NominalMachineInspection { actor: actor.actor, declarations: declarations.clone(), declaration_ids, checker_class_ids, table });
            }
        }
        Ok(result)
    }


    // Capture explicit writable referent authority for this bounded profile.
    // Other parser entrypoints and ordinary AST semantics remain unchanged.
    pub(crate) fn parse_struct_value_program(&mut self) -> R<(Program, Vec<Pos>)> {
        self.struct_target = true;
        self.struct_value_bindings = Some(Vec::new());
        let result = self.parse_program();
        self.struct_target = false;
        let bindings = self.struct_value_bindings.take().unwrap_or_default();
        Ok((result?, bindings))
    }

    pub fn parse_program(&mut self) -> R<Program> {
        Self::check_named_stage_profile(&self.toks)?;
        crate::lexer::reject_unsafe_guest_tokens(&self.toks)?;
        Self::check_named_stage_profile(&self.toks)?;
        let mut prog = Program::default();
        let mut globals = std::collections::BTreeSet::new();
        let mut decls = 0usize;
        loop {
            // File-level export proofs are transparent to prefix declarations.
            if self.eat(&Tok::CheckedFileExport) { continue; }
            if self.named_pattern_enum_ahead() {
                self.parse_named_pattern_enum()?;
            } else if self.is_word("const") && self.word_at(1) == Some("Pattern") {
                self.parse_pattern_constant()?;
            } else if self.is_word("type") && matches!(self.peek_at(2), Tok::Assign)
                && self.word_at(3) != Some("struct") {
                if self.callable_alias_ahead() {
                    self.parse_callable_alias()?;
                } else {
                    self.parse_pattern_type_alias()?;
                }
            } else { break; }
        }
        let mut denotation_prefix = true;
        while *self.peek() != Tok::Eof {
            // Only the file-root grammar may consume a validated export.
            if self.eat(&Tok::CheckedFileExport) { continue; }
            if decls >= MAX_FUNCS {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_SOURCE_LIMIT",
                    format!("more than {MAX_FUNCS} top-level declarations"),
                ));
            }
            decls += 1;
            if self.is_word("denote") && self.word_at(1).is_some_and(|w| matches!(w, "type" | "pub" | "private")) {
                if !denotation_prefix {
                    return Err(unsupported(self.pos(), "denotations after other file declarations"));
                }
                if !self.pattern_constants.is_empty() || !self.pattern_type_aliases.is_empty() || !self.named_pattern_enums.is_empty() {
                    return Err(unsupported(self.pos(), "denotations combined with compile-time Pattern declarations"));
                }
                self.parse_scalar_denotation()?;
                continue;
            }
            if let Some(value_at) = self.constant_ahead() {
                self.i += value_at;
                prog.consts.push(self.parse_file_constant()?);
                continue;
            }
            if denotation_prefix { self.resolve_scalar_denotations()?; }
            denotation_prefix = false;
            let public = self.is_word("pub");
            let at = usize::from(public);
            let start = self.pos();
            if self.callable_alias_ahead() {
                self.parse_callable_alias()?;
                continue;
            }
            if self.is_word("const") {
                let f = self.parse_callable_constant()?;
                if !globals.insert(f.name.clone()) {
                    return Err(Diagnostic::new(start, "E_DUPLICATE", "duplicate callable constant"));
                }
                prog.funcs.push(f);
                continue;
            }
            // Canonical class visibility aliases the existing public-class AST.
            // No new actor, enum or state-container visibility is introduced.
            if self.word_at(at) == Some("define")
                && self.word_at(at + 1) == Some("pub")
                && self.word_at(at + 2) == Some("class")
            {
                if public {
                    return Err(Diagnostic::new(start, "E_SYNTAX",
                        "duplicate public class visibility"));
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
                    prog.actors.push(self.parse_actor(true, mode, ActorKind::Default)?);
                    continue;
                }
            }
            // `define pub serial actor` is `pub define serial actor`. An actor
            // has no members that another file reaches, so the linker alone
            // needs to know that it is public.
            let (public, at) = if !public && self.word_at(0) == Some("define") && self.word_at(1) == Some("pub")
                && (matches!(self.word_at(2), Some("actor" | "isoactor"))
                    || matches!(self.word_at(2), Some("serial" | "shared" | "isolated" | "untrusted")) && self.word_at(3) == Some("actor")) {
                self.toks.swap(self.i, self.i + 1);
                (true, 1)
            } else { (public, at) };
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
                (Some("define"), Some("fnc")) => {
                    prog.funcs.push(self.parse_func()?);
                }
                (Some("define"), Some("pub")) if !public && self.word_at(at + 2) == Some("fnc") => {
                    prog.funcs.push(self.parse_func()?);
                }
                (Some("define"), Some("class")) => {
                    self.i += at + 2;
                    let decl = self.parse_class(public)?;
                    if let Some(fields) = Self::contextual_new_schema(&decl) {
                        self.contextual_new_fields.insert(decl.name.clone(), fields);
                    }
                    prog.classes.push(decl);
                }
                (Some("define"), Some("state")) => {
                    self.i += at + 2;
                    prog.classes.push(self.parse_state_container(public)?);
                }
                (Some("define"), Some("actor")) => {
                    self.i += at + 2;
                    let decl = self.parse_actor(true, ActorPersistenceMode::Volatile, ActorKind::Default)?;
                    prog.actors.push(decl);
                }
                // Actor kind is an explicit scheduling/isolation contract.
                // The checker rejects unavailable isolation modes; syntax must
                // never silently downgrade a declared untrusted actor.
                (Some("define"), Some("serial" | "shared" | "isolated" | "untrusted")) => {
                    let kind = match self.word_at(at + 1) {
                        Some("serial") => ActorKind::Serial,
                        Some("shared") => ActorKind::Shared,
                        Some("isolated") => ActorKind::Isolated,
                        _ => ActorKind::Untrusted,
                    };
                    self.i += at + 2;
                    self.expect_word("actor")?;
                    prog.actors.push(self.parse_actor(true, ActorPersistenceMode::Volatile, kind)?);
                }
                (Some("define"), Some("isoactor")) => {
                    self.i += at + 2;
                    prog.actors.push(self.parse_actor(true, ActorPersistenceMode::Volatile, ActorKind::Isolated)?);
                }
                (Some("serial" | "shared" | "untrusted"), Some("actor")) => {
                    let kind = match self.word_at(at) {
                        Some("serial") => ActorKind::Serial,
                        Some("shared") => ActorKind::Shared,
                        _ => ActorKind::Untrusted,
                    };
                    self.i += at + 2;
                    prog.actors.push(self.parse_actor(false, ActorPersistenceMode::Volatile, kind)?);
                }
                (Some("isoactor"), Some(w)) if w != "fnc" => {
                    self.i += at + 1;
                    prog.actors.push(self.parse_actor(false, ActorPersistenceMode::Volatile, ActorKind::Isolated)?);
                }
                (Some("actor"), Some(w)) if w != "fnc" => {
                    self.i += at + 1;
                    let decl = self.parse_actor(false, ActorPersistenceMode::Volatile, ActorKind::Default)?;
                    prog.actors.push(decl);
                }
                (Some("define"), Some("newtype")) => {
                    self.i += at + 2;
                    prog.newtypes.push(self.parse_newtype(public)?);
                }
                (Some("define"), Some("pub")) if !public && self.word_at(2) == Some("enum") => {
                    self.i += 3;
                    prog.enums.push(self.parse_enum()?);
                }
                (Some("define"), Some("enum")) => {
                    self.i += at + 2;
                    prog.enums.push(self.parse_enum()?);
                }
                (Some("define"), _) if Self::return_first_header_tokens(
                    &self.toks[self.i + at + 1..]) => {
                    prog.funcs.push(self.parse_func()?);
                }
                (Some("define"), Some("pub")) if !public && Self::return_first_header_tokens(
                    &self.toks[self.i + at + 2..]) => {
                    prog.funcs.push(self.parse_func()?);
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
        if decls + self.inline_actors.len() > MAX_FUNCS {
            return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many actor definitions"));
        }
        prog.actors.extend(self.inline_actors.drain(..).map(|(_, actor)| actor));
        if denotation_prefix { self.resolve_scalar_denotations()?; }
        let mut seen_globals = std::collections::BTreeSet::new();
        for f in &prog.funcs {
            if self.callable_aliases.contains_key(&f.name) ||
                (globals.contains(&f.name) && !seen_globals.insert(&f.name)) {
                return Err(Diagnostic::new(f.pos, "E_DUPLICATE", "conflicting callable declaration"));
            }
        }
        for (name, pos) in prog.classes.iter().map(|c| (&c.name,c.pos))
            .chain(prog.actors.iter().map(|a| (&a.name,a.pos)))
            .chain(prog.enums.iter().map(|e| (&e.name,e.pos))) {
            if globals.contains(name) || self.callable_aliases.contains_key(name) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", "conflicting nominal declaration"));
            }
        }
        // The checker uses distinct nominal references: never let a scalar
        // alias silently shadow a later class, actor, or enum declaration.
        for name in prog.classes.iter().map(|d| &d.name)
            .chain(prog.actors.iter().map(|d| &d.name))
            .chain(prog.enums.iter().map(|d| &d.name)) {
            if let Some((_, pos)) = self.scalar_denotations.get(name) {
                return Err(Diagnostic::new(*pos, "E_DUPLICATE",
                    format!("denotation '{name}' collides with a nominal type")));
            }
        }
        // Builtin spellings are not permission to erase nominal identity.
        for name in prog.classes.iter().map(|d| &d.name)
            .chain(prog.enums.iter().map(|d| &d.name))
            .chain(prog.actors.iter().map(|d| &d.name)) {
            if let Some(pos) = self.pattern_type_spellings.get(name) {
                return Err(Diagnostic::new(*pos, "E_PATTERN_TYPE",
                    "scalar pattern type spelling is shadowed by a nominal declaration"));
            }
            if name == "Pattern" {
                return Err(Diagnostic::new(self.pos(), "E_PATTERN_TYPE",
                    "Pattern is a compiler-owned compile-time category"));
            }
        }
        // The initial file-scope profile prohibits runtime escape and
        // shadowing rather than guessing at lexical binding identity.
        for (i, token) in self.toks.iter().enumerate() {
            if let Tok::Ident(name) = &token.tok {
                if self.pattern_type_aliases.contains_key(name) && !self.pattern_alias_uses.contains(&i) {
                    return Err(Diagnostic::new(token.pos, "E_PATTERN_TYPE",
                        "scalar pattern alias used outside a resolved pattern type position"));
                }
                if (self.pattern_constants.contains_key(name) || self.named_pattern_enums.contains_key(name)) && !self.pattern_name_uses.contains(&i) {
                    return Err(Diagnostic::new(token.pos, "E_PATTERN_ESCAPE",
                        "compile-time Pattern name cannot escape or be shadowed"));
                }
            }
        }
        if prog.funcs.len().saturating_add(self.named_stage_helpers.len()) > MAX_FUNCS {
            return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "named stages exceed function budget"));
        }
        prog.funcs.append(&mut self.named_stage_helpers);
        prog.type_names = std::mem::take(&mut self.type_names);
        prog.array_types = std::mem::take(&mut self.array_types);
        prog.scalar_arrays = self.scalar_arrays;
        prog.pairs = self.pairs;
        prog.has_array_literal = self.has_array_literal;
        prog.generic_results = std::mem::take(&mut self.generic_results);
        prog.enum_types = std::mem::take(&mut self.enum_types);
        virtual_scalar::lower(&mut prog)?;
        if self.has_named_calls {
            crate::check::named_calls::lower(&mut prog)?;
        }
        Ok(prog)
    }

    /// Ordinary production-AST admission for nominal i64 newtype declarations.
    /// This retains exact signed closed intervals; it does not authorize a
    /// public nominal ABI, allocation, or runtime Error object.
    fn parse_newtype(&mut self, public: bool) -> R<NewtypeDecl> {
        let (name, pos) = self.ident("a nominal newtype name")?;
        if matches!(name.as_str(), "Error" | "RangeError") {
            return Err(Diagnostic::new(pos, "E_RESERVED_TYPE",
                "Error and RangeError are compiler-owned error classes"));
        }
        self.expect(Tok::LParen, "'(' after nominal newtype name")?;
        if !self.eat_word("i64") && !self.eat_word("int") {
            return Err(Diagnostic::new(self.pos(), "E_UNSUPPORTED_TYPE",
                "first nominal newtype representation must be signed i64"));
        }
        self.expect(Tok::RParen, "')' after newtype representation")?;
        let mut low = i64::MIN;
        let mut high = i64::MAX;
        if self.eat(&Tok::Semi) {
            return Ok(NewtypeDecl {
                name, pos, representation: Type::Int, low, high, public
            });
        }
        self.expect_word("where")?;
        let mut count = 0;
        loop {
            self.expect_word("value")?;
            let lower = self.eat_word("gte") || self.eat(&Tok::Ge);
            let upper = if lower { false } else { self.eat_word("lte") || self.eat(&Tok::Le) };
            if !lower && !upper {
                return Err(Diagnostic::new(self.pos(), "E_RANGE_UNPROVEN",
                    "newtype constraints require value gte/lte signed integer"));
            }
            let negative = self.eat(&Tok::Minus);
            let boundary = match self.peek() {
                Tok::Int(Some(v)) if *v <= i64::MAX as u64 =>
                    if negative { -(*v as i64) } else { *v as i64 },
                Tok::Int(None) if negative => i64::MIN,
                _ => return Err(Diagnostic::new(self.pos(), "E_RANGE_UNPROVEN",
                    "newtype range boundary must be an exact signed i64 literal")),
            };
            self.advance();
            if lower { low = low.max(boundary); }
            if upper { high = high.min(boundary); }
            count += 1;
            if count > 16 {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT",
                    "newtype interval allows at most 16 predicates"));
            }
            if !self.eat_word("and") { break; }
        }
        self.expect(Tok::Semi, "';' after newtype range")?;
        self.expect_word("end")?;
        self.eat(&Tok::Semi);
        if low > high {
            return Err(Diagnostic::new(pos, "E_RANGE_INVALID",
                "newtype interval has an empty intersection"));
        }
        Ok(NewtypeDecl {
            name, pos, representation: Type::Int, low, high, public
        })
    }

    /// Collect bounded scalar alias targets at the file prefix; resolution
    /// precedes every callable or nominal declaration. No union erasure.
    fn parse_scalar_denotation(&mut self) -> R<()> {
        self.advance(); // contextual denote
        if self.is_word("pub") || self.is_word("private") {
            return Err(unsupported(self.pos(), "denotation visibility"));
        }
        if !self.eat_word("type") { return Err(self.expected("'type' after denote")); }
        let (name, pos) = self.ident("a denoted type name")?;
        // Restrict the first profile to user type names beginning uppercase;
        // protect every known core spelling (including unsupported intrinsics).
        if !name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
            || matches!(name.as_str(), "String" | "Object" | "Actor" | "ActorRef" | "ActorMail"
                | "Generator" | "Error" | "Newable" | "Sendable" | "Serializable"
                | "Copyable" | "DeepCopyable" | "Any" | "Never" | "Record" | "Entry" | "Pair"
                | "Channel" | "Future" | "Task" | "Duration" | "UUID")
            || UNSUPPORTED_TYPES.contains(&name.as_str())
            || UNLOWERED_OWNERSHIP_TYPES.contains(&name.as_str())
            || self.denotation_targets.contains_key(&name) {
            return Err(Diagnostic::new(pos, "E_DUPLICATE",
                "denotation name must be a fresh, non-core uppercase type identifier"));
        }
        if self.denotation_targets.len() >= 512 {
            return Err(Diagnostic::new(pos, "E_DENOTE_LIMIT", "denotation count limit"));
        }
        self.expect(Tok::Assign, "'=' after denoted type name")?;
        let rhs_pos = self.pos();
        let rhs = match self.peek() {
            Tok::Ident(w) => w.clone(),
            _ => return Err(unsupported(rhs_pos, "non-scalar denotation RHS")),
        };
        self.advance();
        self.expect(Tok::Semi, "';' after scalar denotation")?;
        self.denotation_targets.insert(name, (rhs, pos));
        Ok(())
    }

    fn resolve_scalar_denotations(&mut self) -> R<()> {
        // Iterative, memoized resolution of every declaration, including
        // unused aliases. No recursion or implicit nominal type creation.
        for name in self.denotation_targets.keys() {
            if self.scalar_denotations.contains_key(name) { continue; }
            let mut current = name.clone();
            let mut path = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            let ty = loop {
                match current.as_str() {
                    "int" => break Type::Int,
                    "bool" | "boolean" => break Type::Bool,
                    "float" | "f64" => break Type::Float,
                    "string" | "String" => break Type::Str,
                    _ => {}
                }
                if let Some((ty, _)) = self.scalar_denotations.get(&current) { break *ty; }
                if !seen.insert(current.clone()) {
                    return Err(Diagnostic::new(self.denotation_targets[name].1, "E_DENOTE_CYCLE",
                        format!("cyclic type denotation '{current}'")));
                }
                let (target, pos) = self.denotation_targets.get(&current).ok_or_else(||
                    Diagnostic::new(self.denotation_targets[name].1, "E_DENOTE_UNKNOWN",
                        format!("unresolved denotation target '{current}'")))?;
                path.push((current, *pos));
                current = target.clone();
            };
            for (alias, pos) in path { self.scalar_denotations.insert(alias, (ty, pos)); }
        }
        Ok(())
    }

    /// Parse a bounded scalar struct declaration and its grouped/chained
    /// attachments. This does not certify initialization, layout or guest execution.
    pub(crate) fn parse_struct_value_targets(&mut self) -> R<Vec<StructWithTarget>> {
        let mut decls = Vec::new();
        let mut owners = std::collections::BTreeSet::new();
        let mut pending = Vec::new();
        loop {
            if self.is_word("define") && matches!(self.word_at(1), Some("constructor" | "mtd" | "pub")) {
                // Record bounded token spans and parse once the owners are known.
                self.advance();
                let start = self.i;
                self.eat_word("pub");
                if !self.eat_word("constructor") { self.expect_word("mtd")?; }
                self.expect_word("on")?;
                let (owner, pos) = self.ident("a struct owner")?;
                while *self.peek() != Tok::LBrace {
                    if matches!(self.peek(), Tok::Eof | Tok::RBrace) || self.is_word("define") {
                        return Err(self.expected("an attached member body"));
                    }
                    self.advance();
                }
                let mut depth = 1;
                self.advance();
                while depth > 0 {
                    match self.advance().tok {
                        Tok::Eof => return Err(self.expected("'}' after member body")),
                        Tok::LBrace => depth += 1,
                        Tok::RBrace => depth -= 1,
                        _ => {}
                    }
                }
                pending.push((owner, pos, start, self.i));
                continue;
            }
            if !(self.is_word("define") || self.is_word("type") && self.word_at(3) == Some("struct")) {
                break;
            }
            let start = self.i;
            let generic = self.is_word("define") && *self.peek_at(3) == Tok::Lt;
            let count = if generic { 2 } else { 1 };
            if decls.len() + count > 16 {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many specialized owners"));
            }
            if let Some(name) = self.word_at(2).filter(|_| self.is_word("define")).map(str::to_owned) {
                if self.scalar_owners.contains(&name) || (generic && owners.contains(&name)) {
                    return Err(Diagnostic::new(self.pos(), "E_DUPLICATE", "duplicate nominal owner"));
                }
                if generic { self.scalar_owners.insert(name); }
            }
            for variant in 0..count {
                self.i = start;
                let decl = self.parse_struct_with_target_impl(true, generic.then_some(variant == 1))?;
                if !owners.insert(decl.name.clone()) {
                    return Err(Diagnostic::new(decl.pos, "E_DUPLICATE", "duplicate attached nominal owner"));
                }
                if self.scalar_owners.contains(&decl.name) {
                    return Err(Diagnostic::new(decl.pos, "E_DUPLICATE", "duplicate nominal owner"));
                }
                decls.push(decl);
            }
        }
        let resume = self.i;
        for (owner, pos, start, end) in pending {
            let target = decls.iter_mut().find(|d| d.name == owner)
                .ok_or_else(|| Diagnostic::new(pos, "E_TYPE", "unknown attached struct owner"))?;
            self.i = start;
            self.struct_target = true;
            self.parse_struct_attachment_member(target, true, true)?;
            self.struct_target = false;
            if self.i != end { return Err(self.expected("end of attached member")); }
        }
        self.i = resume;
        if decls.is_empty() { return Err(self.expected("a struct declaration")); }
        for decl in &decls { decl.delegation_plan()?; }
        Ok(decls)
    }

    pub fn parse_struct_with_target(&mut self) -> R<StructWithTarget> {
        self.parse_struct_with_target_impl(false, None)
    }

    fn parse_struct_with_target_impl(&mut self, allow_nominal: bool, variant: Option<bool>) -> R<StructWithTarget> {
        self.struct_target = true;
        let direct = self.eat_word("define");
        if direct { self.expect_word("struct")?; } else { self.expect_word("type")?; }
        let (name, pos) = self.ident("a struct name")?;
        if name != "Box" || variant.is_none() {
            reject_intrinsic_type_name(&name, pos)?;
        }
        if UNSUPPORTED_TYPES.contains(&name.as_str()) ||
            matches!(name.as_str(), "int" | "bool" | "boolean" | "float" | "f64" | "string" | "String" | "void") {
            return Err(Diagnostic::new(pos, "E_RESERVED_TYPE", "struct name is an intrinsic type"));
        }
        let name = if let Some(boolean) = variant {
            self.expect(Tok::Lt, "'<' after generic owner")?;
            let param = self.scalar_parameter()?;
            self.expect(Tok::Gt, "'>' after owner parameter")?;
            self.scalar_vars.push((param, if boolean { Type::Bool } else { Type::Int }, false));
            format!("{name}<{}>", if boolean { "bool" } else { "int" })
        } else { name };
        if !direct {
            self.expect(Tok::Assign, "'=' after struct name")?;
            self.expect_word("struct")?;
        }
        let keyword_body = allow_nominal && direct && self.eat_word("as");
        if !keyword_body { self.expect(Tok::LBrace, "'{' after struct")?; }
        let mut fields: Vec<(String, Type)> = Vec::new();
        while !(if keyword_body { self.eat_word("end") } else { self.eat(&Tok::RBrace) }) {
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
        let mut out = StructWithTarget {
            name, pos, fields, ctor_defaults: Vec::new(), method_defaults: Vec::new(),
            constructors: Vec::new(), delegations: Vec::new(), methods: Vec::new(), mutable_methods: Vec::new(),
        };
        // A fieldless nominal owner still has a direct A::make{} shape.
        if !self.is_word("with") && !allow_nominal {
            return Err(self.expected("with"));
        }
        while self.eat_word("with") {
            if *self.peek() == Tok::LBrace {
                self.advance();
                if *self.peek() == Tok::RBrace {
                    return Err(self.expected("a constructor or method inside with"));
                }
                while !self.eat(&Tok::RBrace) {
                    self.parse_struct_attachment_member(&mut out, allow_nominal, false)?;
                }
            } else {
                self.parse_struct_attachment_member(&mut out, allow_nominal, false)?;
            }
        }
        self.eat(&Tok::Semi);
        self.scalar_vars.clear();
        self.struct_target = false;
        if !allow_nominal { out.delegation_plan()?; }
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
                        (BinOp::Div, Type::Int, Type::Int) => Ok(Type::Float),
                        (BinOp::Add | BinOp::Sub | BinOp::Mul |
                         BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                         BinOp::Shl | BinOp::LShr | BinOp::AShr, Type::Int, Type::Int) => Ok(Type::Int),
                        (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, Type::Int, Type::Int) => Ok(Type::Bool),
                        (BinOp::Eq | BinOp::Ne, Type::Int, Type::Int) |
                        (BinOp::Eq | BinOp::Ne | BinOp::And | BinOp::Or |
                         BinOp::Xor | BinOp::BitXor, Type::Bool, Type::Bool) => Ok(Type::Bool),
                        _ => Err(invalid()),
                    }
                }
                ExprKind::MethodCall(..) => match e.integer_operation() {
                    Some((a, b)) if scalar(a, fields, params, initialized)? == Type::Int
                        && scalar(b, fields, params, initialized)? == Type::Int => Ok(Type::Int),
                    _ => Err(invalid()),
                },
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
                    Stmt::FieldAssign { target, field, value, pos: at, .. }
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

    fn parse_formals(&mut self, allow_omittable: bool, attached: bool) -> R<(Vec<Param>, SlotDefaults)> {
        let mut defaults = SlotDefaults::default();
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
                let p = self.parse_struct_param(allow_omittable, attached, params.len(), &mut defaults)?;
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
        Ok((params, defaults))
    }

    fn parse_struct_param(&mut self, allow_omittable: bool, attached: bool, slot: usize, defaults: &mut SlotDefaults) -> R<Param> {
        let pos = self.pos();
        if self.is_word("structural") {
            return Err(unsupported(pos, "structural parameters"));
        }
        let exclusive = self.eat_word("mut");
        let name_first = matches!(self.peek(), Tok::Ident(_))
            && (*self.peek_at(1) == Tok::Colon
                || (*self.peek_at(1) == Tok::Question && *self.peek_at(2) == Tok::Colon));
        let (name, pos, ty, mutable, omittable, option) = if name_first {
            let (name, pos) = self.ident("a parameter name")?;
            let omittable = self.eat(&Tok::Question);
            self.expect(Tok::Colon, "':' after parameter name")?;
            let (ty, option) = self.attached_type(attached)?;
            let mutable = self.eat_word("mut");
            (name, pos, ty, mutable, omittable, option)
        } else {
            let (ty, option) = self.attached_type(attached)?;
            let mutable = self.eat_word("mut");
            let (name, pos) = self.ident("a parameter name")?;
            // A contiguous ?= or ?? starts a supplied-None clause.
            // The independent omission marker in x? ??= is a separate token.
            let clause = option && matches!(self.peek_at(1), Tok::Assign | Tok::Question)
                && self.toks.get(self.i + 1).is_some_and(|t|
                    t.pos.line == self.pos().line && t.pos.col == self.pos().col + 1);
            let omittable = !clause && self.eat(&Tok::Question);
            (name, pos, ty, mutable, omittable, option)
        };
        if exclusive && mutable {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "duplicate mut formal"));
        }
        if option {
            if mutable || exclusive {
                return Err(unsupported(pos, "mutable Option argument"));
            }
            self.option_policy(ty, omittable, slot, defaults)?;
            return self.finish_param(name, ty, false, false, false, pos);
        }
        if attached && omittable {
            if mutable || exclusive || !matches!(ty, Type::Int | Type::Bool) {
                return Err(Diagnostic::new(pos, "E_OMITTABLE_DEFAULT", "default requires immutable scalar parameter"));
            }
            let start = self.pos();
            for (offset, token) in [Tok::Question, Tok::Question, Tok::Assign].into_iter().enumerate() {
                if self.pos().line != start.line || self.pos().col != start.col + offset as u32 {
                    return Err(self.expected("contiguous '??='"));
                }
                self.expect(token, "'??=' before literal default")?;
            }
            let at = self.pos();
            let negative = self.eat(&Tok::Minus);
            let kind = match (ty, self.peek()) {
                // Lexer reserves None for the magnitude of i64::MIN.
                (Type::Int, Tok::Int(n)) if negative => ExprKind::Unary(UnOp::Neg,
                    Box::new(Expr { kind: ExprKind::Int(*n), pos: self.pos() })),
                (Type::Int, Tok::Int(Some(n))) if *n <= i64::MAX as u64 => ExprKind::Int(Some(*n)),
                (Type::Bool, Tok::Ident(v)) if !negative && (v == "true" || v == "false") => ExprKind::Bool(v == "true"),
                _ => return Err(Diagnostic::new(at, "E_TYPE", "expected a matching scalar literal default")),
            };
            self.advance();
            defaults.values.insert(slot, Expr { kind, pos: at });
            // The value guest materializes omitted slots before the scalar ABI.
            return self.finish_param(name, ty, false, false, false, pos);
        }
        self.finish_param(name, ty, mutable || exclusive, omittable, allow_omittable, pos)
    }

    fn parse_struct_attachment_member(&mut self, out: &mut StructWithTarget, allow_nominal: bool, external: bool) -> R<()> {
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
            if external {
                self.expect_word("on")?;
                self.expect_word(&out.name)?;
                self.eat_word("with");
            }
            if mutable_receiver {
                return Err(Diagnostic::new(pos, "E_SYNTAX", "constructor cannot have a mutable receiver modifier"));
            }
            self.expect(Tok::LParen, "'(' after constructor")?;
            let (params, defaults) = self.parse_formals(false, allow_nominal)?;
            if !(scalar_params(&params) || allow_nominal && params.iter().all(|p| matches!(p.ty, Type::Int | Type::Bool | Type::Named(_)))) {
                return Err(unsupported(pos, "unsupported attached constructor parameters"));
            }
            if out.constructors.iter().zip(&out.ctor_defaults).any(|((_, ctor), d)|
                same_params(&ctor.params, &params) && d.same_shape(&defaults)) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", "duplicate struct constructor signature"));
            }
            let delegated = *self.peek() == Tok::LBrace && self.word_at(1) == Some("constructor");
            let (mut body, delegate) = if delegated {
                if !allow_nominal { return Err(unsupported(pos, "delegation outside attached value guest profile")); }
                self.expect(Tok::LBrace, "'{'")?;
                self.expect_word("constructor")?;
                let args = self.parse_args()?;
                self.expect(Tok::Semi, "';' after delegation")?;
                self.expect(Tok::RBrace, "'}' immediately after delegation")?;
                (Vec::new(), Some(args))
            } else { (self.parse_block()?, None) };
            defaults.rewrite(&params, &mut body)?;
            if delegate.is_none() && (!allow_nominal || (scalar_params(&params) && out.fields.iter().all(|(_, t)| matches!(t, Type::Int | Type::Bool)))) {
                Self::prove_struct_constructor(&out.fields, &defaults.physical(&params, pos)?, &body, pos)?;
            }
            out.ctor_defaults.push(defaults);
            out.constructors.push((public, Constructor { pos, params, body }));
            out.delegations.push(delegate);
        } else if self.eat_word("mtd") {
            if external {
                self.expect_word("on")?;
                self.expect_word(&out.name)?;
            }
            let prefixed = if matches!(self.peek_at(1), Tok::SignatureBullet | Tok::LeftArrow) {
                // The bounded profile accepts scalar return types only.
                // Consume the scalar token before the contextual <- marker,
                // without letting the generic-type suffix parser see '<'.
                let ty = match self.word_at(0) {
                    Some("int") => Type::Int,
                    Some("bool" | "boolean") => Type::Bool,
                    Some("void") => Type::Void,
                    _ => return Err(unsupported(self.pos(), "non-scalar attached method return type")),
                };
                self.advance();
                self.advance();
                Some(ty)
            } else { None };
            let (name, pos) = self.ident("a method name")?;
            let scope = self.scalar_vars.len();
            if allow_nominal && prefixed.is_none() && self.eat(&Tok::Lt) {
                loop {
                    let var = self.scalar_parameter()?;
                    self.scalar_vars.push((var, Type::Int, false));
                    if self.scalar_vars.len() - scope > 2 {
                        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "at most two method type parameters"));
                    }
                    if !self.eat(&Tok::Comma) { break; }
                }
                self.expect(Tok::Gt, "'>' after method parameters")?;
            }
            // Replay only the signature and body. Concrete variants pass through
            // the same declaration collision, type, default and layout checks.
            let start = self.i;
            let variants = 1usize << (self.scalar_vars.len() - scope);
            if out.methods.len() + out.constructors.len() + variants > MAX_MEMBERS {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many specialized members"));
            }
            for bits in 0..variants {
                self.i = start;
                for (i, v) in self.scalar_vars[scope..].iter_mut().enumerate() {
                    v.1 = if bits & (1 << i) == 0 { Type::Int } else { Type::Bool };
                    v.2 = false;
                }
                self.expect(Tok::LParen, "'(' after method name")?;
                let (params, defaults) = self.parse_formals(false, allow_nominal)?;
                if self.scalar_vars[scope..].iter().any(|v| !v.2) {
                    return Err(Diagnostic::new(pos, "E_TYPE", "uninferable type parameter"));
                }
                let ret = if let Some(ty) = prefixed {
                    if matches!(self.peek(), Tok::Colon | Tok::Arrow) {
                        return Err(Diagnostic::new(pos, "E_SYNTAX", "duplicate return type"));
                    }
                    ty
                } else {
                    if !(self.eat(&Tok::Colon) || self.eat(&Tok::Arrow)) {
                        return Err(self.expected("':' or '->' before attached method return type"));
                    }
                    self.parse_type()?
                };
                if !scalar_params(&params) || !matches!(ret, Type::Int | Type::Bool | Type::Void) {
                    return Err(unsupported(pos, "non-scalar attached method signature"));
                }
                if out.methods.iter().zip(&out.method_defaults).any(|(m,d)|
                    m.name == name && same_params(&m.params, &params) && d.same_shape(&defaults)) {
                    return Err(Diagnostic::new(pos, "E_DUPLICATE", "duplicate attached method signature"));
                }
                let mut body = self.parse_block()?;
                defaults.rewrite(&params, &mut body)?;
                if mutable_receiver { out.mutable_methods.push(out.methods.len()); }
                out.method_defaults.push(defaults);
                out.methods.push(Method { name: name.clone(), pos, public, is_static: false, override_member: false, mutable_receiver: false, readonly_receiver: false, params, ret, body });
            }
            self.scalar_vars.truncate(scope);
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
            let receiver = self.parse_written_receiver()?;
            let params = self.parse_params(false)?;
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
                is_static: false, override_member: false, mutable_receiver: receiver.as_ref().is_some_and(|r| r.mutable),
                readonly_receiver: receiver.is_some_and(|r| !r.mutable), params, ret, body });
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
        let bases = if self.eat_word("extends") { self.parse_parent_names("class base")? } else { Vec::new() };
        let implements = if self.eat_word("implements") { self.parse_parent_names("trait or interface")? } else { Vec::new() };
        self.decl_head("class")?;

        self.expect_word("as")?;
        let m = self.parse_members(&name, false, "end")?;
        Ok(ClassDecl {
            name,
            pos,
            public,
            state_container: false, bases, implements,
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
            // Method markers are contextual and mutually exclusive.
            // A bare method literally named mtd() or method() must remain valid.
            if self.is_word("method")
                && matches!(self.peek_at(1), Tok::Ident(_))
                && matches!(self.peek_at(2), Tok::LParen | Tok::Lt)
            {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "obsolete method introducer; use mtd"));
            }
            let explicit_marker = self.is_word("fnc")
                || (self.is_word("mtd")
                    && matches!(self.peek_at(1), Tok::Ident(_))
                    && *self.peek_at(2) == Tok::LParen);
            if explicit_marker {
                self.advance();
            }
            if self.word_at(0).is_some_and(Self::is_state_intrinsic) {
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
    fn parse_actor(&mut self, defined: bool, persistence: ActorPersistenceMode, kind: ActorKind) -> R<ActorDecl> {
        let (name, pos) = self.ident("an actor name")?;
        reject_intrinsic_type_name(&name, pos)?;
        self.parse_actor_contract_and_body(name, pos, defined, persistence, kind)
    }

    /// Everything after an actor's name: the contract clauses and the members.
    fn parse_actor_contract_and_body(&mut self, name: String, pos: Pos, defined: bool,
        persistence: ActorPersistenceMode, kind: ActorKind) -> R<ActorDecl> {
        self.decl_head("actor")?;
        let receives = if self.eat_word("receives") {
            if self.is_word("never") || self.is_word("void") {
                return Err(Diagnostic::new(self.pos(), "E_ACTOR_RECEIVES",
                    "receives requires a concrete supported mailbox type"));
            }
            Some(self.parse_type()?)
        } else { None };
        let sends = if self.eat_word("sends") {
            if self.eat_word("never") {
                Some(ActorSendEffect::Never)
            } else {
                let ty = self.parse_type()?;
                if ty == Type::Void {
                    return Err(Diagnostic::new(pos, "E_ACTOR_SEND_CONTRACT",
                        "use sends never for an empty outbound DATA effect"));
                }
                Some(ActorSendEffect::Payload(ty))
            }
        } else { None };
        if self.is_word("receives") || self.is_word("sends") || self.is_word("emits") {
            return Err(Diagnostic::new(self.pos(), "E_ACTOR_CONTRACT",
                "duplicate, out-of-order or unsupported actor contract clause"));
        }
        let close = if defined {
            self.expect_word("as")?;
            "end"
        } else if self.eat(&Tok::LBrace) {
            "}"
        } else {
            "end"
        };
        let nested = std::mem::replace(&mut self.in_actor, true);
        let members = self.parse_members(&name, true, close);
        self.in_actor = nested;
        let mut m = members?;
        if let Some(method) = m.methods.iter().find(|m| Self::is_state_intrinsic(&m.name)) {
            return Err(Diagnostic::new(method.pos, "E_STATE",
                "handle_state is compiler-owned and cannot be overridden"));
        }
        if persistence == ActorPersistenceMode::Volatile && !m.persistence_hooks.is_empty() {
            return Err(Diagnostic::new(pos, "E_PERSIST_SIGNATURE",
                "persistence hooks require a persistent actor"));
        }
        if persistence == ActorPersistenceMode::Durable && !m.persistence_hooks.is_empty() {
            return Err(Diagnostic::new(pos, "E_DURABLE_HOOK_OVERRIDE",
                "durable actor persistence is runtime-managed, not overridden by hooks"));
        }
        if self.inspect_machines {
            if m.machine.is_some() || m.storage.is_some() {
                self.machine_inspections.push(ActorMachineInspection {
                    actor: name.clone(), storage: m.storage.map(|(_, fields)| fields), machine: m.machine,
                });
            }
        } else if let Some(machine) = &m.machine {
            return Err(Diagnostic::new(machine.pos, "E_MACHINE_LOWERING_UNSUPPORTED",
                "flat actor state machine parsed; typed ownership/effect lowering is not implemented"));
        } else if let Some((_, fields)) = m.storage.take() {
            m.fields.extend(fields);
        }
        Ok(ActorDecl {
            name,
            pos,
            kind,
            persistence,
            persistence_hooks: m.persistence_hooks,
            receives,
            sends,
            fields: m.fields,
            receive: m.receive,
            methods: m.methods,
        })
    }

    /// `spawn [serial] actor receives T as … end`: an actor without a name,
    /// with the body of a named one (atto-spec anonymous-actor-expressions-v1).
    /// Its members do not see the function around it, so they are read with
    /// that function's parser state set aside, and a captured name is unknown.
    #[allow(clippy::mem_replace_option_with_none)] // one macro for fields of every type
    fn parse_inline_actor(&mut self) -> R<String> {
        let (start, pos) = (self.i, self.pos());
        let refused = |message: &str| Err(Diagnostic::new(pos, "E_ANONYMOUS_ACTOR_UNSUPPORTED", message));
        // A speculative parse of the same tokens must not add the actor twice.
        if self.signed_alternative_depth != 0 {
            return refused("an actor in this position needs a name");
        }
        let kind = if self.eat_word("serial") { ActorKind::Serial } else { ActorKind::Default };
        if !self.eat_word("actor") {
            return refused("only 'spawn actor' and 'spawn serial actor' can leave out the name");
        }
        if !self.is_word("receives") {
            return refused("an actor without a name says what it receives: spawn actor receives int as … end");
        }
        // '$' cannot be written in a name.
        let index = self.inline_actors.iter().position(|(at, _)| *at == start).unwrap_or(self.inline_actors.len());
        let name = format!("{INLINE_ACTOR}{index}");
        macro_rules! set_aside {
            ($($field:ident = $value:expr),* $(,)?) => {{
                $(let $field = std::mem::replace(&mut self.$field, $value);)*
                let actor = self.parse_actor_contract_and_body(name.clone(), pos, true, ActorPersistenceMode::Volatile, kind);
                $(self.$field = $field;)*
                actor
            }};
        }
        let actor = set_aside!(
            cond = 0, delimited_match_end = None, ascription_colon = true, lambda_nesting = 0,
            in_generator = false, in_suspending = false, erlang_body = false,
            keyword_if_arm = false, keyword_if_depth = 0, state_method = false, state_effects = None,
            in_actor = false, in_extension = false, state_binder = None, struct_target = false,
            named_stage_allowed = false, nested_set_enabled = false, nested_set_seen = 0,
            contextual_new_prefix = None,
        ).map_err(without_inline_actor_names)?;
        if index == self.inline_actors.len() { self.inline_actors.push((start, actor)) } else { self.inline_actors[index].1 = actor }
        Ok(name)
    }

    /// `under workers` or `with { supervisor = workers; }` after a spawn.
    /// `workers` is the one supervisor that programs can name, and it is also
    /// what a plain spawn uses. True when the program wrote it.
    fn parse_spawn_supervisor(&mut self) -> R<bool> {
        let refused = |pos, message: &str| Err(Diagnostic::new(pos, "E_SUPERVISOR_SELECTION", message));
        const ONLY: &str = "the only supervisor that can be selected is 'workers'";
        const TWICE: &str = "select the supervisor once, with 'under workers' or 'with { supervisor = workers; }'";
        let mut selected = false;
        if self.eat_word("under") {
            if !self.eat_word("workers") || *self.peek() == Tok::Dot { return refused(self.pos(), ONLY); }
            selected = true;
        }
        if self.is_word("with") && *self.peek_at(1) == Tok::LBrace && *self.peek_at(2) == Tok::RBrace && !selected {
            // No options at all is a plain spawn.
            for _ in 0..3 { self.advance(); }
        } else if self.is_word("with") && *self.peek_at(1) == Tok::LBrace && self.word_at(2) == Some("supervisor") {
            if selected { return refused(self.pos(), TWICE); }
            for _ in 0..3 { self.advance(); }
            self.expect(Tok::Assign, "'=' after supervisor")?;
            if !self.eat_word("workers") || *self.peek() != Tok::Semi { return refused(self.pos(), ONLY); }
            self.advance();
            if self.is_word("supervisor") { return refused(self.pos(), TWICE); }
            if !self.eat(&Tok::RBrace) { return Err(Self::spawn_options(self.pos())); }
            selected = true;
        } else if self.is_word("with") {
            // Never drop a startup schema, resource limit or scheduling policy.
            return Err(Self::spawn_options(self.pos()));
        }
        if selected && (self.is_word("under") || self.is_word("with")) { return refused(self.pos(), TWICE); }
        Ok(selected)
    }

    fn spawn_options(pos: Pos) -> Diagnostic {
        Diagnostic::new(pos, "E_SPAWN_OPTIONS_UNSUPPORTED",
            "actor spawn options require typed initialization, scheduling/resource admission and runtime lowering")
    }

    /// Reject remaining clauses after any permitted class parents have been parsed.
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
    /// `define const`, `define pub const` or `pub define const`: how many
    /// tokens stand before the type. A module checks who may see it.
    fn constant_ahead(&self) -> Option<usize> {
        let words = [self.word_at(0), self.word_at(1), self.word_at(2)];
        match words {
            [Some("define"), Some("const"), _] => Some(2),
            [Some("define"), Some("pub"), Some("const")] | [Some("pub"), Some("define"), Some("const")] => Some(3),
            _ => None,
        }
    }

    /// `T name = value;` or `T name as value;`
    fn parse_file_constant(&mut self) -> R<ConstDecl> {
        let at = self.pos();
        if self.is_word("mut") {
            return Err(Diagnostic::new(at, "E_GLOBAL_MUTABLE", "a file or namespace holds no variables: a constant cannot be 'mut'"));
        }
        let ty = if self.eat_word(crate::linker::CONSTANT_IMPORT) { None } else { Some(self.parse_type()?) };
        if ty.is_some_and(|ty| !matches!(ty, Type::Int | Type::Bool | Type::Float | Type::Str)) {
            return Err(unsupported(at, "constants that are not int, bool, double or string"));
        }
        let (name, pos) = self.ident("a constant name")?;
        if !self.eat(&Tok::Assign) && !self.eat_word("as") { return Err(self.expected("'=' or 'as' and the value of the constant")); }
        let value = self.parse_expr()?;
        if !self.eat(&Tok::Semi) { return Err(self.expected("';'")); }
        Ok(ConstDecl { name, pos, ty, value })
    }

    fn parse_enum(&mut self) -> R<EnumDecl> {
        let (name, pos) = self.ident("an enum name")?;
        reject_intrinsic_type_name(&name, pos)?;
        let params = self.enum_type_params(&name)?;
        self.decl_head("enum")?;
        // `Name { A, B { x: int } }`, or `Name as A B end` without fields.
        let braced = self.eat(&Tok::LBrace);
        if !braced { self.expect_word("as")?; }
        let mut variants: Vec<(String, Pos)> = Vec::new();
        let mut fields = Vec::new();
        while !(if braced { self.eat(&Tok::RBrace) } else { self.eat_word("end") }) {
            if variants.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_SOURCE_LIMIT",
                    format!("more than {MAX_MEMBERS} enum variants"),
                ));
            }
            let (v, vpos) = self.ident("an enum variant or 'end'")?;
            match self.peek() {
                Tok::LParen => {
                    let close = (self.i..self.toks.len()).find(|&at| self.toks[at].tok == Tok::RParen);
                    let method = close.and_then(|at| self.toks.get(at + 1)).is_some_and(|t|
                        matches!(t.tok, Tok::Colon | Tok::LBrace));
                    return Err(unsupported(self.pos(), if method { "a method in an enum" }
                        else { "a variant field in parentheses (write { name: type })" }));
                }
                Tok::Assign => return Err(unsupported(self.pos(), "enum variants with explicit values")),
                Tok::Comma if !braced => return Err(self.expected("an enum variant on its own line")),
                _ => {}
            }
            let has_fields = self.eat(&Tok::LBrace);
            fields.push(if has_fields { self.parse_variant_fields(&name, &v)? } else { Vec::new() });
            if braced && !self.eat(&Tok::Comma) && *self.peek() != Tok::RBrace {
                return Err(self.expected("',' or '}' after an enum variant"));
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
        Ok(EnumDecl { name, pos, params, variants, fields })
    }

    /// After `High {`: `by: int, note: String }`. `int by` is the same as `by: int`.
    /// `<T, E = String>` after the name of a declared enum.
    fn enum_type_params(&mut self, name: &str) -> R<Vec<(String, Pos, Option<Type>)>> {
        let mut params: Vec<(String, Pos, Option<Type>)> = Vec::new();
        if !self.eat(&Tok::Lt) { return Ok(params); }
        loop {
            let (param, pos) = self.ident("the name of a type parameter")?;
            if params.iter().any(|other| other.0 == param) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("type parameter '{param}' of {name} is declared twice")));
            }
            if *self.peek() == Tok::Colon || self.is_word("extends") {
                return Err(unsupported(self.pos(), "a bound on a type parameter of an enum"));
            }
            let default = if self.eat(&Tok::Assign) { Some(self.parse_type()?) } else { None };
            if default.is_none() && params.last().is_some_and(|last| last.2.is_some()) {
                return Err(Diagnostic::new(pos, "E_SYNTAX", format!("type parameter '{param}' needs a default, like the one before it")));
            }
            params.push((param, pos, default));
            if params.len() > 8 { return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "more than 8 type parameters")); }
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(Tok::Gt, "'>' after type parameters")?;
        Ok(params)
    }

    fn parse_variant_fields(&mut self, name: &str, variant: &str) -> R<Vec<(String, Type, Pos)>> {
        let mut fields: Vec<(String, Type, Pos)> = Vec::new();
        while !self.eat(&Tok::RBrace) {
            if fields.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", format!("more than {MAX_MEMBERS} fields in {name}.{variant}")));
            }
            let (field, ty, pos) = if *self.peek_at(1) == Tok::Colon {
                let (field, pos) = self.ident("a field name")?;
                self.advance();
                (field, self.parse_type()?, pos)
            } else {
                let ty = self.parse_type()?;
                let (field, pos) = self.ident("a field name")?;
                (field, ty, pos)
            };
            if fields.iter().any(|(other, ..)| *other == field) {
                return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("duplicate field '{field}' in {name}.{variant}")));
            }
            fields.push((field, ty, pos));
            if !self.eat(&Tok::Comma) && *self.peek() != Tok::RBrace {
                return Err(self.expected("',' or '}' after a field"));
            }
        }
        Ok(fields)
    }

    /// `{ a, b }` and then `->` or `when`: the fields of a pattern. A block that
    /// starts here instead is the body of the arm.
    fn pattern_fields_ahead(&self) -> bool {
        if *self.peek() != Tok::LBrace { return false; }
        let mut at = 1;
        while matches!(self.peek_at(at), Tok::Ident(_)) {
            at += 1;
            if *self.peek_at(at) != Tok::Comma { break; }
            at += 1;
        }
        *self.peek_at(at) == Tok::RBrace && (*self.peek_at(at + 1) == Tok::Arrow
            || matches!(self.peek_at(at + 1), Tok::Ident(word) if word == "when" || word == "as"))
    }

    /// The rest of `Level.High { by }` or `High { by }`, after the variant.
    fn variant_pattern(&mut self, owner: Option<String>, variant: String) -> R<Pattern> {
        let named = self.pattern_fields_ahead();
        let mut names = Vec::new();
        if named {
            self.advance();
            while !self.eat(&Tok::RBrace) {
                names.push(self.ident("a field name")?);
                self.eat(&Tok::Comma);
            }
        }
        if self.is_word("as") || *self.peek() == Tok::Dot {
            return Err(unsupported(self.pos(), "naming the whole variant with 'as'; name its fields in braces"));
        }
        Ok(match owner {
            Some(owner) if !named => Pattern::Variant(owner, variant),
            owner => Pattern::Fields { owner, variant, names },
        })
    }

    /// `{ name: value, ... }` after `Level.High`. A block cannot start like this,
    /// except with the label of a loop.
    fn variant_value_ahead(&self, owner: &Expr, variant: &str) -> bool {
        let upper = |name: &str| name.chars().next().is_some_and(|c| c.is_uppercase());
        *self.peek() == Tok::LBrace && upper(variant)
            && matches!(&owner.kind, ExprKind::Var(name) if upper(crate::module_lower::own_name(name)))
            && matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Colon
            && !matches!(self.peek_at(3), Tok::Ident(word) if matches!(word.as_str(), "for" | "while" | "loop" | "do"))
    }

    /// The fields of `Level.High { by: 2 }`, from `{`.
    fn parse_variant_value(&mut self, owner: &str, variant: &str) -> R<ExprKind> {
        self.advance();
        let (mut labels, mut values) = (Vec::new(), Vec::new());
        while !self.eat(&Tok::RBrace) {
            if labels.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", format!("more than {MAX_MEMBERS} fields in {owner}.{variant}")));
            }
            labels.push(self.ident("a field name")?.0);
            self.expect(Tok::Colon, "':' after a field name")?;
            values.push(self.parse_expr()?);
            if !self.eat(&Tok::Comma) && *self.peek() != Tok::RBrace {
                return Err(self.expected("',' or '}' after a field"));
            }
        }
        Ok(ExprKind::New(crate::ast::variant_name(owner, variant, &labels), values))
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

    /// Restricted, non-emitting grammar probe for an actor-local flat machine.
    /// No state schema, runtime dispatch, effect or ownership authority is created.
    fn parse_flat_actor_machine(&mut self) -> R<FlatActorMachine> {
        use std::collections::{BTreeMap, BTreeSet};
        let pos = self.pos();
        self.expect_word("state")?;
        self.expect_word("machine")?;
        self.expect_word("as")?;
        let mut initial = None;
        let mut nodes = BTreeMap::<String, BTreeMap<String, String>>::new();
        let mut edge_count = 0usize;
        let mut terminals = BTreeSet::new();
        while !self.eat_word("end") {
            if self.eat_word("initial") {
                self.expect_word("state")?;
                let (name, at) = self.ident("an initial state name")?;
                self.expect(Tok::Semi, "';'")?;
                if initial.replace(name).is_some() {
                    return Err(Diagnostic::new(at, "E_MACHINE_GRAPH", "duplicate initial state"));
                }
                continue;
            }
            if nodes.len() >= MAX_MEMBERS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many machine nodes"));
            }
            let terminal = self.eat_word("final");
            self.expect_word("state")?;
            let (name, at) = self.ident("a behavioral state name")?;
            if nodes.contains_key(&name) {
                return Err(Diagnostic::new(at, "E_MACHINE_GRAPH", "duplicate behavioral state"));
            }
            let mut edges = BTreeMap::new();
            if terminal {
                terminals.insert(name.clone());
                self.expect(Tok::Semi, "';'")?;
            } else {
                self.expect_word("as")?;
                while !self.eat_word("end") {
                    self.expect_word("on")?;
                    let (event, event_pos) = self.ident("an event name")?;
                    self.expect(Tok::LParen, "'('")?;
                    self.expect(Tok::RParen, "')' (payload-free probe only)")?;
                    self.expect(Tok::Arrow, "'->'")?;
                    let (target, _) = self.ident("a successor state name")?;
                    self.expect(Tok::Semi, "';'")?;
                    edge_count += 1;
                    if edge_count > MAX_MEMBERS {
                        return Err(Diagnostic::new(event_pos, "E_SOURCE_LIMIT", "too many machine transitions"));
                    }
                    if edges.insert(event, target).is_some() {
                        return Err(Diagnostic::new(event_pos, "E_MACHINE_GRAPH", "duplicate event in state"));
                    }
                }
            }
            if !terminal && edges.is_empty() {
                return Err(Diagnostic::new(at, "E_MACHINE_GRAPH", "nonterminal state requires an outgoing transition"));
            }
            nodes.insert(name, edges);
        }
        let initial = initial.ok_or_else(|| Diagnostic::new(pos, "E_MACHINE_GRAPH", "missing initial state"))?;
        if !nodes.contains_key(&initial)
            || nodes.values().flat_map(|edges| edges.values()).any(|target| !nodes.contains_key(target))
        {
            return Err(Diagnostic::new(pos, "E_MACHINE_GRAPH", "unknown initial or successor state"));
        }
        let mut seen = BTreeSet::new();
        let mut pending = vec![initial.clone()];
        while let Some(name) = pending.pop() {
            if seen.insert(name.clone()) {
                pending.extend(nodes[&name].values().cloned());
            }
        }
        if seen.len() != nodes.len() {
            return Err(Diagnostic::new(pos, "E_MACHINE_GRAPH", "unreachable behavioral state"));
        }
        let ids: BTreeMap<String, usize> = nodes.keys().cloned().enumerate().map(|(i, n)| (n, i)).collect();
        let initial = ids[&initial];
        let nodes = nodes.into_iter().map(|(name, edges)| {
            let terminal = terminals.contains(&name);
            let transitions = edges.into_iter().map(|(event, target)| (event, ids[&target])).collect();
            FlatMachineNode { name, terminal, transitions }
        }).collect();
        Ok(FlatActorMachine { pos, initial, nodes })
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
            let explicit_visibility = self.is_word("pub") || self.is_word("private");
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
            // Route a susp receive through the same sealed mailbox checks
            // as mtd receive. A handler without a suspension point runs in
            // one mailbox turn. Only susp/suspends admits await. Persistence
            // hooks still require their separate susp fnc signature below.
            let mut suspending_receive = false;
            if actor && matches!(self.word_at(0), Some("mtd" | "susp" | "suspends"))
                && self.word_at(1) == Some("receive")
            {
                suspending_receive = self.word_at(0) != Some("mtd");
                self.advance();
            }
            let word = self.word_at(0).map(str::to_owned);
            if word.as_deref() == Some("method")
                && matches!(self.peek_at(1), Tok::Ident(_))
                && matches!(self.peek_at(2), Tok::LParen | Tok::Lt)
            {
                return Err(Diagnostic::new(mpos, "E_SYNTAX", "obsolete method introducer; use mtd"));
            }
            if visibility == FieldVisibility::Package
                && (matches!(word.as_deref(), Some("static" | "constructor" | "fnc" | "receive"))
                    || (matches!(word.as_deref(), Some("mtd"))
                        && matches!(self.peek_at(1), Tok::Ident(_))
                        && matches!(self.peek_at(2), Tok::LParen | Tok::Lt))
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
                    let params = self.parse_params(false)?;
                    let body = self.parse_block()?;
                    m.ctor = Some(Constructor { pos: mpos, params, body });
                }
                Some("state") if actor && self.word_at(1) == Some("machine")
                    && self.word_at(2) == Some("as") => {
                    if explicit_visibility {
                        return Err(Diagnostic::new(mpos, "E_SYNTAX", "state machine cannot have visibility modifiers"));
                    }
                    if m.machine.is_some() {
                        return Err(Diagnostic::new(mpos, "E_MACHINE_GRAPH", "duplicate state machine"));
                    }
                    m.machine = Some(self.parse_flat_actor_machine()?);
                }
                Some("state") if actor && *self.peek_at(1) == Tok::LBrace => {
                    if explicit_visibility || m.storage.is_some() {
                        return Err(Diagnostic::new(mpos, "E_SYNTAX", "duplicate or modified actor state container"));
                    }
                    self.advance();
                    self.expect(Tok::LBrace, "'{' after state")?;
                    let mut fields: Vec<Field> = Vec::new();
                    while !self.eat(&Tok::RBrace) {
                        if fields.len() >= 64 {
                            return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many sealed state fields"));
                        }
                        let word = match self.word_at(0) {
                            Some(w @ ("let" | "val")) => w.to_owned(),
                            Some("pub") => {
                                return Err(Diagnostic::new(
                                    self.pos(),
                                    "E_SEALED",
                                    "actor state is never public; a field is 'let' or 'val' in the state block",
                                ));
                            }
                            _ => return Err(self.expected("'let' or 'val' in a state block")),
                        };
                        if !self.inspect_machines {
                            fields.push(self.parse_declared_field(&word, FieldVisibility::Private, true)?);
                            continue;
                        }
                        self.expect_word("let")?;
                        let parsed = self.parse_type_first_field(FieldVisibility::Private, FieldMode::ActorState, FieldBinding::ActorState, false)?;
                        if !matches!(parsed.field.ty, Type::Int | Type::Bool) {
                            return Err(unsupported(parsed.field.pos, "non-scalar sealed actor state"));
                        }
                        // Match the Java preflight: this profile retains only
                        // literal scalar initializers, not untyped call/effect ASTs.
                        let literal_matches = match (parsed.field.ty, parsed.field.init.as_ref().map(|e| &e.kind)) {
                            (Type::Int, Some(ExprKind::Int(Some(n)))) => *n <= i64::MAX as u64,
                            (Type::Bool, Some(ExprKind::Bool(_))) => true,
                            _ => false,
                        };
                        if !literal_matches {
                            return Err(Diagnostic::new(parsed.field.pos, "E_STATE", "sealed actor state initializer must be a matching scalar literal"));
                        }
                        if fields.iter().any(|f| f.name == parsed.field.name) {
                            return Err(Diagnostic::new(parsed.field.pos, "E_DUPLICATE", "duplicate sealed state field"));
                        }
                        fields.push(parsed.field);
                    }
                    m.storage = Some((mpos, fields));
                }
                Some("state" | "let" | "val" | "var" | "final") if actor => {
                    return Err(Diagnostic::new(
                        mpos,
                        "E_ACTOR_FIELD",
                        "an actor keeps its fields in a state block: state { let int count = 0; }",
                    ));
                }
                Some("final") => {
                    self.advance();
                    if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
                        let f = self.parse_named_field(visibility, actor)?;
                        m.fields.push(f);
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
                    let word = w.to_owned();
                    let field = self.parse_declared_field(&word, visibility, actor)?;
                    m.fields.push(field);
                }
                Some("fnc") => {
                    self.advance();
                    let method = self.parse_method(public, false, override_member)?;
                    m.methods.push(method);
                }
                Some("mtd")
                    if (matches!(self.peek_at(1), Tok::Ident(_))
                        && matches!(self.peek_at(2), Tok::LParen | Tok::Lt))
                        || Self::return_first_header_tokens(&self.toks[self.i+1..]) =>
                {
                    // Keep mtd() and method() as ordinary callable names.
                    self.advance();
                    let method = self.parse_method(public, false, override_member)?;
                    m.methods.push(method);
                }
                Some(marker @ (crate::target_syntax::MUTABLE_CLASS_RECEIVER
                    | crate::target_syntax::READONLY_CLASS_RECEIVER)) if !actor => {
                    let mutable = marker == crate::target_syntax::MUTABLE_CLASS_RECEIVER;
                    self.advance();
                    let mut method = self.parse_method(public, false, override_member)?;
                    method.mutable_receiver = mutable;
                    method.readonly_receiver = !mutable;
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
                    let r = self.parse_receive(owner, suspending_receive)?;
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
                    let mut f = self.parse_type_first_field(
                        visibility, FieldMode::Constructor, FieldBinding::Let, false
                    )?;
                    f.field.implicit_binding = true;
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

    /// A field that starts with `let`, `val` or `const`; the parser is at that word.
    fn parse_declared_field(&mut self, word: &str, visibility: FieldVisibility, actor: bool) -> R<Field> {
        let (mode, binding) = match (word, actor) {
            ("let", true) => (FieldMode::ActorState, FieldBinding::ActorState),
            ("let", false) => (FieldMode::Constructor, FieldBinding::Let),
            ("val", _) => (FieldMode::Final, FieldBinding::Val),
            _ => (FieldMode::Final, FieldBinding::Const),
        };
        self.advance();
        // In 'val mut T x', val still forbids name rebinding while
        // mut requests separately checked writes through the object.
        let referent_mutable = self.eat_word("mut");
        if matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon {
            return Err(self.expected("a field type before the field name"));
        }
        let f = self.parse_type_first_field(visibility, mode, binding, referent_mutable)?;
        if f.init_was_colon && !(actor && word != "const") {
            return Err(Diagnostic::new(
                f.field.pos,
                "E_SYNTAX",
                "a 'let'/'val'/'const' field initializer uses '='",
            ));
        }
        Ok(f.field)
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
            implicit_binding: false,
            referent_mutable: false,
            init: Some(init),
        })
    }

    /// `type name (":" | "=") expr`, or `T name;` for a class field that its
    /// constructor assigns.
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
        } else if binding.may_defer() {
            // No runtime fallback value is synthesized: the checker proves
            // that the constructor assigns the field before any read.
            self.terminator()?;
            return Ok(TypeFirstField {
                field: Field {
                    name, pos, ty, visibility, mode, binding,
                    implicit_binding: false, referent_mutable, init: None,
                },
                init_was_colon: false,
            });
        } else {
            return Err(unsupported(self.pos(),
                "'const' and actor fields without an initializer"));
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
                implicit_binding: false,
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

    /// The receiver a method writes out, after its opening parenthesis:
    /// `(mut self)(int n)`, `(mut this)(int n)`, `(mut self, int n)`, or the
    /// same without `mut`. A written receiver never adds a value slot.
    /// `self peer` stays a typed formal: its second identifier is a name.
    fn parse_written_receiver(&mut self) -> R<Option<WrittenReceiver>> {
        let Some((receiver, own_list)) = self.written_receiver() else { return Ok(None) };
        self.i += 1 + usize::from(receiver.mutable);
        if own_list {
            self.i += 2;
        } else if self.eat(&Tok::Comma) {
            if *self.peek() == Tok::RParen {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "inline self receiver needs a following value formal after ','"));
            }
        } else {
            return Ok(Some(receiver));
        }
        if self.written_receiver().is_some() {
            return Err(Diagnostic::new(self.pos(), "E_DUPLICATE_RECEIVER", "a method names its receiver once"));
        }
        Ok(Some(receiver))
    }

    /// Reads the receiver at the cursor without moving. The flag says that it
    /// has its own parentheses; only that form may use a name other than `self`.
    fn written_receiver(&self) -> Option<(WrittenReceiver, bool)> {
        let mutable = self.is_word("mut");
        let at = usize::from(mutable);
        let name = self.word_at(at)?;
        let own_list = *self.peek_at(at + 1) == Tok::RParen && *self.peek_at(at + 2) == Tok::LParen;
        if name == "self" {
            let ends = matches!(self.peek_at(at + 1), Tok::Comma | Tok::RParen);
            return ends.then_some((WrittenReceiver { mutable, alias: None }, own_list));
        }
        (own_list && !is_reserved(name))
            .then(|| (WrittenReceiver { mutable, alias: Some(name.to_owned()) }, true))
    }

    /// Reads `name` as `self` from here on and returns the tokens to restore.
    /// Member names (`x.name`) and labels (`name: value`) are left alone.
    fn rename_receiver(&mut self, name: &str) -> Vec<Token> {
        let original = self.toks.clone();
        for n in self.i..self.toks.len() {
            let member = n > 0 && original[n - 1].tok == Tok::Dot;
            let label = original.get(n + 1).is_some_and(|t| t.tok == Tok::Colon);
            if !member && !label && matches!(&original[n].tok, Tok::Ident(word) if word == name) {
                self.toks[n].tok = Tok::Ident("self".to_owned());
            }
        }
        original
    }

    /// Normalize name-first and return-first headers to one callable signature.
    /// The left arrow is a single lexical token and never a value operator.
    fn parse_named_callable_header(
        &mut self, what: &'static str, allow_inline_self: bool,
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
        let receiver = if what == "a method name" {
            let at = self.pos();
            let receiver = self.parse_written_receiver()?;
            if receiver.is_some() && !allow_inline_self {
                return Err(unsupported(at, "static methods cannot declare self receivers"));
            }
            if self.in_actor && receiver.as_ref().is_some_and(|r| r.mutable || r.alias.is_some()) {
                return Err(unsupported(at, "written actor receivers other than 'self'"));
            }
            receiver
        } else {
            None
        };
        let params = self.parse_params(what == "a function name")?;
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
            name, pos, receiver, params, ret, infer, arrow_type, colon_type, return_first: return_first || angle_type,
        })
    }

    /// Method head after `mtd`/`fnc`/legacy `method`/`static fnc` keywords.
    fn parse_method(&mut self, public: bool, is_static: bool, override_member: bool) -> R<Method> {
        let CallableHeader {
            name, pos, receiver, params, ret, infer, arrow_type, colon_type, return_first,
        } = self.parse_named_callable_header("a method name", !is_static)?;
        // For an explicit inferred result, the comma/end body still has a
        // checked tail return, never a silently discarded terminal expression.
        let alias = receiver.as_ref().and_then(|r| r.alias.clone());
        let original = alias.as_ref().map(|name| self.rename_receiver(name));
        let start = self.i;
        self.state_effects = self.parse_state_effects()?;
        let body = self.parse_callable_body(arrow_type, colon_type, return_first,
            if infer { Type::Int } else { ret });
        self.state_effects = None;
        let body = body?;
        if let (Some(name), Some(original)) = (alias, original) {
            self.toks = original;
            if let Some(token) = self.toks[start..self.i].iter()
                .find(|t| matches!(&t.tok, Tok::Ident(word) if word == "self")) {
                return Err(Diagnostic::new(token.pos, "E_UNBOUND",
                    format!("this method names its receiver '{name}', not 'self'")));
            }
        }
        let ret = if infer { self.infer_callable_return(&body, &params)? } else { ret };
        Ok(Method {
            name,
            pos,
            public,
            is_static, override_member,
            mutable_receiver: receiver.as_ref().is_some_and(|r| r.mutable),
            readonly_receiver: receiver.is_some_and(|r| !r.mutable),
            params,
            ret,
            body,
        })
    }

    /// The one receive parameter is always ActorMail<T>; a bare message type
    /// is refused, never wrapped.
    fn parse_receive(&mut self, owner: &str, suspends: bool) -> R<Receive> {
        let pos = self.pos();
        self.advance();
        self.expect(Tok::LParen, "'('")?;
        if !self.is_word("ActorMail") {
            return Err(Diagnostic::new(
                self.pos(), "E_TYPE",
                format!("actor mailbox handler '{owner}.receive' parameter must be ActorMail<T>"),
            ));
        }
        self.advance();
        if *self.peek() != Tok::Lt {
            return Err(Diagnostic::new(
                self.pos(), "E_TYPE",
                "ActorMail requires an explicit payload type, for example ActorMail<int>",
            ));
        }
        self.advance();
        let payload = self.parse_type()?;
        self.expect(Tok::Gt, "'>'")?;
        let (mail, _) = self.ident("a mail parameter name")?;
        if *self.peek() == Tok::Comma {
            return Err(Diagnostic::new(self.pos(), "E_TYPE",
                format!("actor mailbox handler '{owner}.receive' takes exactly one typed message parameter")));
        }
        self.expect(Tok::RParen, "')'")?;
        let (result, inferred) = self.parse_return_spec(&[])?;
        if inferred || result != Type::Void {
            return Err(Diagnostic::new(pos, "E_TYPE",
                format!("actor mailbox handler '{owner}.receive' must explicitly return void")));
        }
        self.state_effects = self.parse_state_effects()?;
        self.in_suspending = suspends;
        let body = self.parse_block();
        self.in_suspending = false;
        self.state_effects = None;
        let body = body?;
        Ok(Receive { pos, mail, payload, suspends, body })
    }

    /// `using state.read, state.write` after the return type of an actor's
    /// receive or method (atto-spec actor-attached-state-and-lifecycle-v1).
    /// A callable that leaves the clause out is still accepted here.
    fn parse_state_effects(&mut self) -> R<Option<(bool, bool)>> {
        if !self.in_actor || !self.eat_word("using") {
            return Ok(None);
        }
        let (mut read, mut write) = (false, false);
        loop {
            let pos = self.pos();
            self.expect_word("state")?;
            self.expect(Tok::Dot, "'.' in a state effect")?;
            let (name, _) = self.ident("read or write")?;
            let seen = match name.as_str() {
                "read" => &mut read,
                "write" => &mut write,
                _ => return Err(Diagnostic::new(pos, "E_EFFECT",
                    format!("unknown state effect 'state.{name}'; use state.read or state.write"))),
            };
            if std::mem::replace(seen, true) {
                return Err(Diagnostic::new(pos, "E_EFFECT", format!("state.{name} is declared twice")));
            }
            if !self.eat(&Tok::Comma) {
                return Ok(Some((read, write)));
            }
        }
    }

    /// A guard needs its effect when the callable declares any.
    fn require_state_effect(&self, write: bool, pos: Pos) -> R<()> {
        match self.state_effects {
            Some((read, writes)) if !(if write { writes } else { read }) => {
                let mode = if write { "write" } else { "read" };
                Err(Diagnostic::new(pos, "E_EFFECT",
                    format!("critical-{mode} requires 'using state.{mode}' on this receive or method")))
            }
            _ => Ok(()),
        }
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
    fn parse_params(&mut self, allow_omittable: bool) -> R<Vec<Param>> {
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
                let p = self.parse_param(allow_omittable)?;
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
        let public_prefix = self.eat_word("pub");
        if self.eat_word("define") {
            if !public_prefix { self.eat_word("pub"); }
            if !self.is_word("fnc") && !self.is_return_first_header() {
                return Err(self.expected("'fnc' or return-first callable after 'define'"));
            }
        }
        let is_pure = self.eat_word("pure");
        if self.is_word("private") {
            return Err(unsupported(self.pos(), "'private' visibility"));
        }
        // Explicit negative suspension color, restricted to named fnc/routine
        // headers in this pilot. Do not globally reserve these identifiers.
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
        // Keyword-free and receiverless mtd forms both require a
        // return-first declaration, never a name-first or receiver form.
        if !has_keyword && !self.is_return_first_header() {
            if let Some(w) = self.word_at(0) {
                if matches!(w, "val" | "let" | "var") {
                    return Err(Diagnostic::new(self.pos(), "E_GLOBAL_MUTABLE", format!(
                        "a file or namespace holds no variables, so '{w}' cannot stand here; write 'define const' for a value that never changes")));
                }
                if UNSUPPORTED_STMT.contains(&w) || w == "const" {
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
            name, pos, receiver: _, params, ret, infer, arrow_type, colon_type, return_first,
        } = self.parse_named_callable_header("a function name", false)?;
        // Record literal scalar or explicit infer name-first clauses, never
        // aliases, typeof or prefix forms. Inference is not a missing clause.
        let clause = if self.return_clause_sites.is_some() && !return_first
            && self.i >= 2 && (arrow_type || colon_type) {
            let marker = &self.toks[self.i - 2];
            let ty = &self.toks[self.i - 1];
            match (&marker.tok, &ty.tok, ret) {
                (Tok::Colon | Tok::Arrow, Tok::Ident(s), _) if infer && s == "infer" =>
                    Some((marker.pos, ty.pos, "infer")),
                (Tok::Colon | Tok::Arrow, Tok::Ident(s), Type::Int) if !infer && s == "int" =>
                    Some((marker.pos, ty.pos, "int")),
                (Tok::Colon | Tok::Arrow, Tok::Ident(s), Type::Bool) if !infer && s == "bool" =>
                    Some((marker.pos, ty.pos, "bool")),
                _ => None,
            }
        } else { None };
        let declared_effects = self.parse_effect_clauses()?;
        let body_start = if *self.peek() == Tok::LBrace { Some(self.pos()) } else { None };
        if is_pure && is_generator {
            return Err(Diagnostic::new(pos, "E_PURE",
                "pure generator effects require verified continuation semantics"));
        }
        if is_suspending && (is_generator || is_pure) {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                "suspending generators and pure suspending callables need separate effect semantics"));
        }
        if is_generator && ret != Type::GeneratorInt {
            return Err(Diagnostic::new(pos, "E_TYPE",
                "a 'fnc *gen' declaration must return Generator<int> in this frontend stage"));
        }
        self.in_generator = is_generator;
        self.in_suspending = is_suspending;
        let previous_stage = self.named_stage_allowed;
        self.named_stage_allowed = ordinary_fnc && !is_generator && !is_suspending && !infer
            && declared_effects.is_none() && *self.peek() == Tok::LBrace;
        self.in_extension = params.first().is_some_and(|p| p.name == crate::extension_methods::RECEIVER);
        let parsed = self.parse_callable_body(arrow_type, colon_type, return_first,
            if infer { Type::Int } else { ret });
        self.in_extension = false;
        self.named_stage_allowed = previous_stage;
        self.in_generator = false;
        self.in_suspending = false;
        let body = parsed?;
        if let (Some((clause_start, type_start, type_text)), Some(body_start), Some(sites)) =
            (clause, body_start, self.return_clause_sites.as_mut()) {
            if self.i > 0 && self.toks[self.i - 1].tok == Tok::RBrace {
                sites.push(ReturnClauseSite { name: name.clone(),
                    spelling: if infer {
                        if colon_type { "named-infer-colon" } else { "named-infer-arrow" }
                    } else if colon_type { "colon" } else { "named-arrow" },
                    clause_start, type_start, type_text, body_start,
                    body_close: self.toks[self.i - 1].pos });
            }
        }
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
            // Accept both canonical `throws Error` and established
            // `throws(Error)` spellings; they carry the same typed effect.
            let grouped = *self.peek_at(1) == Tok::LParen;
            if !grouped && !matches!(self.peek_at(1), Tok::Ident(_)) {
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
            self.advance(); // throws/raises/panics
            if grouped { self.advance(); } // opening '('
            let (ty, ty_pos) = self.ident("an Error type in the effect clause")?;
            if ty != "Error" {
                return Err(Diagnostic::new(ty_pos, "E_TYPE",
                    format!("'{kind}' admits only the built-in Error in this browser slice, found '{ty}'")));
            }
            if grouped {
                if self.eat(&Tok::Comma) {
                    return Err(Diagnostic::new(self.pos(), "E_DUPLICATE",
                        format!("duplicate Error type in '{kind}' effect clause")));
                }
                self.expect(Tok::RParen, "')' to close the effect clause")?;
            }
            // A comma may separate typed effect clauses in either spelling.
            if *self.peek() == Tok::Comma
                && matches!(self.word_at(1), Some("throws" | "raises" | "panics"))
                && matches!(self.peek_at(2), Tok::LParen | Tok::Ident(_))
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
                let (ty, ty_pos) = self.ident("the caught Error type or a catch binding name")?;
                let binder = if *self.peek() == Tok::RParen && ty != "Error" {
                    ty // `catch (err)` takes every ordinary error
                } else if ty != "Error" {
                    return Err(Diagnostic::new(ty_pos, "E_TYPE",
                        "this browser slice catches only the built-in Error"));
                } else {
                    self.ident("a catch binding name")?.0
                };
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

    /// Parse a factory pipeline input. A parenthesized argument list
    /// supplies multiple factory arguments in source order; a single scalar
    /// is one argument. Do not send the closure-producing stage through the
    /// ordinary named-function-only pipeline parser.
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

    // Trial parsing must not change the ordinary literal-write defer lane.
    // Commit only if the checked input parser reaches an inline factory.
    fn try_cleanup_pipeline_args(&mut self) -> Option<Vec<Expr>> {
        let mut trial = self.clone();
        let args = trial.parse_cleanup_pipeline_args().ok()?;
        *self = trial;
        Some(args)
    }

    fn parse_nullary_cleanup_body(&mut self) -> R<Vec<Stmt>> {
        if !self.eat_word("_") {
            self.expect(Tok::Pipe, "'_' or '||' for the zero-argument deferred cleanup")?;
            self.expect(Tok::Pipe, "empty '||' for the deferred cleanup")?;
        }
        self.expect(Tok::Arrow, "'->' before the deferred cleanup body")?;
        self.parse_block()
    }

    /// A deferred cleanup can be a block, a zero-argument lambda, or a
    /// factory with explicit, single-evaluation captures.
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
        } else if let Some(args) = self.try_cleanup_pipeline_args() {
            let grouped = self.eat(&Tok::LParen);
            let params = self.parse_cleanup_factory_params()?;
            self.expect(Tok::Arrow, "'->' after the defer factory parameters")?;
            let body = self.parse_nullary_cleanup_body()?;
            if grouped { self.expect(Tok::RParen, "')' after the defer factory")?; }
            (params, body, args)
        } else {
            // Bounded synchronous profile: a direct call or simple assignment
            // is delayed as a single statement in the existing cleanup body.
            // No implicit callable-value invocation, by-reference capture or
            // await is admitted until its typed lifetime/effect lowering exists.
            let expr = self.parse_expr()?;
            let stmt = if self.eat(&Tok::Assign) {
                let ExprKind::Var(name) = expr.kind else {
                    return Err(Diagnostic::new(pos, "E_ASSIGN_TARGET",
                        "braceless defer assignment requires a simple local target"));
                };
                let value = self.parse_expr()?;
                Stmt::Assign { name, value, pos }
            } else if matches!(&expr.kind, ExprKind::Call(..)) {
                Stmt::Expr(expr)
            } else {
                return Err(unsupported(pos,
                    "defer callable values or other braceless forms without typed callback lowering"));
            };
            (Vec::new(), vec![stmt], Vec::new())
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

    // General callable aggregate formals still require a typed aggregate ABI.
    fn reject_unlowered_callable_pattern(&self) -> R<()> {
        if matches!(self.peek(), Tok::LParen | Tok::LBrace) ||
            (matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::LBrace) {
            return Err(unsupported(self.pos(), "callable aggregate parameter patterns (typed root projections)"));
        }
        Ok(())
    }

    fn parse_param(&mut self, allow_omittable: bool) -> R<Param> {
        let pos = self.pos();
        self.reject_unlowered_callable_pattern()?;
        if self.is_word("structural") {
            return Err(unsupported(pos, "structural parameters"));
        }
        let receives = self.receiving_modifiers()?;
        let (mut param, writes) = self.parse_unmarked_param(allow_omittable && receives.is_none())?;
        if writes && receives.is_some_and(|r| r.writes) {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "duplicate mut formal"));
        }
        let receives = if writes { Some(Receives { rebind: receives.is_some(), writes }) } else { receives };
        if let Some(marker) = receives {
            if param.mutable {
                return Err(Diagnostic::new(pos, "E_SYNTAX", "duplicate mut formal"));
            }
            // Every closed profile that refuses a rebindable formal refuses this too.
            param.mutable = marker.rebind;
            param.receives = Some(marker);
        }
        Ok(param)
    }

    /// `mut`, `rebind` or `rebind mut` in front of a parameter. `rebind` stays
    /// usable as a type or parameter name: `(rebind x)`, `(rebind: int)`.
    fn receiving_modifiers(&mut self) -> R<Option<Receives>> {
        let pos = self.pos();
        let rebind = self.is_word("rebind") && match self.peek_at(1) {
            Tok::Ident(_) => !matches!(self.peek_at(2),
                Tok::Comma | Tok::RParen | Tok::Question | Tok::Assign),
            Tok::LParen | Tok::LBracket => true,
            _ => false,
        };
        if rebind { self.advance(); }
        let writes = self.eat_word("mut");
        if writes && self.is_word("mut") || rebind && self.is_word("rebind") && self.word_at(1).is_some() {
            return Err(Diagnostic::new(pos, "E_SYNTAX", "duplicate parameter modifier"));
        }
        let operator = matches!(self.word_at(0),
            Some("take" | "move" | "borrow" | "share" | "copy")) && *self.peek_at(1) == Tok::Bang;
        if operator {
            return Err(Diagnostic::new(pos, "E_SIGNATURE",
                "ownership operators belong to call sites; mark the parameter 'mut' or 'rebind'"));
        }
        Ok((rebind || writes).then_some(Receives { rebind, writes }))
    }

    /// The parameter, and whether a name-first `x: mut T` marks it.
    fn parse_unmarked_param(&mut self, allow_omittable: bool) -> R<(Param, bool)> {
        let name_first = matches!(self.peek(), Tok::Ident(_))
            && (*self.peek_at(1) == Tok::Colon
                || (*self.peek_at(1) == Tok::Question && *self.peek_at(2) == Tok::Colon));
        if name_first {
            let (name, pos) = self.ident("a parameter name")?;
            let omittable = !self.default_pair() && !self.none_fallback() && self.eat(&Tok::Question);
            self.expect(Tok::Colon, "':' after parameter name")?;
            let writes = self.eat_word("mut");
            let ty = self.parse_type_in_context(false, true)?;
            let mutable = self.eat_word("mut");
            return self.finish_param(name, ty, mutable, omittable, allow_omittable && !writes, pos)
                .map(|param| (param, writes));
        }
        let ty = self.parse_type_in_context(false, true)?;
        let mutable = self.eat_word("mut");
        let (name, pos) = self.ident("a parameter name")?;
        let omittable = !self.default_pair() && !self.none_fallback() && self.eat(&Tok::Question);
        self.finish_param(name, ty, mutable, omittable, allow_omittable, pos).map(|param| (param, false))
    }

    // Keep '?' tokens separate from propagation and ternary. Only adjacent
    // pairs in formal-default position are coalescing delimiters.
    fn default_pair(&self) -> bool { self.adjacent_question(Tok::Question) }
    fn none_fallback(&self) -> bool { self.adjacent_question(Tok::Assign) }

    fn adjacent_question(&self, next: Tok) -> bool {
        if *self.peek() != Tok::Question || *self.peek_at(1) != next { return false; }
        let a = &self.toks[self.i].pos;
        let b = &self.toks[self.i + 1].pos;
        a.line == b.line && a.col.checked_add(1) == Some(b.col)
    }

    fn default_literal(&mut self, ty: Type) -> R<DefaultLiteral> {
        let pos = self.pos();
        if matches!(ty, Type::OptionInt | Type::OptionStr) && self.eat_word("None") {
            return Ok(DefaultLiteral::None);
        }
        let wrapped = matches!(ty, Type::OptionInt | Type::OptionStr) && self.eat_word("Some");
        if wrapped { self.expect(Tok::LParen, "'(' after Some")?; }
        if ty == Type::Bool {
            if self.eat_word("true") { return Ok(DefaultLiteral::Bool(true)); }
            if self.eat_word("false") { return Ok(DefaultLiteral::Bool(false)); }
            return Err(Diagnostic::new(pos, "E_DEFAULT_LITERAL", "expected a boolean literal default"));
        }
        if matches!(ty, Type::Str | Type::OptionStr) {
            let Tok::Str(text) = self.peek().clone() else {
                return Err(Diagnostic::new(pos, "E_DEFAULT_LITERAL", "expected a string literal default"));
            };
            self.advance();
            if wrapped { self.expect(Tok::RParen, "')' after Some payload")?; }
            return Ok(DefaultLiteral::Str(text));
        }
        let negative = self.eat(&Tok::Minus);
        let n = match self.peek() {
            Tok::Int(Some(n)) if *n <= i64::MAX as u64 => {
                if negative { -(*n as i64) } else { *n as i64 }
            }
            Tok::Int(None) if negative => i64::MIN,
            _ => return Err(Diagnostic::new(pos, "E_DEFAULT_LITERAL", "expected a bounded integer literal default")),
        };
        self.advance();
        if wrapped { self.expect(Tok::RParen, "')' after Some payload")?; }
        if !matches!(ty, Type::Int | Type::OptionInt) {
            return Err(Diagnostic::new(pos, "E_DEFAULT_LITERAL", "unsupported default payload type"));
        }
        Ok(DefaultLiteral::Int(n))
    }

    fn finish_param(&mut self, name: String, ty: Type, mutable: bool, omittable: bool,
        allow_omittable: bool, pos: Pos) -> R<Param> {
        if ty == Type::Void {
            return Err(Diagnostic::new(pos, "E_TYPE", "a parameter cannot have type void"));
        }
        let mut none_default = None;
        let mut omission_default = None;
        if self.eat(&Tok::Assign) {
            // A plain scalar default has exactly the same omission semantics
            // as ??=. Option defaults retain their distinct None clauses.
            if !matches!(ty, Type::Int | Type::Str | Type::Bool) || !allow_omittable || mutable || !omittable {
                return Err(unsupported(pos, "bare '=' default parameter values"));
            }
            omission_default = Some(self.default_literal(ty)?);
        }
        while self.default_pair() || self.none_fallback() {
            let pair = self.default_pair();
            let p = self.pos();
            self.advance();
            let question_pos = self.pos();
            self.advance();
            let equal_pos = self.pos();
            let omission = pair && *self.peek() == Tok::Assign && question_pos.line == equal_pos.line
                && question_pos.col.checked_add(1) == Some(equal_pos.col);
            if omission { self.advance(); }
            if !allow_omittable || mutable || (omission && (!omittable || omission_default.is_some()))
                || (!omission && (!matches!(ty, Type::OptionInt | Type::OptionStr) || none_default.is_some() || omission_default.is_some())) {
                return Err(Diagnostic::new(p, "E_DEFAULT_CLAUSE", "invalid, duplicate or out-of-order default clause"));
            }
            let value = self.default_literal(ty)?;
            if omission { omission_default = Some(value); } else { none_default = Some(value); }
        }
        if omittable && (!allow_omittable || mutable || !(matches!(ty, Type::OptionInt | Type::OptionStr | Type::OptionResultIntStr)
            || (matches!(ty, Type::Int | Type::Str | Type::Bool) && omission_default.is_some()))) {
            return Err(Diagnostic::new(pos, "E_OMITTABLE_DEFAULT",
                "omittable scalar requires a supported explicit default"));
        }
        Ok(Param { name, ty, mutable, omittable, none_default, omission_default, receives: None, pos })
    }

    // ----------------------------------------------------------- statements

    /// Braces, explicit begin/end and return-first bare statement/end use
    /// ordinary statement semantics. Preserve legacy arrow-type comma/end
    /// tail-expression behavior as a distinct, compatible body family.
    fn self_value(&self) -> ExprKind {
        if self.in_extension { ExprKind::Var(crate::extension_methods::RECEIVER.into()) } else { ExprKind::SelfRef }
    }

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
            if !explicit_comma && self.language_version == LanguageVersion::Explicit {
                let mut trial = self.clone();
                let parsed = trial.parse_explicit_end_body();
                if parsed.is_ok() {
                    *self = trial;
                    return parsed;
                }
                // Only diagnose a migration if the outer body is a valid legacy tail.
                if self.clone().parse_erlang_body(ret).is_ok() {
                    return Err(Diagnostic::new(self.pos(), "E_BODY_VERSION",
                        "language version 2 requires '::' for an implicit tail, or ';' statements with explicit return/^"));
                }
                return parsed;
            }
            // The pinned website also uses '::' as an optional header
            // separator before explicit semicolon/return statements. Until
            // the versioned header migration (#185), preserve both spellings
            // without relaxing the checked return contract.
            // In an arrow-typed void callable, any syntactically explicit
            // statement/end body may fall through. This covers sequences of
            // guards and side effects; comma/end bodies still fall back to
            // their legacy parser, and non-void implicit-tail results are
            // preserved by requiring a top-level return/throw.
            let mut trial = self.clone();
            if let Ok(body) = trial.parse_explicit_end_body() {
                // A lone final expression still means a comma/end *implicit*
                // tail return. Never reinterpret it as a statement/end body:
                // doing so changes the type of existing class mtd methods.
                // The current compatibility profile admits explicit-return
                // bodies only when a top-level terminal is present. Fully
                // branch-terminal explicit bodies await the versioned grammar.
                // A void-typed callable is permitted to fall through. Multiple
                // guard/if statements and ordinary effects are explicit
                // statement/end syntax even without a top-level return.
                // Non-void callables still require an explicit top-level exit
                // here, preserving legacy comma/end implicit-tail behavior.
                if ret == Type::Void
                    || (!explicit_comma && trial.i >= 2 && trial.toks[trial.i - 2].tok == Tok::Semi)
                    || body.iter().any(|stmt| matches!(stmt, Stmt::Return(..) | Stmt::Throw(..))) {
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
                let stmt = self.parse_stmt(&out)?;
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
        self.parse_block_contents()
    }

    fn parse_block_contents(&mut self) -> R<Vec<Stmt>> {
        self.enter()?;
        let previous = self.erlang_body;
        self.erlang_body = false;
        let previous_keyword_arm = self.keyword_if_arm;
        self.keyword_if_arm = false;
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
        self.keyword_if_arm = previous_keyword_arm;
        self.leave();
        parsed
    }

    fn parse_stmts_until(&mut self, stops: &[&str]) -> R<Vec<Stmt>> {
        self.enter()?;
        let previous = self.erlang_body;
        self.erlang_body = false;
        let previous_keyword_arm = self.keyword_if_arm;
        self.keyword_if_arm = stops.contains(&"fi");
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
        self.keyword_if_arm = previous_keyword_arm;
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


    /// A statement list is the lexical scope of an immutable result binder.
    /// Lower only an explicit primitive name-first val initializer; keep
    /// the state aliases scoped to the loop and publish the user binder
    /// exactly once after a valued break. The compiler-only result slot is
    /// initialized for the existing IR, but no source path reads that
    /// initial value: the closed tail proof requires every normal exit to
    /// write the slot before breaking.
    // First value-match slice: a closed explicitly typed int initializer.
    // Reuse checked statement Match, its once-evaluated subject, exhaustive
    // coverage and checked assignment. The synthetic slot is not lexable.
    // Only straight-line arm-local val int declarations (including nested
    // closed value matches), literal stdout defers and a final return are
    // admitted. General cleanup captures still need dedicated region analysis.
    // Nested initializers have already passed parse_closed_int_match_binding
    // in their own arm scope. Recognize ONLY the exact three-statement
    // compiler-owned lowering, not arbitrary source statement matches or
    // other desugarings (e.g. value-loop slots). The lexer cannot create a
    // NUL-prefixed identifier. Every nested arm ends in assignment to its own
    // private slot, which is published once by the adjacent immutable bind.
    // Scope-local cleanup is lowered only for an uncaptured literal stdout
    // write. Existing checked try/finally owns normal and exceptional exits.
    fn closed_match_cleanup(stmt: &Stmt) -> bool {
        matches!(stmt, Stmt::Defer { params, body, args, .. }
            if params.is_empty() && args.is_empty()
            && matches!(body.as_slice(), [Stmt::Expr(Expr {
                kind: ExprKind::Call(name, values), ..
            })] if matches!(name.as_str(), "stdio.stdout.write" | "stdio.out.write" | "process.stdout.write")
                && matches!(values.as_slice(), [Expr { kind: ExprKind::Str(_), .. }])))
    }

    // Check the tail of an already-lowered private region. A source-level
    // try is never admitted by the prefix validator.
    fn closed_match_assigns_slot(mut body: &[Stmt], slot: &str) -> bool {
        loop {
            match body.last() {
                Some(Stmt::Assign { name, .. }) => return name == slot,
                Some(Stmt::Try { body: inner, catch: None, finally: Some(_), .. }) =>
                    body = inner,
                _ => return false,
            }
        }
    }

    // Split at the first registration, then wrap only the remaining tail.
    // Later registrations nest inside earlier ones, so each registered
    // cleanup runs exactly once in LIFO order. Earlier statements remain
    // outside the protected scope. At most eight registrations per arm.
    fn lower_closed_match_cleanups(mut body: Vec<Stmt>) -> Vec<Stmt> {
        let mut layers = Vec::new();
        while let Some(i) = body.iter().position(Self::closed_match_cleanup) {
            let tail = body.split_off(i + 1);
            let Some(Stmt::Defer { body: cleanup, pos, .. }) = body.pop() else {
                unreachable!("validated closed match cleanup");
            };
            layers.push((body, cleanup, pos));
            body = tail;
        }
        while let Some((mut prefix, cleanup, pos)) = layers.pop() {
            prefix.push(Stmt::Try { body, catch: None, finally: Some(cleanup), pos });
            body = prefix;
        }
        body
    }

    fn closed_int_match_prefix(mut prefix: &[Stmt]) -> bool {
        let mut cleanups = 0;
        while let Some(first) = prefix.first() {
            if Self::closed_match_cleanup(first) {
                cleanups += 1;
                if cleanups > 8 { return false; }
                prefix = &prefix[1..];
                continue;
            }
            match first {
                Stmt::Bind { kind: BindKind::Val | BindKind::Const, ty: Some(Type::Int), name, .. }
                    if !name.starts_with('\0') => {
                    prefix = &prefix[1..];
                }
                Stmt::Bind {
                    kind: BindKind::Let, ty: Some(Type::Int), name: slot,
                    init: Expr { kind: ExprKind::Int(Some(0)), .. }, ..
                } if slot.starts_with("\0match_result_") => {
                    let [_, Stmt::Match { arms, .. },
                        Stmt::Bind { kind: BindKind::Val, ty: Some(Type::Int), name,
                            init: Expr { kind: ExprKind::Var(read_slot), .. }, .. },
                        rest @ ..] = prefix else { return false; };
                    if name.starts_with('\0') || read_slot != slot || arms.is_empty()
                        || !arms.iter().all(|arm| Self::closed_match_assigns_slot(&arm.body, slot)) {
                        return false;
                    }
                    prefix = rest;
                }
                _ => return false,
            }
        }
        true
    }

    fn parse_closed_int_match_binding(&mut self, out: &mut Vec<Stmt>, type_first: bool) -> R<()> {
        let pos = self.pos();
        let slot = format!("\0match_result_{}", self.i);
        self.expect_word("val")?;
        let name = if type_first {
            self.expect_word("int")?;
            self.ident("an int match result binding")?.0
        } else {
            let name = self.ident("an int match result binding")?.0;
            self.expect(Tok::Colon, "':' after result binding")?;
            self.expect_word("int")?;
            name
        };
        if self.state_method && name == "s" {
            return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                "a local named s would shadow the critical lease binder"));
        }
        self.expect(Tok::Assign, "'=' before value match")?;
        let mut lowered = self.parse_return_match(pos, false)?;
        let Stmt::Match { arms, .. } = &mut lowered else {
            return Err(unsupported(pos, "value match requires checked scalar match arms"));
        };
        for arm in arms.iter_mut() {
            // Every admitted normal arm must write the slot exactly once.
            // No hidden return inside a prefix. The ordinary checker owns
            // expression typing and the existing try/finally cleanup path.
            let Some(Stmt::Return(Some(value), ret_pos)) = arm.body.pop() else {
                return Err(Diagnostic::new(arm.pos, "E_MATCH_VALUE",
                    "value match arm needs a final return expression"));
            };
            if !Self::closed_int_match_prefix(&arm.body) {
                return Err(Diagnostic::new(arm.pos, "E_MATCH_VALUE",
                    "value match prefix supports typed val or const int bindings, closed int matches and at most eight literal stdout defers"));
            }
            arm.body.push(Stmt::Assign { name: slot.clone(), value, pos: ret_pos });
            arm.body = Self::lower_closed_match_cleanups(std::mem::take(&mut arm.body));
        }
        if let Some(bindings) = self.struct_value_bindings.as_mut() {
            bindings.push(pos);
        }
        out.push(Stmt::Bind { kind: BindKind::Let, name: slot.clone(), ty: Some(Type::Int),
            init: Expr { kind: ExprKind::Int(Some(0)), pos }, pos });
        out.push(lowered);
        out.push(Stmt::Bind { kind: BindKind::Val, name, ty: Some(Type::Int),
            init: Expr { kind: ExprKind::Var(slot), pos }, pos });
        Ok(())
    }

    fn parse_stmt_into(&mut self, out: &mut Vec<Stmt>) -> R<()> {
        if self.nested_set_enabled {
            // Nested callable statement lists have their own marker scope.
            // Restore the outer count on every return, including errors.
            let outer_count = self.nested_set_seen;
            self.nested_set_enabled = false;
            let result = self.parse_stmt_into(out);
            self.nested_set_enabled = true;
            self.nested_set_seen = outer_count;
            return result;
        }
        // Explicit scalar set initializers and returns are staged (#2109).
        let nested_set = !self.in_generator && self.nested_set_ahead();
        if matches!(self.word_at(0), Some("val" | "const" | "let")) {
            // Only a binding initialized by an explicit scalar set is staged;
            // every other binding keeps the ordinary parser (transfer,
            // directional and bare-root initializers).
            let start = self.i;
            let warned = self.warnings.len();
            if let Ok((kind, name, ty, pos, explicit_mut)) = self.parse_binding_head() {
                if self.explicit_scalar_set_at(0) {
                    let init = self.stage_scalar_set(out)?;
                    self.terminator()?;
                    out.push(self.finish_binding(kind, name, ty, init, pos, explicit_mut));
                    return Ok(());
                }
                if nested_set && !matches!(self.word_at(0), Some("match" | "switch" | "loop")) {
                    let init = self.parse_scalar_value_expr(out)?;
                    self.terminator()?;
                    out.push(self.finish_binding(kind, name, ty, init, pos, explicit_mut));
                    return Ok(());
                }
            }
            self.i = start;
            self.warnings.truncate(warned);
        }
        if self.is_word("return") && (self.explicit_scalar_set_at(1)
            || (nested_set && !matches!(self.word_at(1), Some("match" | "switch" | "loop")))) {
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
        let int_match_type_first = self.is_word("val")
            && self.word_at(1) == Some("int")
            && matches!(self.peek_at(2), Tok::Ident(_))
            && *self.peek_at(3) == Tok::Assign
            && self.word_at(4) == Some("match")
            && *self.peek_at(5) != Tok::Lt;
        let int_match_name_first = self.is_word("val")
            && matches!(self.peek_at(1), Tok::Ident(_))
            && *self.peek_at(2) == Tok::Colon
            && self.word_at(3) == Some("int")
            && *self.peek_at(4) == Tok::Assign
            && self.word_at(5) == Some("match")
            && *self.peek_at(6) != Tok::Lt;
        if !self.in_generator && (int_match_type_first || int_match_name_first) {
            return self.parse_closed_int_match_binding(out, int_match_type_first);
        }
        let typed_loop = self.is_word("val")
            && matches!(self.peek_at(1), Tok::Ident(_))
            && *self.peek_at(2) == Tok::Colon
            && matches!(self.word_at(3), Some("int" | "bool" | "float" | "string" | "String"))
            && *self.peek_at(4) == Tok::Assign
            && self.word_at(5) == Some("loop")
            && *self.peek_at(6) == Tok::LParen;
        let inferred_loop = self.is_word("val")
            && matches!(self.peek_at(1), Tok::Ident(_))
            && *self.peek_at(2) == Tok::Assign
            && self.word_at(3) == Some("loop")
            && *self.peek_at(4) == Tok::LParen;
        if !typed_loop && !inferred_loop {
            // A contextual new may need ordered temporaries before its binding.
            let boundary = matches!(self.word_at(0), Some("val" | "const" | "let")).then(Vec::new);
            let enclosing = std::mem::replace(&mut self.contextual_new_prefix, boundary);
            let stmt = self.parse_stmt(out);
            let prefix = std::mem::replace(&mut self.contextual_new_prefix, enclosing);
            let stmt = stmt?;
            out.extend(prefix.into_iter().flatten());
            out.push(stmt);
            return Ok(());
        }
        let pos = self.pos();
        let slot = format!("\0recur_result_{}", self.i);
        self.expect_word("val")?;
        let (name, _) = self.ident("a value-loop result binding")?;
        let mut result_ty = if typed_loop {
            self.expect(Tok::Colon, "':' after result binding")?;
            Some(self.parse_type()?)
        } else { None };
        self.expect(Tok::Assign, "'=' before value loop")?;
        let lowered = self.parse_scalar_state_loop(pos, Some(&slot), inferred_loop, &mut result_ty)?;
        let ty = result_ty.ok_or_else(|| unsupported(pos, "cannot infer scalar loop result"))?;
        let init = match ty {
            Type::Int => ExprKind::Int(Some(0)),
            Type::Bool => ExprKind::Bool(false),
            Type::Float => ExprKind::Float(0),
            Type::Str => ExprKind::Str(String::new()),
            _ => return Err(unsupported(pos, "value-loop result requires primitive type")),
        };
        out.push(Stmt::Bind { kind: BindKind::Let, name: slot.clone(), ty: Some(ty),
            init: Expr { kind: init, pos }, pos });
        out.push(lowered);
        out.push(Stmt::Bind { kind: BindKind::Val, name, ty: Some(ty),
            init: Expr { kind: ExprKind::Var(slot), pos }, pos });
        Ok(())
    }

    /// Shared by `return value;` and the spec statement-leading `^ value;`
    /// (atto-spec #151): identical semantics, cleanup and restrictions.
    fn parse_return_tail(&mut self, pos: Pos) -> R<Stmt> {
        if self.is_word("return") || *self.peek() == Tok::Caret {
            return Err(Diagnostic::new(self.pos(), "E_RETURN_MARKER_ORDER", "invalid return marker order"));
        }
        if self.is_word("loop") && *self.peek_at(1) == Tok::LParen {
            return self.parse_scalar_state_loop(pos, None, false, &mut None);
        }
        if self.is_word("match") || self.is_word("switch") {
            // Return-position dispatch is a value. Generators cannot
            // return values, including an exhaustive match or switch.
            if self.in_generator {
                return Err(Diagnostic::new(pos, "E_RETURN",
                    "generator cannot return a match value"));
            }
            return self.parse_return_match(pos, true);
        }
        // Contextual 'void' is a no-value return, not an expression.
        let explicit_void = self.eat_word("void");
        let at_end = matches!(self.peek(), Tok::Semi | Tok::RBrace | Tok::Comma)
            || matches!(self.word_at(0), Some("fi" | "end" | "done" | "elif" | "elseif" | "else"));
        let value = if explicit_void || at_end {
            None
        } else if self.unbounded_sequence() {
            self.advance();
            if self.is_word("match") { return self.parse_return_match(pos, true); }
            Some(self.parse_comma_sequence(Tok::Semi, pos)?)
        } else {
            let first = self.parse_bare_root(false)?;
            Some(if !self.erlang_body && *self.peek() == Tok::Comma {
                self.parse_return_comma_sequence(first, pos)?
            } else { first })
        };
        if self.in_generator && value.is_some() {
            return Err(Diagnostic::new(pos, "E_RETURN",
                "generators may terminate with 'return;' but cannot return a value"));
        }
        self.terminator()?;
        Ok(Stmt::Return(value, pos))
    }

    fn parse_stmt(&mut self, previous: &[Stmt]) -> R<Stmt> {
        let pos = self.pos();
        // Lifecycle syntax is recognized, never executed (#2284).
        if self.lifecycle_start() {
            self.lifecycle_statement()?;
            return Err(unsupported(pos, "actor lifecycle execution"));
        }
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
        // atto-spec #151: a statement-leading single `^` is `return`.
        // `^^` is integer XOR and never starts a statement; `^?` is handled above.
        if *self.peek() == Tok::Caret && (*self.peek_at(1) != Tok::Caret || !self.joined_at(0)) {
            self.advance();
            return self.parse_return_tail(pos);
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
        // In statement position a lone caret is a checked return marker.
        let word = if *self.peek() == Tok::Caret && (*self.peek_at(1) != Tok::Caret || !self.joined_at(0)) {
            Some("return".to_owned())
        } else {
            self.word_at(0).map(str::to_owned)
        };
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
            Some("self") if (self.state_method || self.in_actor) && *self.peek_at(1) == Tok::Dot
                && self.word_at(2).is_some_and(Self::is_state_intrinsic) && *self.peek_at(3) == Tok::LParen => {
                // Only the exact direct intrinsic spelling is equivalent to
                // the bare call; do not expose ordinary self member access.
                self.advance();
                self.advance();
                self.parse_state_critical_stmt()
            }
            Some("set") if self.word_at(1) == Some("self") && *self.peek_at(2) == Tok::Dot =>
                self.parse_field_set(),
            // `set shelf.label <- t;`: a field of a named local.
            Some("set") if matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Dot =>
                self.parse_field_set(),
            // Plain `<-` and '=' keep the ordinary checked assignment arms below
            // (move origins, self-move denial, index lineage).
            Some("set") if self.explicit_scalar_set_at(0)
                && !matches!(self.peek_at(2), Tok::LeftArrow | Tok::Assign) => {
                let mut staged = Vec::new();
                let _ = self.stage_scalar_set(&mut staged)?;
                self.terminator()?;
                Ok(Stmt::Block(staged))
            }
            Some(name) if self.state_method && Self::is_state_intrinsic(name) && *self.peek_at(1) == Tok::LParen =>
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
                let written = self.parse_set_arrow(pos)?;
                self.terminator()?;
                Ok(written)
            }
            Some("fnc") if matches!(self.peek_at(1), Tok::Ident(_))
                && *self.peek_at(2) == Tok::Assign => {
                self.advance();
                let (name, _) = self.ident("a local callable binding name")?;
                self.expect(Tok::Assign, "'=' after callable binding name")?;
                let lambda_pos = self.pos();
                let kind = if *self.peek() == Tok::LParen {
                    self.parse_explicit_fnc_lambda()?
                } else if *self.peek() == Tok::Pipe {
                    self.parse_lambda()?
                } else {
                    return Err(self.expected("a parenthesized or pipe lambda head after fnc name ="));
                };
                self.expect(Tok::Semi, "';' after explicit fnc binding")?;
                Ok(Stmt::Bind { kind: BindKind::Const, name, ty: None,
                    init: Expr { kind, pos: lambda_pos }, pos })
            }
            Some("val" | "const" | "let") => {
                let s = self.parse_binding()?;
                self.terminator()?;
                Ok(s)
            }
            // Contextual explicit rebinding of an existing local. Reuse
            // the checked assignment path (mutability, type and active loans).
            // Keep named functions/methods called set unaffected.
            Some("set") if matches!(self.peek_at(1), Tok::Ident(_)) => {
                self.advance();
                // Retain the ordinary checked assignment path for '='.
                if *self.peek_at(1) != Tok::LeftArrow {
                    let mut s = self.parse_simple_assign()?;
                    // The statement starts at `set`, as it does for every other form.
                    if let Stmt::Assign { pos: at, .. } = &mut s {
                        *at = pos;
                    }
                    self.terminator()?;
                    return Ok(s);
                }
                let (name, _) = self.ident("an existing local binding")?;
                self.expect(Tok::LeftArrow, "'<-' after set target")?;
                let value = self.parse_expr()?;
                Self::reject_self_set(&name, &value, pos)?;
                let value = Expr { pos: value.pos, kind: ExprKind::Ownership(
                    OwnershipOp::BindingTransfer, false, Box::new(value)) };
                self.terminator()?;
                Ok(Stmt::Assign { name, value, pos })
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
                if *self.peek() == Tok::Caret {
                    self.warnings.push(Diagnostic::new(self.pos(), "W_REDUNDANT_RETURN", "redundant caret after return"));
                    self.advance();
                }
                self.parse_return_tail(pos)
            }
            Some("seq" | "seq!") if self.unbounded_sequence() => {
                self.advance();
                let value = self.parse_comma_sequence(Tok::Semi, pos)?;
                self.terminator()?;
                Ok(Stmt::Expr(value))
            }
            Some("throw" | "throw!") => {
                self.advance();
                // Only the typed Error constructor is admitted by the
                // checker. A raw string is never silently throwable.
                let error = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Throw(error, pos))
            }
            Some("raise" | "raise!") => {
                self.advance();
                let error = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Raise(error, pos))
            }
            Some("panic!") => Err(unsupported(pos, "typed panic! and supervisor CONTROL lowering")),
            Some("try") => self.parse_try(pos),
            Some("defer") => self.parse_defer(pos),
            Some("recover") => self.parse_recover(pos),
            Some("if" | "ifnot" | "unless") => self.parse_if(false),
            Some("do") if matches!(self.word_at(1), Some("if" | "unless" | "ifnot")) => {
                self.advance();
                self.parse_if(true)
            }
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
            Some("switch") => self.parse_scalar_colon_switch(false),
            Some("do") if self.word_at(1) == Some("switch") => {
                self.advance();
                self.parse_scalar_colon_switch(true)
            }
            Some("do") if self.word_at(1) == Some("task")
                && self.word_at(2) == Some("with") && *self.peek_at(3) == Tok::LBrace
                && *self.peek_at(4) == Tok::RBrace => {
                // Empty options evaluate nothing and preserve existing scope policy.
                for _ in 0..5 { self.advance(); }
                let body = self.parse_task_body()?;
                self.eat(&Tok::Semi);
                Ok(Stmt::Expr(Expr { kind: ExprKind::Task { body, detached: true }, pos }))
            }
            Some("do") if self.word_at(1) == Some("task") && self.word_at(2) == Some("with") => {
                Err(Diagnostic::new(pos, "E_TASK_OPTIONS_UNSUPPORTED",
                    "detached task scheduling options require typed admission and runtime lowering"))
            }
            // `do task { }` is a detached atto.task.v1 task.
            Some("do") if self.word_at(1) == Some("task") && *self.peek_at(2) == Tok::LBrace => {
                self.advance();
                self.advance();
                let body = self.parse_task_body()?;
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
            // ordinary exception handling; reject it even inside a keyword try (#496).
            Some("do") if self.word_at(1) == Some("maybe") => {
                Err(unsupported(pos, "'do maybe' value matching"))
            }
            // A bare select statement discards the produced Future (#2232).
            Some("select") if self.in_suspending => Err(Diagnostic::new(pos, "E_SELECT_UNUSED",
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
            Some("do") if matches!(self.word_at(1), Some("nb")) => {
                Err(unsupported(pos, &format!("'do {}'", self.word_at(1).unwrap())))
            }
            // Canonical stdout methods, deliberately limited to the existing
            // literal-string browser admission profile, not a process fd.
            Some("stdio" | "process")
                if *self.peek_at(1) == Tok::Dot
                    && ((word.as_deref() == Some("stdio") && self.word_at(2) == Some("out"))
                        || (word.as_deref() == Some("process") && self.word_at(2) == Some("stdout")))
                    && *self.peek_at(3) == Tok::Dot
                    && self.word_at(4) == Some("write")
                    && *self.peek_at(5) == Tok::LParen =>
            {
                let name = if word.as_deref() == Some("stdio") {
                    "stdio.out.write"
                } else {
                    "process.stdout.write"
                };
                for _ in 0..5 { self.advance(); }
                let args = self.parse_args()?;
                self.terminator()?;
                Ok(Stmt::Expr(Expr { kind: ExprKind::Call(name.to_owned(), args), pos }))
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
            Some("trap" | "trap!") => {
                // Caller-side trap also works in expression-statement position.
                let e = self.parse_expr()?;
                self.terminator()?;
                Ok(Stmt::Expr(e))
            }
            // `await e;` is an expression statement only inside a susp callable.
            Some(w) if UNSUPPORTED_STMT.contains(&w) && !(w == "await" && self.in_suspending) =>
                Err(unsupported(pos, &format!("'{w}'"))),
            // Only the bang spelling is the stop operation. Bare `stop` is a name.
            Some("stop") if *self.peek_at(1) == Tok::Bang =>
                Err(unsupported(pos, "'stop!'")),
            Some("stop") if matches!(self.peek_at(1), Tok::Ident(_)) && *self.peek_at(2) == Tok::Semi =>
                Err(Diagnostic::new(pos, "E_SYNTAX", "write 'stop!' to stop an actor; 'stop' is an ordinary name")),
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
                    } else if *self.peek_at(1) == Tok::Caret
                        && *self.peek_at(2) == Tok::Caret
                        && *self.peek_at(3) == Tok::Assign
                        && self.joined_at(1) && self.joined_at(2) {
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
                        let mut value = self.parse_expr()?;
                        if op == BinOp::BitXor {
                            // `^^=` stays integer-only: require an int operand
                            // rather than selecting Boolean `^^` by type.
                            let at = value.pos;
                            value = Expr { kind: ExprKind::Ascribe(Box::new(value), Type::Int, false), pos: at };
                        }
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
                if self.directional_binding_follows() {
                    self.advance();
                    self.advance();
                    let binding = self.parse_binding_with_initializer(Some(e))?;
                    self.terminator()?;
                    return Ok(binding);
                }
                let receiver = |e: &Expr| matches!(&e.kind, ExprKind::Var(name) if name == crate::extension_methods::RECEIVER);
                let compound = self.compound_assignment();
                if receiver(&e) && (compound.is_some() || matches!(self.peek(), Tok::Assign | Tok::PlusPlus | Tok::MinusMinus)) {
                    return Err(Diagnostic::new(self.pos(), "E_ASSIGN_TARGET", "'self' cannot be given a new value"));
                }
                // A compound write uses the existing checked binary operation.
                // Other field and index targets need once-only lvalue lowering.
                if let Some((op, width)) = compound {
                    let at = self.pos();
                    for _ in 0..width { self.advance(); }
                    let value = self.parse_expr()?;
                    self.terminator()?;
                    return match e.kind {
                        ExprKind::Var(name) => Ok(Stmt::Assign {
                            name: name.clone(),
                            value: Expr {
                                kind: ExprKind::Binary(op, Box::new(Expr {
                                    kind: ExprKind::Var(name), pos,
                                }), Box::new(value)),
                                pos: at,
                            },
                            pos,
                        }),
                        // 'self' and a guard's binder name one place, so reading it
                        // twice evaluates nothing twice.
                        ExprKind::Member(target, field) if matches!(target.kind, ExprKind::SelfRef) || receiver(&target) =>
                            Ok(Stmt::FieldAssign {
                                target: (*target).clone(),
                                field: field.clone(),
                                value: Expr {
                                    kind: ExprKind::Binary(op, Box::new(Expr {
                                        kind: ExprKind::Member(target, field), pos,
                                    }), Box::new(value)),
                                    pos: at,
                                },
                                arrow: false,
                                pos,
                            }),
                        ExprKind::Index(base, index) if matches!(base.kind, ExprKind::Var(_)) && reads_twice(&index) => {
                            let old = Expr { kind: ExprKind::Index(base.clone(), index.clone()), pos };
                            let sum = Expr { kind: ExprKind::Binary(op, Box::new(old), Box::new(value)), pos: at };
                            Ok(Stmt::Expr(Expr {
                                kind: ExprKind::MethodCall(base, crate::scalar_array::STORE.into(), vec![*index, sum]), pos,
                            }))
                        }
                        ExprKind::Index(..) => Err(Diagnostic::new(at, "E_ASSIGN_TARGET",
                            "a compound write to an element needs a named array and an index without calls; put the index in a local first")),
                        _ => Err(Diagnostic::new(at, "E_ASSIGN_TARGET",
                            "a compound write such as '+=' needs a mutable local variable or a field of 'self'")),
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
                                arrow: false,
                                pos,
                            })
                        }
                        ExprKind::Index(base, _) if crate::bounded_sequence_guest::is_local(previous, &base) => {
                            Err(Diagnostic::new(at, "E_IMMUTABLE",
                                "persistent sequence elements cannot be assigned; construct a new value"))
                        }
                        ExprKind::Index(base, index) => {
                            let value = value_of(self)?;
                            Ok(Stmt::Expr(Expr {
                                kind: ExprKind::MethodCall(base, crate::scalar_array::STORE.into(), vec![*index, value]),
                                pos,
                            }))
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

    // Normalize only the call head, leaving existing lexical loan bodies intact.
    fn parse_state_intrinsic_mode(&mut self, read_only: bool) -> R<bool> {
        let mode = match self.word_at(0) {
            Some("handle_state") => None,
            Some("state_ro" | "handle_state_ro") => Some(false),
            Some("state_w" | "handle_state_w") => Some(true),
            _ => return Err(self.expected("a state intrinsic")),
        };
        self.advance();
        self.expect(Tok::LParen, "'('")?;
        match mode {
            Some(write) => Ok(write),
            None => self.parse_state_critical_mode(read_only),
        }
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
        let write = self.parse_state_intrinsic_mode(false)?;
        self.require_state_effect(write, pos)?;
        // A read-only block cannot become StateWrite: that AST always
        // requests an exclusive write ticket from the trusted Worker host.
        // Reads are accepted only as nonescaping by-value s.field projections.
        if !write {
            return Err(Diagnostic::new(pos, "E_STATE_BORROW",
                "critical-read is by-value s.field only; block scopes cannot request a write lease"));
        }
        self.expect(Tok::Pipe, "'|' before lease binder")?;
        let (binder, binder_pos) = self.ident("state lease binder")?;
        if matches!(binder.as_str(), "_" | "self" | "handle_state" | "true" | "false" | "null") {
            return Err(Diagnostic::new(binder_pos, "E_STATE_BORROW",
                "state lease requires a named, non-intrinsic binder"));
        }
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
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) => true,
            ExprKind::Var(name) => name != "s",
            ExprKind::Member(base, field) => matches!(base.kind, ExprKind::SelfRef)
                || field == "value" && matches!(&base.kind, ExprKind::Var(mail) if mail != "s"),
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
        self.require_state_effect(false, self.pos())?;
        if self.parse_state_intrinsic_mode(true)? {
            return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                "critical-read must be immutable"));
        }
        self.expect(Tok::Pipe, "'|' before lease binder")?;
        let (binder, binder_pos) = self.ident("state lease binder")?;
        if matches!(binder.as_str(), "_" | "self" | "handle_state" | "true" | "false" | "null") {
            return Err(Diagnostic::new(binder_pos, "E_STATE_BORROW",
                "state lease requires a named, non-intrinsic binder"));
        }
        self.expect(Tok::Pipe, "'|' after lease binder")?;
        self.expect(Tok::Arrow, "'->' after lease binder")?;
        // Both spellings lower to the same immutable scalar projection.
        // No general statement AST, write ticket, or extra loan is created.
        let block = self.eat(&Tok::LBrace);
        if block && !self.eat_word("return") {
            return Err(Diagnostic::new(self.pos(), "E_STATE_BORROW",
                "critical-read block requires a single returned scalar projection"));
        }
        let (projector, pos) = self.ident("state binder field projection")?;
        if projector != binder { return Err(Diagnostic::new(pos, "E_STATE_BORROW",
            "critical-read requires a field of its own lease binder")); }
        self.expect(Tok::Dot, "'.' in state projection")?;
        let (field, _) = self.ident("state field")?;
        if block {
            self.eat(&Tok::Semi);
            if !self.eat(&Tok::RBrace) {
                return Err(Diagnostic::new(self.pos(), "E_STATE_BORROW",
                    "critical-read block permits only a single returned scalar projection"));
            }
        }
        self.expect(Tok::RParen, "')' after critical-read")?;
        Ok(ExprKind::StateRead(field))
    }

    /// Only direct, one-to-one initialization of every public deferred-final
    /// scalar field is admitted. This does not invent field access or bypass
    /// the ordinary constructor, ownership checker or allocator.
    fn contextual_new_schema(decl: &ClassDecl) -> Option<Vec<(String, Type)>> {
        let ctor = decl.ctor.as_ref()?;
        if decl.state_container || decl.fields.is_empty() || decl.fields.len() > 32
            || decl.fields.len() != ctor.params.len() || ctor.body.len() != ctor.params.len()
            || decl.fields.iter().any(|f| f.visibility != FieldVisibility::Public
                || f.binding != FieldBinding::Final || f.init.is_some()
                || !matches!(f.ty, Type::Int | Type::Bool))
            || ctor.params.iter().any(|p| p.mutable) {
            return None;
        }
        let mut ordered = vec![None; ctor.params.len()];
        let mut initialized = std::collections::BTreeSet::new();
        for stmt in &ctor.body {
            let Stmt::FieldAssign { target, field, value, .. } = stmt else { return None };
            if !matches!(&target.kind, ExprKind::SelfRef) { return None; }
            let ExprKind::Var(param) = &value.kind else { return None };
            let index = ctor.params.iter().position(|p| &p.name == param)?;
            let destination = decl.fields.iter().find(|f| &f.name == field)?;
            if destination.ty != ctor.params[index].ty || !initialized.insert(field.as_str())
                || ordered[index].replace((field.clone(), destination.ty)).is_some() { return None; }
        }
        ordered.into_iter().collect()
    }

    /// Lower reordered scalar initializers into inaccessible typed locals in
    /// lexical statement order before ordinary constructor argument binding.
    /// Contexts without a statement-list lowering boundary stay fail closed.
    fn parse_contextual_new(&mut self, expected: Option<Type>, constant: bool) -> R<Expr> {
        let site = self.i;
        let pos = self.pos();
        let deny = || Diagnostic::new(pos, "E_CONTEXTUAL_NEW",
            "contextual new requires a typed local and a prior public-field scalar constructor");
        let Some(Type::Named(index)) = expected else { return Err(deny()); };
        let owner = self.type_names.get(index as usize).map(|(n, _)| n.clone()).ok_or_else(deny)?;
        let fields = self.contextual_new_fields.get(&owner).cloned().ok_or_else(deny)?;
        self.expect_word("new")?;
        self.expect(Tok::LBrace, "'{' after contextual new")?;
        let mut written_args = Vec::with_capacity(fields.len());
        let mut seen = std::collections::BTreeSet::new();
        for i in 0..fields.len() {
            if i != 0 { self.expect(Tok::Comma, "',' between contextual fields")?; }
            let (written, field_pos) = self.ident("a contextual constructor field")?;
            let slot = fields.iter().position(|(field, _)| field == &written)
                .ok_or_else(|| Diagnostic::new(field_pos, "E_CONTEXTUAL_NEW", "unknown contextual field"))?;
            if !seen.insert(slot) {
                return Err(Diagnostic::new(field_pos, "E_CONTEXTUAL_NEW", "duplicate contextual field"));
            }
            self.expect(Tok::Colon, "':' after contextual field")?;
            written_args.push((slot, self.parse_expr()?));
        }
        self.expect(Tok::RBrace, "'}' after complete contextual construction")?;
        if written_args.iter().enumerate().any(|(i, (slot, _))| i != *slot) {
            if !written_args.iter().all(|(_, e)| matches!(&e.kind, ExprKind::Int(Some(_)) | ExprKind::Bool(_))) {
                let out = self.contextual_new_prefix.as_mut().filter(|_| !constant).ok_or_else(|| Diagnostic::new(pos, "E_CONTEXTUAL_NEW_ORDER",
                    "reordered nonliteral initializers require a statement-list lowering boundary"))?;
                // The lexer cannot produce NUL-prefixed names. The source
                // token index is unique within this parser, including nested
                // lexical scopes. No source binding can read these temporaries.
                for (i, (slot, expr)) in written_args.iter_mut().enumerate() {
                    let name = format!("\0contextual_new_{site}_{i}");
                    let at = expr.pos;
                    let init = std::mem::replace(expr, Expr { kind: ExprKind::Var(name.clone()), pos: at });
                    out.push(Stmt::Bind { kind: BindKind::Val, name, ty: Some(fields[*slot].1), init, pos: at });
                }
            }
            written_args.sort_by_key(|(slot, _)| *slot);
        }
        let args = written_args.into_iter().map(|(_, expr)| expr).collect();
        Ok(Expr { kind: ExprKind::New(owner, args), pos })
    }

    /// Local binding: qualifier (IDENT (":"|"as") type_ref | [type_ref] IDENT) "=" expression.
    fn parse_binding(&mut self) -> R<Stmt> {
        // A typed local sequence is kept distinct until scalar replacement.
        // This lane does not apply to untyped literals or mutable referents.
        if matches!(self.word_at(0), Some("const" | "val" | "let")) {
            let annotated = matches!(self.peek_at(1), Tok::Ident(_))
                && (*self.peek_at(2) == Tok::Colon || self.word_at(2) == Some("as"));
            let at = if annotated { 3 } else { 1 };
            use crate::bounded_sequence_guest::{VECTOR, LIST, MAP, SET};
            let shape = match (self.word_at(at), self.peek_at(at + 1), self.word_at(at + 2), self.peek_at(at + 3)) {
                (Some("Vector"), Tok::Lt, Some("int"), Tok::Gt) => Some((VECTOR, 4)),
                (Some("List"), Tok::Lt, Some("int"), Tok::Gt) => Some((LIST, 4)),
                (Some("Set"), Tok::Lt, Some("int"), Tok::Gt) => Some((SET, 4)),
                (Some("Map"), Tok::Lt, Some("string"), Tok::Comma)
                    if self.word_at(at + 4) == Some("int") && *self.peek_at(at + 5) == Tok::Gt => Some((MAP, 6)),
                _ => None,
            };
            if let Some((marker, width)) = shape {
                let pos = self.pos();
                let kind = if self.eat_word("const") { BindKind::Const }
                    else if self.eat_word("val") { BindKind::Val }
                    else { self.advance(); BindKind::Let };
                let before_type = if annotated {
                    let name = self.ident("a variable name")?.0;
                    self.advance();
                    Some(name)
                } else { None };
                for _ in 0..width { self.advance(); }
                let name = match before_type {
                    Some(name) => name,
                    None => self.ident("a variable name")?.0,
                };
                // Scalar replacement can erase the binding before the ordinary checker sees it.
                if name == "_" {
                    return Err(Diagnostic::new(pos, "E_WILDCARD_BINDING",
                        "'_' is a pattern wildcard, not a whole local binding"));
                }
                if self.state_method && name == "s" {
                    return Err(Diagnostic::new(pos, "E_STATE_BORROW", "cannot shadow the critical lease binder"));
                }
                self.expect(Tok::Assign, "'=' before a sequence initializer")?;
                let value = if marker == MAP && self.eat(&Tok::LBrace) {
                    let mut entries = Vec::new();
                    while !self.eat(&Tok::RBrace) {
                        if entries.len() >= 2 * crate::bounded_sequence_guest::MAX_ELEMENTS {
                            return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many local map entries"));
                        }
                        entries.push(self.parse_expr()?);
                        self.expect(Tok::FatArrow, "'=>' after a map key")?;
                        entries.push(self.parse_expr()?);
                        if !self.eat(&Tok::Comma) {
                            self.expect(Tok::RBrace, "'}' after a map entry")?;
                            break;
                        }
                    }
                    Expr { kind: ExprKind::Call(crate::bounded_sequence_guest::ENTRIES.into(), entries), pos }
                } else {
                    self.parse_bare_root(false)?
                };
                if kind == BindKind::Const && !crate::bounded_sequence_guest::constant_literal(&value) {
                    return Err(Diagnostic::new(value.pos, "E_NON_CONST_INITIALIZER",
                        "constant integer sequences require a literal with constant elements"));
                }
                let init = Expr { pos: value.pos, kind: ExprKind::Call(marker.into(), vec![value]) };
                return Ok(Stmt::Bind { kind, name, ty: None, init, pos });
            }
        }
        self.parse_binding_with_initializer(None)
    }

    /// Qualifier, optional type and name: everything before the initializer.
    fn parse_binding_decl(&mut self) -> R<(BindKind, String, Option<Type>, Pos, bool)> {
        let pos = self.pos();
        let sigil = *self.peek() == Tok::At;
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
            if kind == BindKind::Const {
                kind = BindKind::Val;
            }
        }
        let (name, ty) = if matches!(self.peek(), Tok::LParen | Tok::Pipe) || self.is_word("fnc") && matches!(self.peek_at(1), Tok::LParen | Tok::Pipe) {
            let ty = self.parse_type()?;
            let (name, _) = self.ident("a callable binding")?;
            (name, Some(ty))
        } else if let Some(ty) = prefix_ty {
            let (name, _) = self.ident("a variable name")?;
            (name, Some(ty))
        } else if matches!(self.peek(), Tok::Ident(_)) && !self.pair_separator(1)
            && (*self.peek_at(1) == Tok::Colon || self.word_at(1) == Some("as"))
        {
            let (name, _) = self.ident("a variable name")?;
            self.advance();
            (name, Some(self.parse_type()?))
        } else if matches!(self.peek(), Tok::Ident(_))
            && (matches!(self.peek_at(1), Tok::Ident(_))
                || (self.word_at(0).is_some_and(|w| self.scalar_owners.contains(w) || self.generic_enums.contains(w)) && *self.peek_at(1) == Tok::Lt)
                || (matches!(self.word_at(0), Some("Option" | "Result" | "ActorRef" | "Array" | "Future" | "Pair"))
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
        if sigil && !explicit_mut && ty.is_none() {
            return Err(Diagnostic::new(pos, "E_CONST_SIGIL_TYPE",
                format!("'@{name}' requires an explicit type; use 'int @{name}' for an integer or 'const {name}' for inference")));
        }
        if ty == Some(Type::Void) {
            return Err(Diagnostic::new(pos, "E_TYPE", "a variable cannot have type void"));
        }
        Ok((kind, name, ty, pos, explicit_mut))
    }

    /// Declaration head plus '=' for a staged explicit scalar set initializer (#2109).
    fn parse_binding_head(&mut self) -> R<(BindKind, String, Option<Type>, Pos, bool)> {
        let head = self.parse_binding_decl()?;
        if *self.peek() != Tok::Assign {
            return Err(Diagnostic::new(
                self.pos(),
                "E_UNINITIALIZED",
                format!("binding '{}' needs an initializer", head.1),
            ));
        }
        self.advance();
        Ok(head)
    }

    fn parse_binding_with_initializer(&mut self, incoming: Option<Expr>) -> R<Stmt> {
        let (kind, name, ty, pos, explicit_mut) = self.parse_binding_decl()?;
        if incoming.is_none() && self.pair_separator(0) {
            // `const y := 5;` is `const y = Pair.of("y", 5);`
            if ty.is_some() {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    format!("write 'const Pair<V> {name} = {name} := value'; ':=' after a typed name declares nothing")));
            }
            let key = Expr { kind: ExprKind::Str(name.clone()), pos };
            let init = self.parse_pair_value(key, false, false)?;
            return Ok(self.finish_binding(kind, name, None, init, pos, explicit_mut));
        }
        let directional = incoming.is_some() || self.double_angle(&Tok::Lt);
        let transfer = !directional && kind == BindKind::Let && self.eat(&Tok::LeftArrow);
        let mut init = if let Some(value) = incoming {
            value
        } else if directional {
            self.advance();
            self.advance();
            self.parse_bare_root(false)?
        } else {
            if !transfer {
                if *self.peek() != Tok::Assign {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_UNINITIALIZED",
                        format!("binding '{name}' needs an initializer"),
                    ));
                }
                self.advance();
            }
            if !transfer && self.is_word("new") && *self.peek_at(1) == Tok::LBrace {
                self.parse_contextual_new(ty, kind == BindKind::Const)?
            } else {
                self.parse_bare_root(false)?
            }
        };
        if transfer {
            init = Expr { pos: init.pos, kind: ExprKind::Ownership(
                OwnershipOp::BindingTransfer, false, Box::new(init)) };
        }
        // Portable subset: ordinary int only. A checked, non-converting
        // ascription preserves the operand and rejects non-int sources.
        // Never infer a channel read or silently drop a loan (#635).
        let init = if directional {
            if ty.is_some() && ty != Some(Type::Int) {
                return Err(Diagnostic::new(pos, "E_TYPE",
                    "directional scalar declaration requires int"));
            }
            Expr { kind: ExprKind::Ascribe(Box::new(init), Type::Int, false), pos }
        } else { init };
        if ty.is_none() && matches!(&init.kind, ExprKind::Array(items) if items.is_empty()) {
            return Err(Diagnostic::new(init.pos, "E_TYPE_INFERENCE",
                "an empty literal needs an explicit collection and element type"));
        }
        Ok(self.finish_binding(kind, name, ty, init, pos, explicit_mut))
    }

    fn finish_binding(&mut self, kind: BindKind, name: String, ty: Option<Type>,
                      init: Expr, pos: Pos, explicit_mut: bool) -> Stmt {
        if (kind == BindKind::Val || explicit_mut) && kind != BindKind::Const {
            if let Some(bindings) = self.struct_value_bindings.as_mut() {
                bindings.push(pos);
            }
        }
        // `let` and `let mut` differ only in object writes. Keep the qualifier
        // for every initializer; provenance is checked separately.
        let kind = if cfg!(feature = "local-owner-permissions") && explicit_mut && kind == BindKind::Let {
            BindKind::LetMutOwner
        } else { kind };
        Stmt::Bind { kind, name, ty, init, pos }
    }

    // Narrow staged lowering for explicit integer-local mutation. Keep existing
    // statement checking and all ownership/borrow checks on the actual write.
    // General nested mutation expressions need their own typed effectful IR.
    fn explicit_scalar_set_at(&self, n: usize) -> bool {
        self.word_at(n) == Some("set") &&
            matches!(self.peek_at(n + 1), Tok::Ident(_) | Tok::PlusPlus | Tok::MinusMinus)
    }

    /// `set a <- a;`, also with `take!` or `borrow!`, never does anything useful.
    fn reject_self_set(name: &str, value: &Expr, pos: Pos) -> R<()> {
        let source = match &value.kind {
            ExprKind::Ownership(OwnershipOp::Take | OwnershipOp::Borrow, _, inner) => &inner.kind,
            other => other,
        };
        if matches!(source, ExprKind::Var(source) if source == name) {
            return Err(Diagnostic::new(pos, "E_OWNERSHIP", "cannot move a binding into itself"));
        }
        Ok(())
    }

    /// `name <- value` after `set`. The checker owns mutability, type and scope.
    fn parse_set_arrow(&mut self, pos: Pos) -> R<Stmt> {
        let (name, _) = self.ident("a local variable name")?;
        self.expect(Tok::LeftArrow, "'<-'")?;
        let value = self.parse_expr()?;
        Self::reject_self_set(&name, &value, pos)?;
        // The closed profile admits only scalar writes, which move nothing. An
        // integer literal keeps its established path. For any other value the
        // checker decides from the type whether the arrow copies, lends or moves.
        let value = if self.implicit_local_loan_profile || matches!(&value.kind, ExprKind::Int(Some(_))) {
            value
        } else {
            let rhs_pos = value.pos;
            Expr { kind: ExprKind::Ownership(OwnershipOp::BindingTransfer, false, Box::new(value)), pos: rhs_pos }
        };
        Ok(Stmt::Assign { name, value, pos })
    }

    /// The operator of a `set`: none for `<-` and `=`.
    fn parse_set_operator(&mut self) -> R<Option<BinOp>> {
        Ok(if self.eat(&Tok::LeftArrow) || self.eat(&Tok::Assign) {
            None
        } else if self.eat(&Tok::PlusAssign) {
            Some(BinOp::Add)
        } else {
            let op = match self.peek() {
                Tok::Minus => BinOp::Sub,
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                _ => return Err(Diagnostic::new(self.pos(), "E_ASSIGN_TARGET",
                    "explicit set requires a local, or a field of 'self' or of a local, and ++, --, <-, =, +=, -=, *= or /=")),
            };
            if *self.peek_at(1) != Tok::Assign || !self.joined_at(0) {
                return Err(self.expected("a contiguous compound assignment operator"));
            }
            self.advance();
            self.advance();
            Some(op)
        })
    }

    /// `set self.field <- value;`, the same checked write as `self.field = value;`,
    /// and the same for a field of a named local. Either names one place, so a
    /// compound form may read it again.
    fn parse_field_set(&mut self) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("set")?;
        let owner = if self.eat_word("self") { ExprKind::SelfRef } else {
            let (name, _) = self.ident("a local variable name")?;
            // A state guard's binder names the protected state, as it does in a read.
            if self.state_binder.as_ref() == Some(&name) { ExprKind::SelfRef } else { ExprKind::Var(name) }
        };
        self.expect(Tok::Dot, "'.'")?;
        let (mut field, _) = self.ident("a field name")?;
        let mut target = Expr { kind: owner, pos };
        if self.eat(&Tok::Dot) {
            target = Expr { kind: ExprKind::Member(Box::new(target), field), pos };
            field = self.ident("a nested field name")?.0;
        }
        let (at, one) = (self.pos(), Expr { kind: ExprKind::Int(Some(1)), pos });
        let arrow = *self.peek() == Tok::LeftArrow;
        let (op, value) = if self.eat(&Tok::PlusPlus) {
            (Some(BinOp::Add), one)
        } else if self.eat(&Tok::MinusMinus) {
            (Some(BinOp::Sub), one)
        } else {
            let op = self.parse_set_operator()?;
            // A compound form puts the value under one more node.
            self.grow(1)?;
            let value = self.parse_expr();
            self.height -= 1;
            (op, value?)
        };
        self.terminator()?;
        let value = match op {
            None => value,
            Some(op) => {
                let old = Expr { kind: ExprKind::Member(Box::new(target.clone()), field.clone()), pos };
                Expr { kind: ExprKind::Binary(op, Box::new(old), Box::new(value)), pos: at }
            }
        };
        Ok(Stmt::FieldAssign { target, field, value, arrow, pos })
    }

    /// A task body may wait, also when the callable that starts it may not.
    fn parse_task_body(&mut self) -> R<Vec<Stmt>> {
        let outer = std::mem::replace(&mut self.in_suspending, true);
        let body = self.parse_block();
        self.in_suspending = outer;
        body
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
        let op = self.parse_set_operator()?;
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
            ExprKind::MethodCall(..) => e.integer_operation().is_some_and(|(a, b)|
                Self::nested_set_pure_rhs(a, depth + 1) && Self::nested_set_pure_rhs(b, depth + 1)),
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

    /// Whether this binding or return contains a parenthesized explicit set
    /// before its terminator. All other statements keep their ordinary path.
    fn nested_set_ahead(&self) -> bool {
        if !matches!(self.word_at(0), Some("val" | "const" | "let" | "return")) { return false; }
        let mut depth = 0usize;
        for (n, token) in self.toks[self.i..].iter().enumerate() {
            match token.tok {
                Tok::LParen if self.explicit_scalar_set_at(n + 1) => return true,
                Tok::LParen | Tok::LBrace | Tok::LBracket => depth += 1,
                Tok::RParen | Tok::RBrace | Tok::RBracket => {
                    if depth == 0 { return false; }
                    depth -= 1;
                }
                Tok::Semi if depth == 0 => return false,
                Tok::Eof => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_scalar_value_expr(&mut self, out: &mut Vec<Stmt>) -> R<Expr> {
        // Nested callable bodies parsed while reading an expression must not
        // consume or hide a marker from their outer source expression.
        if self.nested_set_enabled { return self.parse_expr(); }
        let anchor = self.i;
        let before = self.nested_set_seen;
        self.nested_set_enabled = true;
        let parsed = self.parse_expr();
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

    /// Both guard spellings use exactly the same early-exit lowering:
    /// `guard cond { terminal }` and `guard cond else terminal end`.
    /// A failed predicate executes the body, and all its paths must exit.
    /// Nested statements consume their own delimiters; the final `end`
    /// belongs to the guard, not to the enclosing callable.
    fn parse_guard(&mut self) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("guard")?;
        let predicate = lazy_guard_predicate(self.parse_cond_head()?);
        let failure = if *self.peek() == Tok::LBrace {
            let failure = self.parse_block()?;
            // Preserve existing rejection of mixed guard delimiters;
            // `else` is valid only for the keyword-delimited form.
            // A keyword-delimited outer if owns its following 'else'.
            // Only a standalone braced guard with an adjacent 'else'
            // constitutes invalid mixing of the two guard forms.
            if self.is_word("else") && self.keyword_if_depth == 0 {
                return Err(Diagnostic::new(self.pos(),
                    "E_GUARD_ELSE_NOT_REQUIRED",
                    "braced guard already contains its failure block; remove 'else'"));
            }
            failure
        } else if self.eat_word("else") {
            let failure = self.parse_stmts_until(&["end"])?;
            self.expect_word("end")?;
            failure
        } else {
            return Err(Diagnostic::new(self.pos(), "E_GUARD",
                "guard needs '{ ... }' or 'else ... end' failure branch"));
        };
        if guard_has_invalid_exit(&failure) || !guard_failure_exits(&failure) {
            return Err(Diagnostic::new(pos, "E_GUARD",
                "guard failure branch must return from the enclosing function, or break or continue an enclosing loop, on every path"));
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

    fn parse_if(&mut self, prefix_do: bool) -> R<Stmt> {
        let pos = self.pos();
        let invert = self.eat_word("unless") || self.eat_word("ifnot");
        if !invert { self.expect_word("if")?; }
        let mut cond = self.parse_cond_head()?;
        if invert { cond = Expr { kind: ExprKind::Unary(UnOp::Not, Box::new(cond)), pos }; }
        let mut arms = Vec::new();
        let mut otherwise = None;
        let braced = !prefix_do && *self.peek() == Tok::LBrace;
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
            self.keyword_if_depth += 1;
            self.eat(&Tok::Semi);
            let suffix_do = if prefix_do {
                self.expect_word("then")?;
                false
            } else if self.eat_word("do") {
                true
            } else if invert {
                // Bare 'then' only migrates old 'if' statements; 'unless' and 'ifnot' never had it.
                return Err(self.expected("'do' or '{' after the condition"));
            } else {
                self.expect_word("then")?; // migration statement form
                false
            };
            let stops = ["elif", "elseif", "else", "fi"];
            arms.push((cond, self.parse_stmts_until(&stops)?));
            loop {
                let is_elif = self.eat_word("elif")
                    || self.eat_word("elseif")
                    // Preserve the same-line migration alias; an 'else'
                    // followed by a new-line 'if' starts a nested statement
                    // with its own closing fi. Canonical arm spelling is elif.
                    || (self.is_word("else") && self.word_at(1) == Some("if")
                        && self.toks.get(self.i + 1).is_some_and(|next| next.pos.line == self.pos().line) && {
                        self.advance();
                        self.advance();
                        true
                    });
                if is_elif {
                    self.grow(1)?;
                    let c = self.parse_cond_head()?;
                    self.eat(&Tok::Semi);
                    if prefix_do {
                        self.expect_word("then")?;
                    } else if suffix_do {
                        self.expect_word("do")?;
                    } else if !(self.eat_word("then") || self.eat_word("do")) {
                        return Err(self.expected("'do' or legacy 'then'"));
                    }
                    arms.push((c, self.parse_stmts_until(&stops)?));
                } else if self.eat_word("else") {
                    let prefix = matches!(self.word_at(1), Some("if" | "unless" | "ifnot"))
                        && self.toks.get(self.i + 1).is_some_and(|head| head.pos.line == self.pos().line);
                    if suffix_do && self.toks[self.i - 1].pos.line == self.pos().line && !prefix {
                        self.eat_word("do");
                    }
                    otherwise = Some(self.parse_stmts_until(&["fi"])?);
                    break;
                } else {
                    break;
                }
            }
            self.keyword_if_depth -= 1;
        }
        // Braces are self-delimiting. The migration spelling `} fi` is
        // accepted only if the nearest enclosing keyword arm does not own fi.
        // 'unless' and 'ifnot' have no migration spelling.
        if braced {
            // Two adjacent 'fi' tokens explicitly close inner and outer ifs.
            if !invert && self.is_word("fi") && (!self.keyword_if_arm || self.word_at(1) == Some("fi")) {
                self.advance();
            }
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
    /// The first standalone slice accepts a single delimited subject. Reuse
    /// the existing checked match AST, never a synthetic callable or tuple.
    /// A comma is not a scalar match: product subjects need their own typed ABI.
    fn parse_standalone_match_subject(&mut self) -> R<(Expr, bool)> {
        if !self.eat(&Tok::Pipe) {
            return self.parse_expr().map(|subject| (subject, false));
        }
        if matches!(self.peek(), Tok::Pipe | Tok::Comma | Tok::Eof) {
            return Err(self.expected("a nonempty delimited match subject"));
        }
        let closing = self.find_delimited_match_end()?;
        let previous = self.delimited_match_end;
        self.delimited_match_end = Some(closing);
        let result = self.parse_expr();
        self.delimited_match_end = previous;
        let subject = result?;
        if *self.peek() == Tok::Comma {
            return Err(unsupported(self.pos(), "multiple delimited match subjects"));
        }
        if self.i != closing {
            return Err(self.expected("closing bar of delimited match subject"));
        }
        self.expect(Tok::Pipe, "'|' after delimited match subject")?;
        Ok((subject, true))
    }

    // Find the first single bar outside explicit grouping. Keep the ordinary
    // expression parser authoritative; this bounded scan only locates its end.
    fn find_delimited_match_end(&self) -> R<usize> {
        let mut closers = Vec::new();
        let mut i = self.i;
        let limit = self.toks.len().min(self.i.saturating_add(4096));
        while i < limit {
            let token = &self.toks[i];
            match &token.tok {
                Tok::LParen => closers.push(Tok::RParen),
                Tok::LBracket => closers.push(Tok::RBracket),
                Tok::LBrace => closers.push(Tok::RBrace),
                Tok::RParen | Tok::RBracket | Tok::RBrace => {
                    if closers.pop().as_ref() != Some(&token.tok) {
                        return Err(Diagnostic::new(token.pos, "E_SYNTAX",
                            "unbalanced delimited match subject"));
                    }
                }
                Tok::Pipe if closers.is_empty() => {
                    if self.toks.get(i + 1).is_some_and(|next| next.tok == Tok::Pipe) {
                        i += 1;
                    } else {
                        return Ok(i);
                    }
                }
                Tok::Eof => break,
                _ => {}
            }
            i += 1;
        }
        Err(Diagnostic::new(self.pos(), "E_SYNTAX",
            "missing closing bar or delimited match subject exceeds token budget"))
    }

    // Restricted imperative scalar switch. The checked Match IR already
    // retains one typed subject slot and one body per literal group. No guest
    // Pattern object or array is introduced. Require default in this slice.
    fn parse_scalar_colon_switch(&mut self, procedural: bool) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("switch")?;
        let subject = self.parse_expr()?;
        self.expect_word("over")?;
        let braced = self.eat(&Tok::LBrace);
        if !procedural && !braced {
            return Err(Diagnostic::new(pos, "E_SYNTAX",
                "imperative colon switch requires 'do switch' or 'switch over { ... }'"));
        }
        let mut arms = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut fallback = false;
        loop {
            if (braced && *self.peek() == Tok::RBrace) || (!braced && self.is_word("end")) { break; }
            if *self.peek() == Tok::Eof { return Err(self.expected("switch closing delimiter")); }
            self.grow(1)?;
            let at = self.pos();
            if fallback { return Err(Diagnostic::new(at, "E_MATCH", "default must be the final switch arm")); }
            let mut guard = None;
            let pattern = if self.eat_word("default") {
                fallback = true;
                Pattern::Wild
            } else {
                self.expect_word("case")?;
                // A bare comparison is a predicate, never a bool value
                // label. Retain the checker-owned guard and source order.
                let offset = usize::from(*self.peek() == Tok::Minus);
                let literal_start = matches!(self.peek_at(offset), Tok::Int(_));
                let literal_group = literal_start && matches!(self.peek_at(offset + 1), Tok::Colon | Tok::Comma);
                if !literal_group {
                    let previous_colon = self.ascription_colon;
                    self.ascription_colon = false;
                    let parsed = self.parse_expr();
                    self.ascription_colon = previous_colon;
                    let pred = parsed?;
                    let simple = |e: &Expr| matches!(&e.kind, ExprKind::Int(Some(_)) | ExprKind::Var(_))
                        || matches!(&e.kind, ExprKind::Unary(UnOp::Neg, inner)
                            if matches!(&inner.kind, ExprKind::Int(_)));
                    if !matches!(&pred.kind, ExprKind::Binary(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, lhs, rhs)
                        if simple(lhs) && simple(rhs)) {
                        return Err(unsupported(at, "switch predicate requires a comparison of scalar names or integer literals"));
                    }
                    if *self.peek() != Tok::Colon {
                        return Err(self.expected("':' after switch predicate (no mixed case lists)"));
                    }
                    guard = Some(pred);
                    Pattern::Wild
                } else {
                let mut labels = Vec::new();
                loop {
                    if labels.len() >= 64 || seen.len() >= 256 {
                        return Err(Diagnostic::new(at, "E_SOURCE_LIMIT", "scalar switch label limit"));
                    }
                    let label_pos = self.pos();
                    let negative = self.eat(&Tok::Minus);
                    let value = match self.peek().clone() {
                        Tok::Int(Some(v)) => if negative { -(v as i64) } else { v as i64 },
                        Tok::Int(None) if negative => i64::MIN,
                        Tok::Int(None) => return Err(Diagnostic::new(label_pos, "E_INTEGER_RANGE", "integer literal out of range")),
                        _ => return Err(unsupported(label_pos, "colon switch currently requires integer literal labels")),
                    };
                    self.advance();
                    if !seen.insert(value) {
                        return Err(Diagnostic::new(label_pos, "E_MATCH", "duplicate integer switch label"));
                    }
                    labels.push(value);
                    if !self.eat(&Tok::Comma) { break; }
                }
                Pattern::InInts(labels)
                }
            };
            self.expect(Tok::Colon, "':' after scalar switch label")?;
            self.enter()?;
            let previous = self.erlang_body;
            self.erlang_body = false;
            let previous_keyword_arm = self.keyword_if_arm;
            self.keyword_if_arm = false;
            let body = (|| -> R<Vec<Stmt>> {
                let mut body = Vec::new();
                loop {
                    if self.is_word("case") || self.is_word("default")
                        || (braced && *self.peek() == Tok::RBrace)
                        || (!braced && self.is_word("end")) { break; }
                    if *self.peek() == Tok::Eof || *self.peek() == Tok::RBrace || self.is_word("end") {
                        return Err(self.expected("matching switch delimiter"));
                    }
                    self.parse_stmt_into(&mut body)?;
                }
                if body.is_empty() { return Err(self.expected("nonempty switch arm body")); }
                Ok(body)
            })();
            self.erlang_body = previous;
            self.keyword_if_arm = previous_keyword_arm;
            self.leave();
            arms.push(MatchArm { pattern, guard, body: body?, pos: at });
        }
        if braced { self.expect(Tok::RBrace, "'}' to close switch")?; }
        else { self.expect_word("end")?; }
        self.height -= arms.len() as u32;
        self.eat(&Tok::Semi);
        if seen.is_empty() || !fallback {
            return Err(Diagnostic::new(pos, "E_MATCH", "scalar switch requires at least one integer case and a final default in this profile"));
        }
        Ok(Stmt::Match { subject, arms, pos })
    }

    fn parse_match(&mut self, procedural: bool) -> R<Stmt> {
        let pos = self.pos();
        self.expect_word("match")?;
        if *self.peek() == Tok::Lt {
            return Err(unsupported(self.pos(), "value match ('match<T>')"));
        }
        self.eat_word("first");
        let (subject, delimited) = self.parse_standalone_match_subject()?;
        let over = self.eat_word("over");
        if delimited && !over {
            return Err(self.expected("'over' after delimited match subject"));
        }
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
        let mut constrained_literals = std::collections::BTreeSet::new();
        loop {
            let done = if braced { *self.peek() == Tok::RBrace } else { self.is_word("end") };
            if done || *self.peek() == Tok::Eof {
                break;
            }
            self.grow(1)?;
            let apos = self.pos();
            let membership = over && self.eat_word("in");
            let type_test = over && self.is_word("is");
            let prefixed = over && !membership && !type_test && self.eat_word("on");
            let mut constraint = None;
            let pattern = if membership {
                self.parse_int_membership()?
            } else if !over && self.eat_word("else") {
                Pattern::Wild
            } else if over && !prefixed && !type_test {
                self.parse_direct_pattern_arm()?
            } else {
                let (pattern, implied) = self.parse_pattern_with_constraint(&mut constrained_literals)?;
                constraint = implied;
                pattern
            };
            let guard = if self.eat_word("when") {
                if constraint.is_some() {
                    return Err(unsupported(self.pos(), "additional guard on constrained payload capture"));
                }
                Some(self.parse_expr()?)
            } else { constraint };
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
        if delimited { self.eat(&Tok::Semi); }
        Ok(Stmt::Match { subject, arms, pos })
    }

    /// A return-position match expression:
    /// `return match value over on P -> expr, default -> expr, end`.
    ///
    /// Lowering to statement match deliberately reuses the existing
    /// once-only subject evaluation, exhaustive pattern checker, strict return
    /// typing, unreachable-arm detection and Wasm branches. It does not
    /// pretend that arbitrary expressions are value matches.
    /// Restricted scalar state loop in return or explicitly typed binding
    /// position. A valued break returns directly or assigns the private
    /// result slot then exits the lexical loop. Arbitrary expression
    /// contexts still require typed CFG lowering.
    fn parse_scalar_state_loop(&mut self, pos: Pos, result_slot: Option<&str>, infer: bool, result_ty: &mut Option<Type>) -> R<Stmt> {
        if self.in_generator || self.state_method || self.erlang_body || self.struct_value_bindings.is_some() {
            return Err(unsupported(pos, "state loop in this callable profile"));
        }
        self.expect_word("loop")?;
        self.expect(Tok::LParen, "'(' after loop")?;
        let mut state: Vec<(String, Type)> = Vec::new();
        let mut outer = Vec::new();
        if *self.peek() == Tok::RParen {
            return Err(Diagnostic::new(pos, "E_RECUR_ARITY", "state loop requires at least one binding"));
        }
        loop {
            if !self.is_word("val") {
                return Err(Diagnostic::new(self.pos(), "E_RECUR_BINDING", "state loop requires explicit val"));
            }
            let Stmt::Bind { name, ty, init, pos: at, .. } = self.parse_binding()? else {
                unreachable!("parse_binding always returns a binding");
            };
            // Infer only from the same closed scalar grammar used for result
            // hints. The normal checker still validates each initializer.
            // Explicit annotations are never replaced by inferred types.
            let ty = ty.or_else(|| Self::scalar_loop_result_hint(&init, &state))
                .filter(|t| matches!(t, Type::Int | Type::Bool | Type::Float | Type::Str))
                .ok_or_else(|| unsupported(at, "state loop requires an unambiguous primitive state type"))?;
            if state.iter().any(|(n, _)| n == &name) {
                return Err(Diagnostic::new(at, "E_DUPLICATE", "duplicate state binder"));
            }
            if state.len() >= MAX_PARAMS {
                return Err(Diagnostic::new(at, "E_SOURCE_LIMIT", "too many state binders"));
            }
            if !Self::state_loop_scalar(&init, &state) {
                return Err(unsupported(at, "state initializer outside closed scalar profile"));
            }
            // The source binding is visible to subsequent initializers.
            outer.push(Stmt::Bind { kind: BindKind::Val, name: name.clone(), ty: Some(ty), init, pos: at });
            let slot = format!("\0recur_state_{}", state.len());
            outer.push(Stmt::Bind { kind: BindKind::Let, name: slot, ty: Some(ty),
                init: Expr { kind: ExprKind::Var(name.clone()), pos: at }, pos: at });
            state.push((name, ty));
            if !self.eat(&Tok::Comma) { break; }
        }
        self.expect(Tok::RParen, "')' after state bindings")?;
        let (mut body, terminal, _, has_break) = self.parse_state_loop_body(&state, result_slot, infer, result_ty)?;
        if !terminal {
            return Err(Diagnostic::new(pos, "E_RECUR_TAIL", "state loop body may not fall through"));
        }
        if !has_break {
            return Err(Diagnostic::new(pos, "E_LOOP_VALUE", "state loop needs a valued break"));
        }
        let mut iteration = Vec::new();
        for (i, (name, ty)) in state.iter().enumerate() {
            iteration.push(Stmt::Bind { kind: BindKind::Val, name: name.clone(), ty: Some(*ty),
                init: Expr { kind: ExprKind::Var(format!("\0recur_state_{i}")), pos }, pos });
        }
        iteration.append(&mut body);
        outer.push(Stmt::Loop { body: iteration, pos });
        self.terminator()?;
        Ok(Stmt::Block(outer))
    }

    // No captures, member/actor accesses, calls, ownership operations or
    // implicit propagation in the first state loop slice. Existing typed
    // arithmetic validates the admitted expression tree and traps.
    fn state_loop_scalar(e: &Expr, state: &[(String, Type)]) -> bool {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Float(_) | ExprKind::Str(_) => true,
            ExprKind::Var(n) => state.iter().any(|(name, _)| name == n),
            ExprKind::Unary(_, a) => Self::state_loop_scalar(a, state),
            ExprKind::Binary(_, a, b) => Self::state_loop_scalar(a, state) && Self::state_loop_scalar(b, state),
            ExprKind::Ternary(a, b, c) => Self::state_loop_scalar(a, state) && Self::state_loop_scalar(b, state) && Self::state_loop_scalar(c, state),
            _ => false,
        }
    }

    // A conservative hint only for the closed scalar grammar. Every
    // expression is still independently typechecked by the ordinary checker;
    // no evaluation or coercion is performed here. Ambiguous forms require
    // an explicit annotation until the typed expression join exists.
    fn scalar_loop_result_hint(e: &Expr, state: &[(String, Type)]) -> Option<Type> {
        use BinOp::*;
        match &e.kind {
            ExprKind::Int(_) => Some(Type::Int),
            ExprKind::Bool(_) => Some(Type::Bool),
            ExprKind::Float(_) => Some(Type::Float),
            ExprKind::Str(_) => Some(Type::Str),
            ExprKind::Var(n) => state.iter().find(|(name, _)| name == n).map(|(_, ty)| *ty),
            ExprKind::Unary(op, a) => {
                let ty = Self::scalar_loop_result_hint(a, state)?;
                match (op, ty) {
                    (UnOp::Neg | UnOp::Plus, Type::Int | Type::Float) => Some(ty),
                    (UnOp::Not, Type::Bool) | (UnOp::BitNot, Type::Int) => Some(ty),
                    _ => None,
                }
            }
            ExprKind::Binary(op, a, b) => {
                let a = Self::scalar_loop_result_hint(a, state)?;
                let b = Self::scalar_loop_result_hint(b, state)?;
                match op {
                    Add | Sub | Mul if a == b && matches!(a, Type::Int | Type::Float) => Some(a),
                    Add if a == Type::Str && b == Type::Str => Some(Type::Str),
                    Eq | Ne | Lt | Le | Gt | Ge if a == b => Some(Type::Bool),
                    And | Or | Xor | BitXor if a == Type::Bool && b == Type::Bool => Some(Type::Bool),
                    BitAnd | BitOr | BitXor | Shl | LShr | AShr if a == Type::Int && b == Type::Int => Some(Type::Int),
                    _ => None,
                }
            }
            ExprKind::Ternary(cond, yes, no) => {
                if Self::scalar_loop_result_hint(cond, state)? != Type::Bool { return None; }
                let yes = Self::scalar_loop_result_hint(yes, state)?;
                (Self::scalar_loop_result_hint(no, state)? == yes).then_some(yes)
            }
            _ => None,
        }
    }

    /// (body, all paths exit, contains recur, contains valued break).
    fn parse_state_loop_body(&mut self, state: &[(String, Type)], result_slot: Option<&str>, infer: bool, result_ty: &mut Option<Type>) -> R<(Vec<Stmt>, bool, bool, bool)> {
        self.expect(Tok::LBrace, "'{' for state loop")?;
        self.enter()?;
        let result = (|| {
            let mut body = Vec::new();
            let (mut terminal, mut has_recur, mut has_break) = (false, false, false);
            while *self.peek() != Tok::RBrace {
                let at = self.pos();
                if terminal || has_recur {
                    return Err(Diagnostic::new(at, "E_RECUR_TAIL", "recur must be in tail position"));
                }
                if self.eat_word("break") {
                    if matches!(self.peek(), Tok::Semi | Tok::RBrace | Tok::Eof) {
                        return Err(Diagnostic::new(at, "E_RECUR_TAIL", "state loop requires a valued break"));
                    }
                    let value = self.parse_expr()?;
                    if !Self::state_loop_scalar(&value, state) { return Err(unsupported(at, "state loop break outside closed scalar profile")); }
                    self.terminator()?;
                    if infer {
                        let ty = Self::scalar_loop_result_hint(&value, state)
                            .ok_or_else(|| unsupported(at, "inferred loop result needs an unambiguous scalar type"))?;
                        if result_ty.is_some_and(|old| old != ty) {
                            return Err(Diagnostic::new(at, "E_TYPE", "valued breaks have different result types"));
                        }
                        *result_ty = Some(ty);
                    }
                    if let Some(slot) = result_slot {
                        body.push(Stmt::Assign { name: slot.to_owned(), value, pos: at });
                        body.push(Stmt::Break(at));
                    } else {
                        body.push(Stmt::Return(Some(value), at));
                    }
                    terminal = true;
                    has_break = true;
                } else if self.eat_word("recur") {
                    let args = self.parse_args()?;
                    if args.len() != state.len() {
                        return Err(Diagnostic::new(at, "E_RECUR_ARITY", "recur state arity mismatch"));
                    }
                    self.terminator()?;
                    let mut staged = Vec::new();
                    for (i, (arg, (_, ty))) in args.into_iter().zip(state).enumerate() {
                        if !Self::state_loop_scalar(&arg, state) { return Err(unsupported(at, "recur operand outside closed scalar profile")); }
                        staged.push(Stmt::Bind { kind: BindKind::Val, name: format!("\0recur_next_{i}"),
                            ty: Some(*ty), init: arg, pos: at });
                    }
                    // All operands checked and evaluated before publishing
                    // the next iteration's slots. No partially committed state.
                    for i in 0..state.len() {
                        staged.push(Stmt::Assign { name: format!("\0recur_state_{i}"),
                            value: Expr { kind: ExprKind::Var(format!("\0recur_next_{i}")), pos: at }, pos: at });
                    }
                    staged.push(Stmt::Continue(at));
                    body.push(Stmt::Block(staged));
                    terminal = true;
                    has_recur = true;
                } else if self.eat_word("if") {
                    let cond = self.parse_cond_head()?;
                    if !Self::state_loop_scalar(&cond, state) { return Err(unsupported(at, "state loop predicate outside closed scalar profile")); }
                    let (yes, yt, yr, yb) = self.parse_state_loop_body(state, result_slot, infer, result_ty)?;
                    let (other, nt, nr, nb) = if self.eat_word("else") {
                        let (no, t, r, b) = self.parse_state_loop_body(state, result_slot, infer, result_ty)?;
                        (Some(no), t, r, b)
                    } else { (None, false, false, false) };
                    self.eat_word("fi");
                    terminal = yt && nt;
                    has_recur |= yr || nr;
                    has_break |= yb || nb;
                    body.push(Stmt::If { arms: vec![(cond, yes)], otherwise: other, pos: at });
                } else if self.is_word("continue") {
                    return Err(Diagnostic::new(at, "E_RECUR_TAIL", "state loop requires recur, not continue"));
                } else {
                    return Err(unsupported(at, "statement outside closed scalar state loop profile"));
                }
            }
            self.advance();
            Ok((body, terminal, has_recur, has_break))
        })();
        self.leave();
        result
    }

    /// First executable profile: a typed scalar or already admitted
    /// Option/Result operand, and literal scalar approval selectors.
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

    // Restricted typed braced arms: every admitted normal path must end in
    // a valued callable return. Attach the same exact ascription used by
    // expression arms to each leaf, before ordinary checking/lowering.
    // Reject cleanup, loop transfers and arbitrary control-flow prefixes
    // until explicit MIR result-region edges can represent them.
    fn ascribe_typed_match_arm(body: &mut [Stmt], ty: Type) -> bool {
        let Some((last, prefix)) = body.split_last_mut() else { return false; };
        if !prefix.iter().all(|stmt| matches!(stmt,
            Stmt::Bind { kind: BindKind::Val | BindKind::Const, .. })) {
            return false;
        }
        match last {
            Stmt::Return(Some(value), at) => {
                let old = value.clone();
                *value = Expr { kind: ExprKind::Ascribe(Box::new(old), ty, false), pos: *at };
                true
            }
            Stmt::Block(inner) => Self::ascribe_typed_match_arm(inner, ty),
            Stmt::If { arms, otherwise: Some(other), .. } =>
                !arms.is_empty()
                    && arms.iter_mut().all(|(_, branch)| Self::ascribe_typed_match_arm(branch, ty))
                    && Self::ascribe_typed_match_arm(other, ty),
            // A nested value match: every arm returns its own checked value.
            Stmt::Match { arms, .. } =>
                !arms.is_empty()
                    && arms.iter_mut().all(|arm| Self::ascribe_typed_match_arm(&mut arm.body, ty)),
            _ => false,
        }
    }

    // The return-position slice uses callable-return lowering only after
    // a value-producing arm is established. Unlike guard_failure_exits,
    // a trailing return cannot conceal an earlier escaping loop transfer.
    // Preserve straight-line prefixes and lexical cleanup registration;
    // richer control-flow prefixes require an explicit result-region CFG.
    fn return_match_arm_has_result(body: &[Stmt]) -> bool {
        let Some((last, prefix)) = body.split_last() else { return false; };
        if !prefix.iter().all(|stmt| matches!(stmt,
            Stmt::Bind { .. } | Stmt::Assign { .. } | Stmt::FieldAssign { .. } |
            Stmt::Expr(_) | Stmt::Defer { .. } | Stmt::Recover { .. })) {
            return false;
        }
        match last {
            Stmt::Return(Some(_), _) => true,
            Stmt::Block(inner) => Self::return_match_arm_has_result(inner),
            Stmt::If { arms, otherwise: Some(other), .. } =>
                !arms.is_empty()
                    && arms.iter().all(|(_, b)| Self::return_match_arm_has_result(b))
                    && Self::return_match_arm_has_result(other),
            _ => false,
        }
    }

    /// An optional static result clause of one value arm, before its arrow:
    /// `: T`, `(: T)` or `(=> T)`. It is checked exactly and never converts.
    fn parse_match_arm_result(&mut self) -> R<Option<Type>> {
        let grouped = self.at_grouped_result_clause();
        if grouped {
            self.advance();
            self.advance();
        } else if !self.eat(&Tok::Colon) {
            return Ok(None);
        }
        let ty = self.parse_match_result_type()?;
        if grouped { self.expect(Tok::RParen, "')' after arm result clause")?; }
        Ok(Some(ty))
    }

    /// No call or grouped expression can start with `:` or `=>`.
    fn at_grouped_result_clause(&self) -> bool {
        *self.peek() == Tok::LParen && matches!(self.peek_at(1), Tok::Colon | Tok::FatArrow)
    }

    fn parse_match_result_type(&mut self) -> R<Type> {
        let at = self.pos();
        let ty = self.parse_type()?;
        if !matches!(ty, Type::Int | Type::Bool | Type::Float | Type::Str) {
            return Err(unsupported(at, "typed match result outside primitive profile"));
        }
        Ok(ty)
    }

    /// Each arm has at most one result clause, wherever it is written.
    fn set_match_arm_result(&self, current: &mut Option<Type>, next: Option<Type>) -> R<()> {
        if next.is_some() && current.is_some() {
            return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate value arm result annotation"));
        }
        if next.is_some() { *current = next; }
        Ok(())
    }

    /// `-> <T> value` and `-> value as <T>`.
    fn parse_match_arm_angle_result(&mut self, trailing: bool) -> R<Option<Type>> {
        let here = if trailing { self.is_word("as") && *self.peek_at(1) == Tok::Lt }
            else { *self.peek() == Tok::Lt };
        if !here { return Ok(None); }
        if trailing { self.advance(); }
        self.advance();
        let ty = self.parse_match_result_type()?;
        self.expect(Tok::Gt, "'>' after arm result type")?;
        Ok(Some(ty))
    }

    fn parse_return_match(&mut self, pos: Pos, callable: bool) -> R<Stmt> {
        let switch = self.eat_word("switch");
        if !switch { self.expect_word("match")?; }
        // Restricted return-position typed match: use the existing exact,
        // non-converting type ascription on every value arm.
        let result_type = if self.eat(&Tok::Lt) {
            let ty = self.parse_match_result_type()?;
            self.expect(Tok::Gt, "'>' after match result type")?;
            Some(ty)
        } else { None };
        if switch && result_type.is_none() {
            return Err(unsupported(pos, "return switch requires an explicit primitive result type"));
        }
        let (subject, _) = self.parse_standalone_match_subject()?;
        self.expect_word("over")?;
        let mut arms = Vec::new();
        let mut constrained_literals = std::collections::BTreeSet::new();
        let mut named = false;
        let mut range_seen = false;
        let mut intervals = Vec::new();
        while !self.is_word("end") {
            if *self.peek() == Tok::Eof {
                return Err(Diagnostic::new(self.pos(), "E_EOF", "expected 'end' to close return match"));
            }
            self.grow(1)?;
            let apos = self.pos();
            let mut constraint = None;
            let mut interval = None;
            let pattern = if switch {
                if self.eat_word("default") {
                    Pattern::Wild
                } else {
                    self.expect_word("case")?;
                    let negative = self.eat(&Tok::Minus);
                    let pat = if negative {
                        let at = self.pos();
                        let value = match self.peek().clone() {
                            Tok::Int(Some(v)) => -(v as i64),
                            Tok::Int(None) => i64::MIN,
                            _ => return Err(unsupported(at, "negative switch label requires an integer literal")),
                        };
                        self.advance();
                        Pattern::Int(value)
                    } else {
                        // Do not admit a Pattern constant or a nominal variant
                        // through the general pattern parser.
                        let nominal = self.word_at(0).is_some()
                            && *self.peek_at(1) == Tok::Dot;
                        if !nominal && !matches!(self.peek(), Tok::Int(_))
                            && !matches!(self.word_at(0), Some("true" | "false")) {
                            return Err(unsupported(apos, "typed switch requires scalar literal or nominal variant cases or default"));
                        }
                        let parsed = self.parse_pattern()?;
                        if nominal && !matches!(parsed, Pattern::Variant(_, _)) {
                            return Err(unsupported(apos, "qualified switch case must be a nominal enum variant"));
                        }
                        parsed
                    };
                    if !matches!(pat, Pattern::Int(_) | Pattern::Bool(_) | Pattern::Variant(_, _)) {
                        return Err(unsupported(apos, "typed switch requires scalar literal cases or default"));
                    }
                    pat
                }
            } else if self.word_at(0).is_some_and(|n| self.named_pattern_enums.contains_key(n)) {
                if result_type.as_ref() != Some(&Type::Int) {
                    return Err(unsupported(apos, "named pattern requires typed int return match"));
                }
                named = true;
                let (lo, hi) = self.named_pattern_ref(true)?;
                interval = Some((lo, hi));
                if lo == hi && lo >= i64::MIN as i128 && hi <= i64::MAX as i128 { Pattern::Int(lo as i64) }
                else { range_seen = true; Pattern::Wild }
            } else if self.eat_word("default") {
                Pattern::Wild
            } else if self.eat_word("in") {
                self.parse_int_membership()?
            } else if self.is_word("is") {
                self.parse_static_type_pattern()?
            } else if self.eat_word("on") {
                let (pattern, implied) = self.parse_pattern_with_constraint(&mut constrained_literals)?;
                constraint = implied;
                pattern
            } else {
                self.parse_direct_pattern_arm()?
            };
            // The guard sees a pattern binding only after that pattern
            // matches. A guarded catch-all does not prove exhaustiveness.
            // The existing match type checker enforces these properties.
            let mut arm_result = self.parse_match_arm_result()?;
            let guard = if self.eat_word("when") {
                if constraint.is_some() {
                    return Err(unsupported(self.pos(), "additional guard on constrained payload capture"));
                }
                // An outer ':' after the guard starts the arm's result clause.
                let saved = std::mem::replace(&mut self.ascription_colon, false);
                let guard = self.parse_expr();
                self.ascription_colon = saved;
                Some(guard?)
            } else { constraint };
            let after_guard = self.parse_match_arm_result()?;
            self.set_match_arm_result(&mut arm_result, after_guard)?;
            self.expect(Tok::Arrow, "'->' in a return match arm")?;
            let after_arrow = self.parse_match_arm_angle_result(false)?;
            self.set_match_arm_result(&mut arm_result, after_arrow)?;
            let braced = *self.peek() == Tok::LBrace;
            let body = if braced {
                let mut body = self.parse_block()?;
                let trailing = self.parse_match_arm_angle_result(true)?;
                self.set_match_arm_result(&mut arm_result, trailing)?;
                // The arm's own type is checked first, then the header's.
                for ty in [arm_result, result_type].into_iter().flatten() {
                    if !Self::ascribe_typed_match_arm(&mut body, ty) {
                        return Err(Diagnostic::new(apos, "E_RETURN",
                            "braced typed match arm must produce a value on every admitted normal path"));
                    }
                }
                if arm_result.is_none() && result_type.is_none() && !(if callable { Self::return_match_arm_has_result(&body) }
                    else { guard_failure_exits(&body) }) {
                    return Err(Diagnostic::new(apos, "E_RETURN",
                        "braced return match arm must produce a value on every normal path"));
                }
                body
            } else {
                let mut value = self.parse_expr_with_result_boundary(true)?;
                let trailing = self.parse_match_arm_angle_result(true)?;
                self.set_match_arm_result(&mut arm_result, trailing)?;
                for ty in [arm_result, result_type].into_iter().flatten() {
                    value = Expr { kind: ExprKind::Ascribe(Box::new(value), ty, false), pos: apos };
                }
                vec![Stmt::Return(Some(value), apos)]
            };
            intervals.push(interval);
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                pos: apos,
            });
            if self.is_word("as") && *self.peek_at(1) == Tok::Lt {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate value arm result annotation"));
            }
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
        if range_seen {
            self.terminator()?;
            return self.lower_named_range_match(subject, arms, intervals, pos);
        }
        if named {
            let mut values = std::collections::BTreeSet::new();
            let mut fallback = false;
            for (i, arm) in arms.iter().enumerate() {
                if arm.guard.is_some() { return Err(unsupported(arm.pos, "guarded named pattern")); }
                match &arm.pattern {
                    Pattern::Int(n) if values.insert(*n) => {},
                    Pattern::Int(_) => return Err(Diagnostic::new(arm.pos, "E_MATCH", "overlapping named pattern")),
                    Pattern::Wild if i + 1 == arms.len() => fallback = true,
                    _ => return Err(unsupported(arm.pos, "named pattern requires disjoint integer or final wildcard arms")),
                }
            }
            if !fallback { return Err(Diagnostic::new(pos, "E_MATCH", "non-exhaustive named pattern")); }
        }
        self.terminator()?;
        Ok(Stmt::Match { subject, arms, pos })
    }

    /// Closed compile-time direct arms only. Preserve source array order rather
    /// than indexing the flattened membership union. Do not accept arbitrary
    /// bare identifiers as binders or silently evaluate runtime expressions.
    // Closed, file-prefix named equality patterns. No runtime enum or payload
    // allocation: references become the existing exact i64 Pattern::Int.
    // Prove a sorted disjoint contiguous frontier in i128. The runtime
    // subject is evaluated once, and every branch stays independently typed.
    // No new runtime pattern representation; reuse checked Bind/If/Return.
    fn lower_named_range_match(&mut self, subject: Expr, arms: Vec<MatchArm>, intervals: Vec<Option<(i128, i128)>>, pos: Pos) -> R<Stmt> {
        if arms.len() > 64 { return Err(unsupported(pos, "named range arm limit")); }
        let min = i64::MIN as i128;
        let max = i64::MAX as i128;
        let mut spans = Vec::new();
        let mut original = Vec::new();
        let mut fallback = false;
        for (i, (arm, interval)) in arms.iter().zip(intervals).enumerate() {
            if arm.guard.is_some() { return Err(unsupported(arm.pos, "guarded named range")); }
            let span = match (interval, &arm.pattern) {
                (Some(span), _) => Some(span),
                (None, Pattern::Int(n)) => Some((*n as i128, *n as i128)),
                (None, Pattern::Wild) if i + 1 == arms.len() => { fallback = true; None },
                _ => return Err(unsupported(arm.pos, "named range requires integer arms or final wildcard")),
            };
            if let Some((lo, hi)) = span {
                if lo < min || hi > max || lo > hi { return Err(Diagnostic::new(arm.pos, "E_MATCH", "unreachable empty named range")); }
                spans.push((lo, hi));
            }
            original.push(span);
        }
        spans.sort_unstable();
        let mut frontier = min;
        let mut gap = None;
        let mut previous = None;
        for (lo, hi) in spans {
            if previous.is_some_and(|p| lo <= p) { return Err(Diagnostic::new(pos, "E_MATCH", format!("overlapping named range at {lo}"))); }
            if gap.is_none() && lo > frontier { gap = Some(frontier); }
            frontier = hi + 1;
            previous = Some(hi);
        }
        if gap.is_none() && frontier <= max { gap = Some(frontier); }
        if !fallback {
            if let Some(g) = gap { return Err(Diagnostic::new(pos, "E_MATCH", format!("non-exhaustive named range; uncovered value {g}"))); }
        } else if gap.is_none() { return Err(Diagnostic::new(pos, "E_MATCH", "unreachable wildcard after complete named range coverage")); }
        let slot = format!("\0named_range_subject_{}", self.i);
        let literal = |n: i64| -> Expr {
            let magnitude = n.unsigned_abs();
            let inner = Expr { kind: ExprKind::Int(if magnitude == 1u64 << 63 { None } else { Some(magnitude) }), pos };
            if n < 0 { Expr { kind: ExprKind::Unary(UnOp::Neg, Box::new(inner)), pos } } else { inner }
        };
        let compare = |op, n| Expr { kind: ExprKind::Binary(op, Box::new(Expr { kind: ExprKind::Var(slot.clone()), pos }), Box::new(literal(n))), pos };
        let mut cases = Vec::new();
        let mut otherwise = None;
        let count = arms.len();
        for (i, (arm, span)) in arms.into_iter().zip(original).enumerate() {
            if i + 1 == count { otherwise = Some(arm.body); continue; }
            let (lo, hi) = span.expect("checked non-final interval");
            let cond = if lo == hi { compare(BinOp::Eq, lo as i64) } else {
                Expr { kind: ExprKind::Binary(BinOp::And, Box::new(compare(BinOp::Ge, lo as i64)), Box::new(compare(BinOp::Le, hi as i64))), pos }
            };
            cases.push((cond, arm.body));
        }
        let mut body = vec![Stmt::Bind { kind: BindKind::Val, name: slot, ty: Some(Type::Int), init: subject, pos }];
        if cases.is_empty() { body.extend(otherwise.unwrap_or_default()); }
        else { body.push(Stmt::If { arms: cases, otherwise, pos }); }
        Ok(Stmt::Block(body))
    }

    fn named_pattern_enum_ahead(&self) -> bool {
        if !(self.word_at(0) == Some("define") && self.word_at(1) == Some("enum")
            && self.word_at(3) == Some("as") && self.word_at(4).is_some()) {
            return false;
        }
        if *self.peek_at(5) == Tok::Arrow { return true; }
        if *self.peek_at(5) != Tok::LParen { return false; }
        // A payload variant also starts with a parenthesis. Only an explicit
        // arrow after the first member's balanced parameters selects patterns.
        let mut depth = 0usize;
        for offset in 5..self.toks.len().saturating_sub(self.i) {
            match self.peek_at(offset) {
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 { return *self.peek_at(offset + 1) == Tok::Arrow; }
                }
                Tok::Eof => return false,
                _ => {}
            }
        }
        false
    }

    fn named_pattern_i64(&mut self) -> R<i64> {
        let pos = self.pos();
        let neg = self.eat(&Tok::Minus);
        let n = match self.peek() {
            Tok::Int(Some(v)) => if neg { -(*v as i64) } else { *v as i64 },
            Tok::Int(None) if neg => i64::MIN,
            _ => return Err(Diagnostic::new(pos, "E_PATTERN_TYPE", "named pattern input requires an exact signed i64 literal")),
        };
        self.advance();
        Ok(n)
    }

    fn parse_named_pattern_enum(&mut self) -> R<()> {
        self.expect_word("define")?;
        self.expect_word("enum")?;
        let index = self.i;
        let (name, pos) = self.ident("a named pattern enum")?;
        if matches!(name.as_str(), "Pattern" | "Int" | "String" | "Option" | "Result" | "Some" | "None" | "Ok" | "Err" | "Integer" | "Symbol" | "f64" | "boolean")
            || self.pattern_constants.contains_key(&name) || self.pattern_type_aliases.contains_key(&name)
            || self.named_pattern_enums.contains_key(&name) {
            return Err(Diagnostic::new(pos, "E_PATTERN_NAME", "duplicate or reserved named pattern enum"));
        }
        if self.named_pattern_enums.len() >= 64 {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "named pattern enum limit"));
        }
        self.pattern_name_uses.insert(index);
        self.named_pattern_enums.insert(name.clone(), Default::default());
        self.expect_word("as")?;
        while !self.eat_word("end") {
            let (member, mpos) = self.ident("a named pattern member")?;
            let members = &self.named_pattern_enums[&name];
            if member == name || members.contains_key(&member) || members.len() >= 64 {
                return Err(Diagnostic::new(mpos, "E_PATTERN_NAME", "duplicate, reserved or excessive named pattern member"));
            }
            let mut params = Vec::new();
            if self.eat(&Tok::LParen) {
                loop {
                    self.expect_word("int")?;
                    let (param, ppos) = self.ident("a pattern parameter")?;
                    if param == name || param == member || params.contains(&param) || params.len() >= 2 {
                        return Err(Diagnostic::new(ppos, "E_PATTERN_NAME", "invalid, duplicate or excessive pattern parameter"));
                    }
                    params.push(param);
                    if !self.eat(&Tok::Comma) { break; }
                }
                self.expect(Tok::RParen, "')' after pattern parameters")?;
            }
            self.expect(Tok::Arrow, "'->' in named pattern declaration")?;
            let value = if !params.is_empty() {
                self.expect_word("on")?;
                if params.len() == 2 {
                    self.expect_word(&params[0])?;
                    self.expect(Tok::Dot, "first '.' in named range")?;
                    self.expect(Tok::Dot, "second '.' in named range")?;
                    self.expect_word(&params[1])?;
                    NamedPatternTemplate::Between
                } else {
                    let op = self.peek().clone();
                    let template = match op {
                        Tok::Lt => NamedPatternTemplate::Below,
                        Tok::Gt => NamedPatternTemplate::Above,
                        Tok::Le => NamedPatternTemplate::AtMost,
                        Tok::Ge => NamedPatternTemplate::AtLeast,
                        _ => NamedPatternTemplate::Exact,
                    };
                    if !matches!(template, NamedPatternTemplate::Exact) { self.advance(); }
                    self.expect_word(&params[0])?;
                    template
                }
            } else if self.eat_word("on") {
                let op = self.peek().clone();
                if matches!(op, Tok::Lt | Tok::Le | Tok::Gt | Tok::Ge) {
                    self.advance();
                    let n = self.named_pattern_i64()? as i128;
                    let (lo,hi) = match op {
                        Tok::Lt => (i64::MIN as i128, n - 1),
                        Tok::Le => (i64::MIN as i128, n),
                        Tok::Gt => (n + 1, i64::MAX as i128),
                        Tok::Ge => (n, i64::MAX as i128),
                        _ => unreachable!(),
                    };
                    NamedPatternTemplate::Closed(lo,hi)
                } else {
                    let n = self.named_pattern_i64()? as i128;
                    if self.eat(&Tok::Dot) {
                        self.expect(Tok::Dot, "second '.' in named range")?;
                        NamedPatternTemplate::Closed(n, self.named_pattern_i64()? as i128)
                    } else { NamedPatternTemplate::Closed(n, n) }
                }
            } else {
                let (lo,hi) = self.named_pattern_ref(false)?;
                NamedPatternTemplate::Closed(lo,hi)
            };
            self.named_pattern_enums.get_mut(&name).unwrap().insert(member, value);
            self.eat(&Tok::Semi);
        }
        Ok(())
    }

    fn named_pattern_ref(&mut self, allow_parameter: bool) -> R<(i128, i128)> {
        let pos = self.pos();
        let index = self.i;
        let (name, _) = self.ident("a named pattern enum")?;
        self.expect(Tok::Dot, "'.' before named pattern member")?;
        let (member, _) = self.ident("a named pattern member")?;
        let value = self.named_pattern_enums.get(&name).and_then(|m| m.get(&member)).copied()
            .ok_or_else(|| Diagnostic::new(pos, "E_PATTERN_NAME", "unknown or forward/cyclic named pattern member"))?;
        self.pattern_name_uses.insert(index);
        if let NamedPatternTemplate::Closed(lo,hi) = value {
            if *self.peek() == Tok::LParen {
                return Err(Diagnostic::new(pos, "E_PATTERN_TYPE", "closed pattern takes no arguments"));
            }
            Ok((lo,hi))
        } else {
            if !allow_parameter { return Err(unsupported(pos, "parameterized pattern alias")); }
            self.expect(Tok::LParen, "'(' before named pattern input")?;
            let n = self.named_pattern_i64()? as i128;
            let interval = match value {
                NamedPatternTemplate::Exact => (n,n),
                NamedPatternTemplate::Between => {
                    self.expect(Tok::Comma, "',' between named range inputs")?;
                    (n,self.named_pattern_i64()? as i128)
                },
                NamedPatternTemplate::Below => (i64::MIN as i128,n-1),
                NamedPatternTemplate::Above => (n+1,i64::MAX as i128),
                NamedPatternTemplate::AtMost => (i64::MIN as i128,n),
                NamedPatternTemplate::AtLeast => (n,i64::MAX as i128),
                NamedPatternTemplate::Closed(..) => unreachable!(),
            };
            self.expect(Tok::RParen, "')' after named pattern input")?;
            Ok(interval)
        }
    }

    // A bounded scalar constrained capture is syntactic sugar for an
    // immutable ADT binder with a pure typed equality guard. The existing
    // checker checks the variant before reading payload, requires same-type
    // equality, and treats a guard as conditional for exhaustiveness.
    fn parse_pattern_with_constraint(
        &mut self,
        literals: &mut std::collections::BTreeSet<(String, i64)>,
    ) -> R<(Pattern, Option<Expr>)> {
        let pos = self.pos();
        let variant = match self.word_at(0) {
            Some("Some" | "Ok" | "Err") => self.word_at(0).unwrap().to_owned(),
            _ => return Ok((self.parse_pattern()?, None)),
        };
        let dotted = *self.peek_at(1) == Tok::Dot && *self.peek_at(2) == Tok::LParen
            && matches!(self.peek_at(3), Tok::Int(_) | Tok::Minus);
        let keyword = self.word_at(1) == Some("of")
            && matches!(self.peek_at(2), Tok::Int(_) | Tok::Minus);
        if !dotted && !keyword {
            return Ok((self.parse_pattern()?, None));
        }
        self.advance(); // variant
        if dotted {
            self.expect(Tok::Dot, "'.' before structural payload")?;
            self.expect(Tok::LParen, "'(' after structural dot")?;
        } else {
            self.expect_word("of")?;
        }
        let at = self.pos();
        let negative = self.eat(&Tok::Minus);
        let Tok::Int(magnitude) = self.peek().clone() else {
            return Err(self.expected("an integer literal payload constraint"));
        };
        let key = match (negative, magnitude) {
            (true, None) => i64::MIN,
            (false, None) => return Err(Diagnostic::new(at, "E_INTEGER_RANGE", "positive integer payload constraint exceeds int")),
            (true, Some(n)) => -(n as i64),
            (false, Some(n)) => n as i64,
        };
        self.advance();
        let operand = Expr { kind: ExprKind::Int(magnitude), pos: at };
        let operand = if negative {
            Expr { kind: ExprKind::Unary(UnOp::Neg, Box::new(operand)), pos: at }
        } else { operand };
        if dotted {
            self.expect(Tok::Arrow, "'->' after constrained payload")?;
        } else {
            self.expect_word("as")?;
        }
        // Integer equality forces a scalar int payload; explicit local
        // const and ordinary immutable scalar capture have the same
        // checked authority. Do not admit unqualified object const here.
        if !self.eat(&Tok::At) { self.eat_word("const"); }
        let (name, binder_pos) = self.ident("a constrained payload binding name")?;
        if name == "_" {
            return Err(Diagnostic::new(binder_pos, "E_SYNTAX", "capture requires a named binding"));
        }
        if dotted { self.expect(Tok::RParen, "')' after constrained payload")?; }
        if !literals.insert((variant.clone(), key)) {
            return Err(Diagnostic::new(pos, "E_MATCH", "duplicate constrained payload pattern"));
        }
        let left = Expr { kind: ExprKind::Var(name.clone()), pos: binder_pos };
        let guard = Expr {
            kind: ExprKind::Binary(BinOp::Eq, Box::new(left), Box::new(operand)),
            pos: at,
        };
        Ok((Pattern::Adt(variant, Some(name)), Some(guard)))
    }

    fn parse_direct_pattern_arm(&mut self) -> R<Pattern> {
        let pos = self.pos();
        if matches!(self.word_at(0), Some("Some" | "None" | "Ok" | "Err")) {
            if self.word_at(0).is_some_and(|name| self.pattern_constants.contains_key(name)) {
                return Err(Diagnostic::new(pos, "E_PATTERN_NAME",
                    "ambiguous stored Pattern and ADT constructor name"));
            }
            return self.parse_pattern();
        }
        if self.is_word("_") {
            self.advance();
            return Ok(Pattern::Wild);
        }
        if matches!(self.peek(), Tok::Ident(name) if self.pattern_constants.contains_key(name)) {
            if *self.peek_at(1) != Tok::LBracket {
                return self.pattern_ref(false);
            }
            let name_index = self.i;
            let (name, _) = self.ident("compile-time Pattern array name")?;
            self.expect(Tok::LBracket, "'[' in Pattern index")?;
            let index_pos = self.pos();
            let index = match self.peek() {
                Tok::Int(Some(n)) => usize::try_from(*n).map_err(|_| {
                    Diagnostic::new(index_pos, "E_PATTERN_INDEX", "Pattern index exceeds host index range")
                })?,
                _ => return Err(Diagnostic::new(index_pos, "E_PATTERN_INDEX",
                    "Pattern index must be a nonnegative integer literal")),
            };
            self.advance();
            self.expect(Tok::RBracket, "']' after Pattern index")?;
            let pattern = self.pattern_array_elements.get(&name)
                .ok_or_else(|| Diagnostic::new(pos, "E_PATTERN_TYPE", "index requires Pattern[]"))?
                .get(index).cloned()
                .ok_or_else(|| Diagnostic::new(index_pos, "E_PATTERN_INDEX", "Pattern index out of bounds"))?;
            self.pattern_name_uses.insert(name_index);
            return Ok(pattern);
        }
        Err(Diagnostic::new(pos, "E_SYNTAX",
            "expected 'on', 'in', 'is', '_' or a closed compile-time Pattern reference"))
    }

    fn pattern_ref(&mut self, array: bool) -> R<Pattern> {
        let pos = self.pos();
        let (name, _) = self.ident("compile-time pattern name")?;
        let (actual, pattern) = self.pattern_constants.get(&name).ok_or_else(||
            Diagnostic::new(pos, "E_PATTERN_NAME", "unknown or forward/cyclic Pattern reference"))?;
        if *actual != array {
            return Err(Diagnostic::new(pos, "E_PATTERN_TYPE", "Pattern and Pattern[] are distinct"));
        }
        self.pattern_name_uses.insert(self.i - 1);
        Ok(pattern.clone())
    }

    fn combine_patterns(parts: Vec<Pattern>, pos: Pos) -> R<Pattern> {
        let mut ints = Vec::new();
        let mut bools = Vec::new();
        let mut types = Vec::new();
        for part in parts {
            let (iv, bv, tv) = match part {
                Pattern::Int(v) => (vec![v], vec![], vec![]),
                Pattern::InInts(v) => (v, vec![], vec![]),
                Pattern::Bool(v) => (vec![], vec![v], vec![]),
                Pattern::StaticTypes(v) => (vec![], vec![], v),
                Pattern::ConstSet { ints, bools, types } => (ints, bools, types),
                _ => return Err(unsupported(pos, "stored binding or non-scalar pattern")),
            };
            for v in iv {
                if ints.contains(&v) { return Err(Diagnostic::new(pos, "E_MATCH", "duplicate pattern literal")); }
                ints.push(v);
            }
            for v in bv {
                if bools.contains(&v) { return Err(Diagnostic::new(pos, "E_MATCH", "duplicate boolean pattern")); }
                bools.push(v);
            }
            for v in tv {
                if types.contains(&v) { return Err(Diagnostic::new(pos, "E_MATCH", "duplicate canonical pattern type")); }
                types.push(v);
            }
            if ints.len() + bools.len() + types.len() > 64 {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "expanded Pattern set exceeds 64 alternatives"));
            }
        }
        if ints.is_empty() && bools.is_empty() && types.is_empty() {
            return Err(Diagnostic::new(pos, "E_MATCH", "empty Pattern set"));
        }
        Ok(Pattern::ConstSet { ints, bools, types })
    }

    fn parse_pattern_array(&mut self, depth: u32) -> R<Pattern> {
        let pos = self.pos();
        let parts = self.parse_pattern_array_elements(depth)?;
        Self::combine_patterns(parts, pos)
    }

    fn parse_pattern_array_elements(&mut self, depth: u32) -> R<Vec<Pattern>> {
        let pos = self.pos();
        if depth >= 32 { return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "nested Pattern limit")); }
        self.expect(Tok::LBracket, "'[' in Pattern array")?;
        let mut parts = Vec::new();
        loop {
            if parts.len() >= 64 {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "Pattern array limit"));
            }
            parts.push(self.parse_pattern_descriptor(depth + 1)?);
            if self.eat(&Tok::RBracket) { break; }
            self.expect(Tok::Comma, "comma between patterns")?;
            if self.eat(&Tok::RBracket) { break; }
        }
        Ok(parts)
    }
    // Closed matcher equality union is a compile-time descriptor, not a closure allocation.
    fn parse_closed_matcher_pattern(&mut self, pos: Pos) -> R<Pattern> {
        self.expect(Tok::Pipe, "'|' before matcher parameter")?;
        let (name, _) = self.ident("a matcher parameter")?;
        if name == "_" || self.pattern_constants.contains_key(&name) || self.pattern_type_aliases.contains_key(&name) {
            return Err(Diagnostic::new(pos, "E_PATTERN_NAME", "reserved or shadowed matcher parameter"));
        }
        self.expect(Tok::Pipe, "'|' after matcher parameter")?;
        self.expect(Tok::Arrow, "'->' before matcher predicate")?;
        let mut parts = Vec::new();
        loop {
            if parts.len() >= 64 { return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "matcher alternatives exceed 64")); }
            let (subject, at) = self.ident("matcher subject")?;
            if subject != name { return Err(Diagnostic::new(at, "E_PATTERN_NAME", "matcher must compare its own subject")); }
            if !self.eat_word("eq") && !self.eat(&Tok::EqEq) {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "matcher requires exact integer equality"));
            }
            let neg = self.eat(&Tok::Minus);
            let value = match self.peek() {
                Tok::Int(Some(v)) => if neg { -(*v as i64) } else { *v as i64 },
                Tok::Int(None) if neg => i64::MIN,
                _ => return Err(Diagnostic::new(self.pos(), "E_PATTERN_TYPE", "matcher requires signed i64 literal")),
            };
            self.advance();
            parts.push(Pattern::Int(value));
            if !(*self.peek() == Tok::Pipe && *self.peek_at(1) == Tok::Pipe) { break; }
            let left = self.toks[self.i].pos;
            let right = self.toks[self.i + 1].pos;
            if left.line != right.line || left.col.checked_add(1) != Some(right.col) {
                return Err(Diagnostic::new(left, "E_SYNTAX", "matcher requires contiguous ||"));
            }
            self.advance(); self.advance();
        }
        Self::combine_patterns(parts, pos)
    }

    fn parse_pattern_descriptor(&mut self, depth: u32) -> R<Pattern> {
        let pos = self.pos();
        if depth >= 32 { return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "nested Pattern limit")); }
        if self.eat_word("on") {
            if self.is_word("true") || self.is_word("false") {
                let b = self.is_word("true"); self.advance(); return Ok(Pattern::Bool(b));
            }
            if matches!(self.peek(), Tok::Ident(_)) { return self.pattern_ref(false); }
            let neg = self.eat(&Tok::Minus);
            let n = match self.peek() {
                Tok::Int(Some(v)) => if neg { -(*v as i64) } else { *v as i64 },
                Tok::Int(None) if neg => i64::MIN,
                _ => return Err(unsupported(pos, "stored pattern literal must be int or bool")),
            };
            self.advance(); return Ok(Pattern::Int(n));
        }
        if self.eat_word("match") { return self.parse_closed_matcher_pattern(pos); }
        if self.is_word("is") { return self.parse_static_type_pattern(); }
        if self.eat_word("in") {
            if *self.peek() == Tok::LBracket &&
                (matches!(self.word_at(1), Some("on" | "is" | "in")) ||
                 self.word_at(1).is_some_and(|name| self.pattern_constants.contains_key(name))) {
                return self.parse_pattern_array(depth + 1);
            }
            return self.parse_int_membership();
        }
        self.pattern_ref(false)
    }

    fn parse_pattern_constant(&mut self) -> R<()> {
        let pos = self.pos();
        self.expect_word("const")?;
        self.expect_word("Pattern")?;
        let array = self.eat(&Tok::LBracket);
        if array { self.expect(Tok::RBracket, "']' in Pattern[]")?; }
        let name_index = self.i;
        let (name, _) = self.ident("compile-time pattern name")?;
        if matches!(name.as_str(), "Pattern" | "Int" | "int" | "bool" | "boolean" | "float" | "f64" | "String" | "string") ||
            self.pattern_constants.contains_key(&name) || self.pattern_type_aliases.contains_key(&name) || self.named_pattern_enums.contains_key(&name) {
            return Err(Diagnostic::new(pos, "E_PATTERN_NAME", "duplicate or reserved Pattern name"));
        }
        if self.pattern_constants.len() >= 128 {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many Pattern declarations"));
        }
        self.expect(Tok::Assign, "'=' in Pattern declaration")?;
        let (pattern, elements) = if array {
            let elements = self.parse_pattern_array_elements(0)?;
            let combined = Self::combine_patterns(elements.clone(), pos)?;
            (combined, Some(elements))
        } else {
            (self.parse_pattern_descriptor(0)?, None)
        };
        self.expect(Tok::Semi, "';' after Pattern declaration")?;
        self.pattern_name_uses.insert(name_index);
        if let Some(elements) = elements {
            self.pattern_array_elements.insert(name.clone(), elements);
        }
        self.pattern_constants.insert(name, (array, pattern));
        Ok(())
    }

    /// First membership slice: a bounded, nonempty literal int list.
    /// No dynamic collection expression or implicit runtime array allocation.
    fn parse_int_membership(&mut self) -> R<Pattern> {
        let pos = self.pos();
        if matches!(self.peek(), Tok::Ident(name) if self.pattern_constants.contains_key(name)) {
            return self.pattern_ref(true);
        }
        if *self.peek() == Tok::LBracket &&
            (matches!(self.word_at(1), Some("on" | "is" | "in")) ||
             self.word_at(1).is_some_and(|name| self.pattern_constants.contains_key(name))) {
            return self.parse_pattern_array(0);
        }
        if !self.eat(&Tok::LBracket) {
            return Err(unsupported(pos, "runtime collection membership arms"));
        }
        if self.eat(&Tok::RBracket) {
            return Err(Diagnostic::new(pos, "E_MATCH", "empty membership arm cannot match any value"));
        }
        let mut values = Vec::new();
        loop {
            if values.len() == 64 {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "membership arm exceeds 64 literal values"));
            }
            let at = self.pos();
            let negative = self.eat(&Tok::Minus);
            let value = match self.peek().clone() {
                Tok::Int(Some(v)) => if negative { -(v as i64) } else { v as i64 },
                Tok::Int(None) if negative => i64::MIN,
                Tok::Int(None) => return Err(Diagnostic::new(at, "E_INTEGER_RANGE", "integer literal out of range")),
                _ => return Err(unsupported(at, "nonliteral or noninteger membership element")),
            };
            self.advance();
            if values.contains(&value) {
                return Err(Diagnostic::new(at, "E_MATCH", "duplicate integer membership element"));
            }
            values.push(value);
            if self.eat(&Tok::RBracket) { break; }
            self.expect(Tok::Comma, "comma between membership values")?;
            if self.eat(&Tok::RBracket) { break; }
        }
        Ok(Pattern::InInts(values))
    }

    /// Static scalar type disjunction. The ordinary checker verifies the
    /// subject type and every reachable body before emitting any guest.
    fn parse_pattern_type_atom(&mut self) -> R<Vec<Type>> {
        let pos = self.pos();
        let spelling = match self.peek() {
            Tok::Ident(w) => w.clone(),
            _ => return Err(Diagnostic::new(pos, "E_SYNTAX", "expected a scalar pattern type")),
        };
        if let Some(types) = self.pattern_type_aliases.get(&spelling).cloned() {
            self.pattern_alias_uses.insert(self.i);
            self.advance();
            return Ok(types);
        }
        let ty = match spelling.as_str() {
            "int" | "Int" => Type::Int,
            "bool" | "boolean" => Type::Bool,
            "float" | "f64" => Type::Float,
            "string" | "String" => Type::Str,
            _ => return Err(unsupported(pos, "unknown, forward/cyclic or non-scalar pattern type")),
        };
        self.pattern_type_spellings.insert(spelling, pos);
        self.advance();
        Ok(vec![ty])
    }

    fn append_pattern_types(target: &mut Vec<Type>, alternatives: Vec<Type>, pos: Pos) -> R<()> {
        for ty in alternatives {
            if target.contains(&ty) {
                return Err(Diagnostic::new(pos, "E_MATCH", "duplicate canonical type in pattern type set"));
            }
            if target.len() >= 64 {
                return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "pattern type expansion limit"));
            }
            target.push(ty);
        }
        Ok(())
    }

    fn parse_pattern_type_alias(&mut self) -> R<()> {
        let pos = self.pos();
        self.expect_word("type")?;
        let name_index = self.i;
        let (name, _) = self.ident("scalar pattern type alias")?;
        if matches!(name.as_str(), "Pattern" | "Int" | "int" | "bool" | "boolean" | "float" | "f64" | "String" | "string")
            || self.pattern_constants.contains_key(&name) || self.pattern_type_aliases.contains_key(&name) || self.named_pattern_enums.contains_key(&name) {
            return Err(Diagnostic::new(pos, "E_PATTERN_NAME", "duplicate or reserved scalar pattern type alias"));
        }
        if self.callable_aliases.contains_key(&name) {
            return Err(Diagnostic::new(pos, "E_DUPLICATE", "duplicate callable alias"));
        }
        if self.pattern_type_aliases.len() >= 128 {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "scalar pattern alias declaration limit"));
        }
        self.expect(Tok::Assign, "'=' in scalar pattern type alias")?;
        let mut types = Vec::new();
        loop {
            let next = self.parse_pattern_type_atom()?;
            Self::append_pattern_types(&mut types, next, pos)?;
            if !self.eat(&Tok::Pipe) { break; }
        }
        self.expect(Tok::Semi, "';' after scalar pattern type alias")?;
        self.pattern_alias_uses.insert(name_index);
        self.pattern_type_aliases.insert(name, types);
        Ok(())
    }

    fn parse_static_type_pattern(&mut self) -> R<Pattern> {
        let pos = self.pos();
        self.expect_word("is")?;
        let plural = self.eat_word("in");
        if plural && *self.peek() != Tok::LBracket {
            let pattern = self.pattern_ref(true)?;
            return match pattern {
                Pattern::ConstSet { ints, bools, types } if ints.is_empty() && bools.is_empty() =>
                    Ok(Pattern::StaticTypes(types)),
                _ => Err(Diagnostic::new(pos, "E_PATTERN_TYPE", "is in requires type-test-only Pattern[]")),
            };
        }
        if plural { self.expect(Tok::LBracket, "'[' in type list")?; }
        let mut types = Vec::new();
        loop {
            if *self.peek() == Tok::RBracket {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "type list must contain a type"));
            }
            let alternatives = self.parse_pattern_type_atom()?;
            Self::append_pattern_types(&mut types, alternatives, pos)?;
            if !plural || self.eat(&Tok::RBracket) { break; }
            self.expect(Tok::Comma, "comma between type alternatives")?;
        }
        if self.is_word("as") {
            return Err(unsupported(pos, "static type-list binding requires dedicated narrowing"));
        }
        Ok(Pattern::StaticTypes(types))
    }

    /// Java Parser.parsePattern, restricted to the forms this compiler lowers.
    fn parse_pattern(&mut self) -> R<Pattern> {
        let pos = self.pos();
        if matches!(self.peek(), Tok::Ident(name) if self.pattern_constants.contains_key(name)) {
            return self.pattern_ref(false);
        }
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
                    if *self.peek() == Tok::LParen && !self.at_grouped_result_clause() {
                        return Err(Diagnostic::new(self.pos(), "E_ARITY",
                            "None is a zero-payload variant; write 'on None'"));
                    }
                    Ok(Pattern::Adt(w, None))
                }
                "Some" | "Ok" | "Err" => {
                    self.advance();
                    // Binding-free variant identity tests never project payloads.
                    if matches!(self.peek(), Tok::Arrow | Tok::LBrace) || self.word_at(0) == Some("when") {
                        return Ok(Pattern::Adt(w, None));
                    }
                    if self.eat(&Tok::Dot) {
                        self.expect(Tok::LParen, "'(' after structural pattern dot")?;
                        let bind = if self.eat_word("_") { None } else {
                            self.expect(Tok::Arrow, "'->' for explicit payload capture")?;
                            Some(self.ident("a payload binding name")?.0)
                        };
                        self.expect(Tok::RParen, "')' after payload binding")?;
                        return Ok(Pattern::Adt(w, bind));
                    }
                    if self.eat_word("as") {
                        return Ok(Pattern::Adt(w, Some(self.ident("a payload binding name")?.0)));
                    }
                    self.expect(Tok::LParen, "'(' after payload variant")?;
                    // Discard patterns are distinct from value constructors.
                    let bind = if self.eat(&Tok::RParen) {
                        None
                    } else if self.eat_word("_") {
                        self.expect(Tok::RParen, "')' after ignored payload")?;
                        None
                    } else {
                        let (name, _) = self.ident("a payload binding or '_'")?;
                        self.expect(Tok::RParen, "')' after payload binding")?;
                        Some(name)
                    };
                    Ok(Pattern::Adt(w, bind))
                },
                "_" => {
                    self.advance();
                    Ok(Pattern::Wild)
                }
                "is" => self.parse_static_type_pattern(),
                "structural" => Err(unsupported(pos, "structural type patterns")),
                _ => {
                    self.advance();
                    if *self.peek() == Tok::Lt && self.generic_enums.contains(&w) {
                        let id = self.enum_type_args(&w, pos)?;
                        self.expect(Tok::Dot, "'.' and a variant after the type arguments of an enum")?;
                        let (variant, _) = self.ident("an enum variant")?;
                        return self.variant_pattern(Some(format!("{w}#{id}")), variant);
                    }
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
                        return self.variant_pattern(Some(w), variant);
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
                        return self.variant_pattern(None, w);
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

    /// `new Array<int>()`, after the word `Array`.
    fn parse_new_array(&mut self, class_pos: Pos, pos: Pos) -> R<Expr> {
        let (array, next) = crate::collection_layout_type::parse(&self.toks, self.i - 1)?;
        self.i = next;
        let plain = array.layout == crate::collection_layout_plan::Storage::Aos;
        let Some((class, bit)) = crate::scalar_array::class_of(&array.element).filter(|_| plain) else {
            return Err(Diagnostic::new(class_pos, "E_UNSUPPORTED", format!(
                "'new Array<{}>' is not supported yet; elements can be int, float, bool or string", array.element)));
        };
        if *self.peek() != Tok::LParen { return Err(self.expected("'(' after the array type")); }
        let args = self.parse_args()?;
        if let Some(arg) = args.first() {
            return Err(Diagnostic::new(arg.pos, "E_ARITY", "a new array is empty and takes no arguments; use add, or a literal such as [1, 2]"));
        }
        self.scalar_arrays |= bit;
        Ok(Expr { kind: ExprKind::New(class.into(), args), pos })
    }

    /// The element loops of spec chapter 27 that start with a binding:
    /// `for x of a`, `for (let x in a)`, `for (int x : a)`, `for (val x: int of a)`.
    /// Returns `None`, with nothing read, for a counting loop.
    fn parse_for_each(&mut self, paren: bool, pos: Pos) -> R<Option<Stmt>> {
        let start = self.i;
        let word = self.word_at(0).unwrap_or_default().to_owned();
        let kind = match word.as_str() {
            "let" => Some(BindKind::Let),
            "val" => Some(BindKind::Val),
            "const" => Some(BindKind::Const),
            _ => None,
        };
        if kind.is_some() { self.advance(); }
        let at = self.pos();
        let mut ty = None;
        if self.is_type_word(0) && (matches!(self.peek_at(1), Tok::Ident(n) if n != "in" && n != "of") || *self.peek_at(1) == Tok::Lt) {
            match self.parse_type() {
                Ok(t) => ty = Some(t),
                Err(_) => { self.i = start; return Ok(None); }
            }
        }
        let Tok::Ident(name) = self.peek().clone() else { self.i = start; return Ok(None) };
        self.advance();
        if kind.is_some() && ty.is_none() && *self.peek() == Tok::Colon {
            self.advance();
            match self.parse_type() {
                Ok(t) => ty = Some(t),
                Err(_) => { self.i = start; return Ok(None); }
            }
        }
        let colon = *self.peek() == Tok::Colon && ty.is_some() && paren;
        if !(colon || matches!(self.word_at(0), Some("in" | "of"))) { self.i = start; return Ok(None); }
        self.advance();
        if kind == Some(BindKind::Const) {
            return Err(Diagnostic::new(at, "E_CONST", "const cannot bind the elements of a loop; write val or no word"));
        }
        if is_reserved(&name) {
            return Err(Diagnostic::new(at, "E_RESERVED", format!("'{name}' is a reserved word")));
        }
        let source = self.parse_expr()?;
        if paren { self.expect(Tok::RParen, "')'")?; }
        let mut body = self.parse_loop_body()?;
        if kind.is_none() && ty.is_none() { return Ok(Some(Stmt::ForIn { name, source, body, pos })); }
        // Source cannot spell this name. The declared binding takes its value.
        let element = format!("\0each_{name}");
        body.insert(0, Stmt::Bind {
            kind: kind.unwrap_or(BindKind::Val), name, ty,
            init: Expr { kind: ExprKind::Var(element.clone()), pos: at }, pos: at,
        });
        Ok(Some(Stmt::ForIn { name: element, source, body, pos }))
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
        if let Some(each) = self.parse_for_each(paren, pos)? { return Ok(each); }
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
        } else if self.is_word("set") && matches!(self.peek_at(1), Tok::Ident(_))
            && *self.peek_at(2) == Tok::LeftArrow {
            // `set i <- i + 1` in the step writes as it does in a statement.
            let upos = self.pos();
            self.advance();
            Some(Box::new(self.parse_set_arrow(upos)?))
        } else if self.explicit_scalar_set_at(0) {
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

    // Root-only invocation: commas cannot escape into conventional
    // argument lists. The old callable-value .call marker retains its
    // checked resolution; literal-led direct calls use ordinary Call ASTs.
    fn parse_bare_root(&mut self, grouped: bool) -> R<Expr> {
        let pos = self.pos();
        if self.erlang_body && !grouped {
            return self.parse_expr();
        }
        if self.is_word("new") && self.word_at(1).is_some() && self.named_tail(1) {
            self.advance();
            // named_line consumes the head itself. Keep the cursor on the class.
            let owner = self.word_at(0).filter(|n| !is_reserved(n))
                .ok_or_else(|| self.expected("a class name after 'new'"))?.to_owned();
            let args = self.named_line(grouped)?;
            return Ok(Expr { kind: ExprKind::New(owner, args), pos });
        }
        let receiver = match self.peek() {
            Tok::Ident(name) if bare_receiver(name, *self.peek_at(1) == Tok::Dot) => name.clone(),
            _ => return self.parse_expr(),
        };
        if let Some(e) = self.virtual_root(&receiver, grouped)? {
            return Ok(e);
        }
        if *self.peek_at(1) == Tok::ColonColon && self.word_at(2) == Some("new")
            && (self.named_tail(2) || *self.peek_at(3) == Tok::LParen) {
            self.advance();
            self.advance();
            let args = if *self.peek_at(1) == Tok::LParen {
                self.advance();
                self.parse_args()?
            } else {
                self.named_line(grouped)?
            };
            return Ok(Expr { kind: ExprKind::New(receiver, args), pos });
        }
        if *self.peek_at(1) == Tok::Dot && self.word_at(2).is_some_and(|n| !is_reserved(n))
            && self.named_tail(2) {
            let kind = if receiver == "self" { self.self_value() } else { ExprKind::Var(receiver) };
            self.advance();
            self.advance();
            let member = self.word_at(0).unwrap().to_owned();
            let args = self.named_line(grouped)?;
            return Ok(Expr { kind: ExprKind::MethodCall(Box::new(Expr { kind, pos }), member, args), pos });
        }
        if self.named_tail(0) {
            let args = self.named_line(grouped)?;
            return Ok(Expr { kind: ExprKind::Call(receiver, args), pos });
        }
        let callable_value = *self.peek_at(1) == Tok::Dot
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
            self.refuse_mut_argument()?;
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
        let mut marker = if signed {
            // The tuple pass needs the ambiguity marker even for multiple arguments.
            "$atto_bare_call".to_owned()
        } else if callable_value {
            match &self.toks[root + 2].tok {
                Tok::Ident(name) => name.clone(), _ => unreachable!("checked member"),
            }
        } else { String::new() };
        if signed && args.len() == 1 {
            if let Some(ordinary) = self.signed_member_alternative(root, self.i, None) {
                args.insert(0, ordinary);
                marker = SIGNED_BARE_CALL.into();
            }
        }
        let kind = if callable_value {
            let kind = if receiver == "self" { self.self_value() } else { ExprKind::Var(receiver) };
            ExprKind::MethodCall(Box::new(Expr { kind, pos }), marker, args)
        } else {
            ExprKind::Call(receiver, args)
        };
        Ok(Expr { kind, pos })
    }

    // Reuse the ordinary expression parser, not a hand-reassociated tree:
    // parentheses, unary precedence and infix precedence are distinct. The
    // Bounded alternative work permits nested signed groups without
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
        p.own_pair = self.own_pair;
        p.depth = self.depth;
        p.height = self.height;
        p.ascription_colon = self.ascription_colon;
        p.lambda_nesting = self.lambda_nesting;
        p.type_names = self.type_names.clone();
        p.array_types = self.array_types.clone();
        p.in_generator = self.in_generator;
        p.in_suspending = self.in_suspending;
        p.erlang_body = self.erlang_body;
        p.state_method = self.state_method;
        p.state_effects = self.state_effects;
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
        self.scalar_arrays |= p.scalar_arrays;
        self.pairs |= p.pairs;
        self.has_array_literal |= p.has_array_literal;
        result
    }

    pub fn parse_expr(&mut self) -> R<Expr> {
        self.parse_expr_with_result_boundary(false)
    }

    // A lambda's outer expression stops before its `as <T>` result clause.
    // Nested expressions still parse normally, so parentheses keep their scope.
    fn parse_expr_with_result_boundary(&mut self, result_boundary: bool) -> R<Expr> {
        self.parse_bounded_expr(result_boundary, false)
    }

    /// `:=`, written without a space, `n` tokens ahead.
    fn pair_separator(&self, n: usize) -> bool {
        crate::pair_value::separator(&self.toks, self.i + n)
    }

    /// The rest of `key := value`, from the separator. The key is a name or a
    /// string as written, never a variable that is read. One pair per `:=`.
    fn parse_pair_value(&mut self, key: Expr, result_boundary: bool, stop_pipe: bool) -> R<Expr> {
        let pos = key.pos;
        self.advance();
        self.advance();
        let chained = |p: &Self, n| p.pair_separator(n).then(|| Diagnostic::new(p.pos(), "E_PAIR_CHAIN",
            "':=' makes one pair; put the inner pair in parentheses"));
        if let Some(error) = chained(self, 1) { return Err(error); }
        let value = self.parse_bounded_expr(result_boundary, stop_pipe)?;
        if let Some(error) = chained(self, 0) { return Err(error); }
        if *self.peek() == Tok::FatArrow {
            return Err(Diagnostic::new(self.pos(), "E_PAIR_CHAIN", "':=' and '=>' cannot be mixed without parentheses"));
        }
        self.pairs |= crate::pair_value::bits_of(&value);
        Ok(Expr { kind: ExprKind::New(crate::pair_value::ANY.into(), vec![key, value]), pos })
    }

    /// `<V>` or `<string, V>` after the word Pair.
    fn parse_pair_type(&mut self) -> R<&'static str> {
        self.expect(Tok::Lt, "'<' after Pair")?;
        let pos = self.pos();
        let mut value = self.parse_type()?;
        if self.eat(&Tok::Comma) {
            if value != Type::Str {
                return Err(Diagnostic::new(pos, "E_TYPE", "the key of a Pair is always a string; Entry<K, V> has any key"));
            }
            value = self.parse_type()?;
        }
        self.expect(Tok::Gt, "'>' after the value type of Pair")?;
        self.pairs |= crate::pair_value::bit(value);
        crate::pair_value::class_for(value).ok_or_else(|| Diagnostic::new(pos, "E_UNSUPPORTED_TYPE",
            "the value of a Pair can be int, float, bool or string in this compiler"))
    }

    // Only the outer argument of an unparenthesized virtual call stops
    // before |>. Nested expressions still own their internal pipelines.
    fn parse_bounded_expr(&mut self, result_boundary: bool, stop_pipe: bool) -> R<Expr> {
        self.enter()?;
        let saved = self.cond;
        self.cond = 0;
        let r = (|| -> R<Expr> {
            let key = match self.peek() {
                Tok::Str(s) => Some(s.clone()),
                Tok::Ident(s) if !is_reserved(s) => Some(s.clone()),
                _ => None,
            };
            if let Some(key) = key.filter(|_| self.pair_separator(1)) {
                let key = Expr { kind: ExprKind::Str(key), pos: self.pos() };
                self.advance();
                return self.parse_pair_value(key, result_boundary, stop_pipe);
            }
            let mut expr = self.parse_ternary_until_pipe(stop_pipe)?;
            let mut links = 0u32;
            loop {
                let pos = self.pos();
                let angle_ascription = self.is_word("as") && *self.peek_at(1) == Tok::Lt;
                if result_boundary && angle_ascription { break; }
                let is_cast = if self.eat_word("as") {
                    !angle_ascription
                } else if self.ascription_colon && self.eat(&Tok::Colon) {
                    false
                } else {
                    break;
                };
                if angle_ascription { self.expect(Tok::Lt, "'<' before ascription type")?; }
                let want = self.parse_type()?;
                if angle_ascription { self.expect(Tok::Gt, "'>' after ascription type")?; }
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
        let params = self.parse_params(false)?;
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
                self.parse_return_match(pos, true)?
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
            let named_operation = e.integer_operation().is_some() && param != "Integer" && name != "Integer";
            match &mut e.kind {
                ExprKind::Int(_) => Ok(()),
                ExprKind::MethodCall(_, _, args) if named_operation => args.iter_mut()
                    .try_for_each(|arg| closed(arg, param, name, hidden, depth + 1)),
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

    fn parse_forward_pipeline(&mut self, mut c: Expr) -> R<(Expr, u32)> {
        // Functional pipeline: value |> f |> g(extra) lowers to g(f(value), extra).
        // Only ordinary named functions are admitted: no computed callees,
        // receiver calls or actor piping. This preserves argument evaluation
        // order and leaves arity/type checking to the existing call checker.
        let mut links = 0;
        while *self.peek() == Tok::PipeGt {
            let pos = self.pos();
            self.advance();
            // A pipeline stage has no authority to register cleanup in its
            // containing function. Only the prefix statement owns that scope.
            if matches!(self.word_at(0), Some("defer" | "recover")) {
                return Err(Diagnostic::new(pos, "E_SYNTAX",
                    "defer/recover registration must start with the keyword before the pipeline"));
            }
            if self.eat_word("await") {
                if matches!(self.peek(), Tok::LParen | Tok::Lt) {
                    return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                        "pipeline await takes only the left-hand value"));
                }
                // Preserve the effect for both ready and pending operands.
                if !self.in_suspending {
                    return Err(Diagnostic::new(pos, "E_SUSPEND",
                        "pipeline await requires a susp/suspends callable"));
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
        Ok((c, links))
    }

    fn parse_ternary(&mut self) -> R<Expr> {
        self.parse_ternary_until_pipe(false)
    }

    fn parse_ternary_until_pipe(&mut self, stop_pipe: bool) -> R<Expr> {
        let base = self.parse_logical_or()?;
        if stop_pipe && *self.peek() == Tok::PipeGt {
            return Ok(base);
        }
        let (mut c, links) = self.parse_forward_pipeline(base)?;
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
            Tok::Pipe if self.delimited_match_end != Some(self.i) => {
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
                let a = if *self.peek() == Tok::LBrace {
                    self.parse_single_result_ternary_block()
                } else {
                    self.parse_expr()
                };
                self.ascription_colon = old;
                let a = a?;
                self.expect(Tok::Colon, "':'")?;
                self.enter()?;
                let b = if *self.peek() == Tok::LBrace {
                    self.parse_single_result_ternary_block()
                } else {
                    self.parse_ternary()
                };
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

    // Direct braces commit to an executable arm, not a record literal.
    // A single explicit result needs no new scope or synthesized closure.
    // Multi-statement arms require checked lexical cleanup lowering.
    fn parse_single_result_ternary_block(&mut self) -> R<Expr> {
        self.expect(Tok::LBrace, "'{'")?;
        if !self.eat_word("return") && !self.eat(&Tok::Caret) {
            return Err(Diagnostic::new(self.pos(), "E_VALUE_ARM",
                "ternary block requires explicit return or ^; statement prefixes are not lowered"));
        }
        let old = self.ascription_colon;
        self.ascription_colon = true;
        let value = self.parse_expr();
        self.ascription_colon = old;
        let value = value?;
        self.eat(&Tok::Semi);
        if !self.eat(&Tok::RBrace) {
            return Err(Diagnostic::new(self.pos(), "E_VALUE_ARM",
                "single-result ternary block requires closing '}'"));
        }
        Ok(value)
    }

    /// Short-circuit logical operators (including 'and'/'or') are distinct from comma/pipe condition
    /// operators, which are eagerly evaluated. The lexer deliberately keeps
    /// paired pipes as two tokens: initial || still starts a zero-arg lambda.
    /// In infix position only, a pair is logical OR.
    fn parse_logical_or(&mut self) -> R<Expr> {
        let mut left = self.parse_logical_and()?;
        let mut links = 0;
        while self.delimited_match_end != Some(self.i)
            && ((*self.peek() == Tok::Pipe && *self.peek_at(1) == Tok::Pipe) || self.is_word("or")) {
            let pos = self.pos();
            let word_op = self.is_word("or");
            if !word_op && !self.joined_at(0) {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                    "logical OR requires adjacent ||"));
            }
            self.advance();
            if !word_op { self.advance(); }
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
        while (*self.peek() == Tok::Amp && *self.peek_at(1) == Tok::Amp)
            || self.is_word("and") {
            let pos = self.pos();
            let word_op = self.is_word("and");
            if !word_op && !self.joined_at(0) {
                return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                    "logical AND requires adjacent &&"));
            }
            self.advance();
            if !word_op { self.advance(); }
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
        while self.cond == 0
            && self.delimited_match_end != Some(self.i)
            && *self.peek() == Tok::Pipe
            && *self.peek_at(1) != Tok::Pipe
        {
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
        // `^^` (int or bool, by type) and `xor` (bool) share one precedence, so
        // the parse never depends on operand types.
        while *self.peek() == Tok::Caret || self.is_word("xor") {
            let pos = self.pos();
            let op = if self.is_word("xor") {
                BinOp::Xor
            } else {
                if *self.peek_at(1) != Tok::Caret || !self.joined_at(0) {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                        "single infix caret is invalid; use adjacent ^^ for XOR"));
                }
                self.advance();
                BinOp::BitXor
            };
            self.advance();
            self.grow(1)?;
            links += 1;
            let right = self.parse_bitwise_and()?;
            left = Expr { kind: ExprKind::Binary(op, Box::new(left), Box::new(right)), pos };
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
                Tok::Ident(s) if s == "is" && self.word_at(1) == Some("omitted") => {
                    if !matches!(&left.kind, ExprKind::Var(_)) {
                        return Err(Diagnostic::new(pos, "E_OMISSION_PROVENANCE", "is omitted requires a formal binding"));
                    }
                    self.advance();
                    self.advance();
                    self.grow(1)?;
                    links += 1;
                    left = Expr { kind: ExprKind::Call("\0is_omitted".into(), vec![left]), pos };
                    continue;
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
            if self.directional_binding_follows() { break; }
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

    fn double_angle(&self, kind: &Tok) -> bool {
        self.peek() == kind && self.peek_at(1) == kind
            && self.joined_at(0) && !self.triple_at(0, kind)
    }

    fn directional_binding_follows(&self) -> bool {
        self.double_angle(&Tok::Gt)
            && matches!(self.word_at(2), Some("val" | "let" | "const"))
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

    /// The operator of `+=`, `-=`, `*=` or `/=`, and how many tokens it takes.
    fn compound_assignment(&self) -> Option<(BinOp, usize)> {
        let op = match self.peek() {
            Tok::PlusAssign => return Some((BinOp::Add, 1)),
            Tok::Minus => BinOp::Sub,
            Tok::Star => BinOp::Mul,
            Tok::Slash => BinOp::Div,
            _ => return None,
        };
        (*self.peek_at(1) == Tok::Assign && self.joined_at(0)).then_some((op, 2))
    }

    fn parse_additive(&mut self) -> R<Expr> {
        let mut links = 0;
        let mut left = self.parse_multiplicative()?;
        loop {
            let pos = self.pos();
            let op = match self.peek() {
                Tok::Plus => BinOp::Add,
                // `self.x -= n` ends the target here.
                Tok::Minus if self.compound_assignment().is_none() => BinOp::Sub,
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
                Tok::Star if self.compound_assignment().is_none() => BinOp::Mul,
                Tok::Slash if self.compound_assignment().is_none() => BinOp::Div,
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
            Tok::Bang | Tok::UnicodeNot => UnOp::Not,
            Tok::Ident(word) if word == "not" => UnOp::Not,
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
                    return Ok(value.at(pos));
                }
                return Ok(Expr { kind: ExprKind::Ascribe(Box::new(value), ty, false), pos });
            }
            // A ready operand does not erase the static suspension effect.
            // Keep the Await AST until checked lowering; reject unmarked contexts.
            Tok::Ident(s) if s == "await" => {
                if !self.in_suspending {
                    return Err(Diagnostic::new(pos, "E_SUSPEND",
                        "await requires a susp/suspends callable"));
                }
                self.advance();
                let operand = self.parse_unary()?;
                return Ok(Expr { kind: ExprKind::Await(Box::new(operand)), pos });
            },
            Tok::Ident(s) if s == "task" && self.word_at(1) == Some("with")
                && *self.peek_at(2) == Tok::LBrace && *self.peek_at(3) == Tok::RBrace => {
                // Exactly empty options: no request, no expression or new authority.
                for _ in 0..4 { self.advance(); }
                let body = self.parse_task_body()?;
                return Ok(Expr { kind: ExprKind::Task { body, detached: false }, pos });
            }
            Tok::Ident(s) if s == "task" && self.word_at(1) == Some("with") => {
                return Err(Diagnostic::new(pos, "E_TASK_OPTIONS_UNSUPPORTED",
                    "task scheduling options require typed admission and runtime lowering"));
            }
            Tok::Ident(s) if s == "task" && *self.peek_at(1) == Tok::LBrace => {
                self.advance();
                let body = self.parse_task_body()?;
                return Ok(Expr { kind: ExprKind::Task { body, detached: false }, pos });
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
                let verb_width = s.len() as u32;
                self.advance(); // name
                let first_bang = self.advance(); // !
                // Contextual ownership verbs require contiguous punctuation,
                // including comments and newlines between verb and bang.
                if first_bang.pos.line != pos.line ||
                    first_bang.pos.col != pos.col + verb_width {
                    return Err(Diagnostic::new(pos, "E_BANG_KEYWORD_WHITESPACE",
                        "ownership verbs require an adjacent bang"));
                }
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
                    "declare lt! a in the generic parameter list and use lt=a on borrowed types"));
            }
            Tok::Ident(s) if s == "trap!" => {
                self.advance();
                let inner = self.parse_unary()?;
                return Ok(Expr { kind: ExprKind::Trap(Box::new(inner)), pos });
            }
            Tok::Ident(s) if s == "trap" => {
                self.advance();
                // trap!? must not become a bare trap of a logical-not expression.
                if *self.peek() == Tok::Bang
                    && self.pos().line == pos.line
                    && self.pos().col == pos.col + 4
                {
                    return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
                        "trap!? is not supported by the browser compiler yet; trap! turns a missing value into Err"));
                }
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

    // The legacy AST has no tuple value type. Preserve only an explicit
    // parenthesized tuple operand to apply as a compiler-owned marker;
    // ordinary grouped scalars and nominal method calls keep their grammar.
    // The checker must consume this marker before any executable lowering.
    fn immediate_apply_tuple_ahead(&self, offset: usize) -> bool {
        if *self.peek_at(offset) != Tok::LParen {
            return false;
        }
        if *self.peek_at(offset+1) == Tok::RParen {
            return true;
        }
        // Bounded lookahead prevents quadratic work on nested grouped calls.
        let mut depth = 0usize;
        for tok in self.toks.iter().skip(self.i + offset + 1).take(512) {
            match &tok.tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace if depth == 0 => return false,
                Tok::RParen | Tok::RBracket | Tok::RBrace => depth -= 1,
                Tok::Comma if depth == 0 => return true,
                Tok::Eof => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_immediate_apply_tuple(&mut self) -> R<Vec<Expr>> {
        let pos = self.pos();
        self.expect(Tok::LParen, "'(' to open the tuple")?;
        self.enter()?;
        let parsed = (|| {
            let mut elements = Vec::new();
            if !self.eat(&Tok::RParen) {
                loop {
                    if elements.len() >= MAX_PARAMS {
                        return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT",
                            "too many immediate apply tuple elements"));
                    }
                    elements.push(self.parse_expr()?);
                    if self.eat(&Tok::RParen) { break; }
                    self.expect(Tok::Comma, "',' between tuple elements")?;
                    if self.eat(&Tok::RParen) { break; }
                }
            }
            self.expect(Tok::RParen, "')' after the apply tuple")?;
            Ok(vec![Expr {
                kind: ExprKind::Call(APPLY_TUPLE_LITERAL_NAME.to_owned(), elements),
                pos,
            }])
        })();
        self.leave();
        parsed
    }

    // Bounded immediate Record profile. This is not a general Record value ABI.
    // Preserve source order and labels until the checked lexical callable is resolved.
    fn parse_immediate_apply_record(&mut self) -> R<Vec<Expr>> {
        let pos = self.pos();
        self.expect(Tok::LBrace, "'{' to open the Record")?;
        self.enter()?;
        let parsed = (|| {
            let mut fields = Vec::new();
            if !self.eat(&Tok::RBrace) {
                loop {
                    if fields.len() / 2 >= MAX_PARAMS {
                        return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT",
                            "too many immediate apply Record fields"));
                    }
                    let (label, label_pos) = self.ident("a static Record field name")?;
                    // In a closed Record field only, accept the canonical
                    // contiguous Pair spelling without changing ordinary
                    // argument labels or enabling Pair extraction in tuples.
                    let separator = self.pos();
                    if self.eat(&Tok::Colon) {
                        if *self.peek() == Tok::Assign {
                            let equals = self.pos();
                            if equals.line != separator.line || equals.col != separator.col + 1 {
                                return Err(self.expected("contiguous ':=' Record field separator"));
                            }
                            self.advance();
                        }
                    } else if !self.eat(&Tok::Assign) {
                        return Err(self.expected("':', '=' or ':=' after Record field"));
                    }
                    let value = self.parse_expr()?;
                    fields.push(Expr { kind: ExprKind::Str(label), pos: label_pos });
                    fields.push(value);
                    if self.eat(&Tok::RBrace) { break; }
                    self.expect(Tok::Comma, "',' between Record fields")?;
                    if self.eat(&Tok::RBrace) { break; }
                }
            }
            self.expect(Tok::RParen, "')' after the apply Record")?;
            Ok(vec![Expr {
                kind: ExprKind::Call(APPLY_RECORD_LITERAL_NAME.to_owned(), fields),
                pos,
            }])
        })();
        self.leave();
        parsed
    }

    /// Call arguments after `(` up to and including `)`.
    fn struct_args(&mut self) -> R<Vec<Expr>> {
        self.expect(Tok::LParen, "'('")?;
        let mut args = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                let label = if self.struct_target && matches!(self.peek(), Tok::Ident(_))
                    && matches!(self.peek_at(1), Tok::Colon | Tok::Assign) && !self.pair_separator(1) {
                    let (label, pos) = self.ident("an argument label")?;
                    self.advance();
                    Some((label, pos))
                } else { None };
                if label.is_none() && matches!(self.peek(), Tok::Ident(_)) && *self.peek_at(1) == Tok::Colon && !self.pair_separator(1) {
                    return Err(unsupported(self.pos(), "named arguments"));
                }
                if *self.peek() == Tok::Dot {
                    return Err(unsupported(self.pos(), "spread arguments"));
                }
                let arg_pos = self.pos();
                let exclusive = self.eat_word("mut");
                // Only a bare positional token can be a hole. Preserve its
                // identifier until the caller's lexical scope is available.
                let hole = self.struct_target && !exclusive
                    && matches!(self.word_at(0), Some("omit" | "_"))
                    && matches!(self.peek_at(1), Tok::Comma | Tok::RParen);
                let arg = self.parse_expr()?;
                let arg = if hole {
                    Expr { kind: ExprKind::Call(STRUCT_HOLE.into(), vec![arg]), pos: arg_pos }
                } else if exclusive {
                    Expr { kind: ExprKind::Call("$mut_arg".to_string(), vec![arg]), pos: arg_pos }
                } else { arg };
                args.push(if let Some((label, pos)) = label {
                    Expr { kind: ExprKind::Call(format!("{STRUCT_LABEL}{label}"), vec![arg]), pos }
                } else { arg });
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

    /// `mut` marks a parameter. A call lends with `borrow!`, and the parameter
    /// decides whether that is a read or a write loan.
    fn refuse_mut_argument(&self) -> R<()> {
        if !self.is_word("mut") { return Ok(()); }
        Err(Diagnostic::new(self.pos(), "E_CALLSITE_MUT_REQUIRES_BORROW",
            "use borrow! at the call site and mut on the parameter"))
    }

    fn parse_args(&mut self) -> R<Vec<Expr>> {
        self.parse_call_args(false)
    }

    pub(crate) fn has_named_arguments(args: &[Expr]) -> bool {
        args.iter().any(|a| matches!(&a.kind, ExprKind::Call(m, _) if m.starts_with(STRUCT_LABEL)))
    }

    fn parse_call_args(&mut self, direct: bool) -> R<Vec<Expr>> {
        if self.struct_target { return self.struct_args(); }
        self.expect(Tok::LParen, "'('")?;
        let mut args = Vec::new();
        if *self.peek() != Tok::RParen {
            loop {
                if self.unbounded_sequence() {
                    let pos = self.pos();
                    self.advance();
                    if args.len() >= MAX_PARAMS {
                        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many call arguments"));
                    }
                    args.push(self.parse_comma_sequence(Tok::RParen, pos)?);
                    break;
                }
                // Retain established markers for ordinary explicit calls.
                // Puns and nominal calls need lexical resolution first.
                let labelled = matches!(self.peek(), Tok::Ident(w) if !RESERVED.contains(&w.as_str()))
                    && matches!(self.peek_at(1), Tok::Colon | Tok::Assign)
                    && !self.pair_separator(1);
                if self.named_item_at(0) && (!direct || !labelled) {
                    if args.len() >= MAX_PARAMS {
                        return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many call arguments"));
                    }
                    args.push(self.named_item()?);
                    if !self.eat(&Tok::Comma) { break; }
                    continue;
                }
                if labelled && !direct {
                    return Err(unsupported(self.pos(), "named arguments"));
                }
                // Only the library resolver can consume a second-position
                // product. The existing private markers cannot be user names.
                if args.len()==1 && matches!(args[0], Expr{kind:ExprKind::Var(_),..}) {
                    if self.immediate_apply_tuple_ahead(0) {
                        args.extend(self.parse_immediate_apply_tuple()?);
                        return Ok(args);
                    }
                    if *self.peek()==Tok::LBrace {
                        args.extend(self.parse_immediate_apply_record()?);
                        return Ok(args);
                    }
                }
                if labelled {
                    self.has_named_calls = true;
                    let (label, pos) = self.ident("an argument label")?;
                    self.advance();
                    self.refuse_mut_argument()?;
                    let value = self.parse_expr()?;
                    args.push(Expr {
                        kind: ExprKind::Call(format!("{STRUCT_LABEL}{label}"), vec![value]),
                        pos,
                    });
                } else if *self.peek() == Tok::Ellipsis {
                    let pos = self.pos();
                    self.advance();
                    // Operand shapes outside the parsed subset keep the established
                    // both-target fail-closed spread diagnostic.
                    let item = self.parse_unary().map_err(|_| unsupported(pos, "spread arguments"))?;
                    args.push(Expr { kind: ExprKind::Spread(Box::new(item)), pos });
                } else if !args.is_empty() && *self.peek() == Tok::Dollar {
                    // A placeholder after a library target. Ordinary calls
                    // cannot resolve this compiler-private name.
                    let pos = self.pos();
                    self.advance();
                    args.push(Expr { kind: ExprKind::Var("$atto_slot".into()), pos });
                } else {
                    self.refuse_mut_argument()?;
                    args.push(self.parse_expr()?);
                }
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

    /// Parse one postfix checked index or half-open slice without lowering it.
    /// ColonColon also represents adjacent stride colons (e.g. a[::2]).
    fn parse_index_or_slice(&mut self, base: Expr) -> R<Expr> {
        // Inside brackets ':' separates slice bounds; it is never a type ascription.
        let saved = std::mem::replace(&mut self.ascription_colon, false);
        let result = self.parse_index_or_slice_inner(base);
        self.ascription_colon = saved;
        result
    }

    fn parse_index_or_slice_inner(&mut self, base: Expr) -> R<Expr> {
        let pos = self.pos();
        self.expect(Tok::LBracket, "'[' for indexing or slicing")?;
        if *self.peek() == Tok::RBracket {
            return Err(Diagnostic::new(self.pos(), "E_SLICE_SYNTAX",
                "empty brackets are not a valid index or slice; use [:]"));
        }
        let start = if matches!(self.peek(), Tok::Colon | Tok::ColonColon) {
            None
        } else {
            Some(Box::new(self.parse_expr()?))
        };
        if self.eat(&Tok::RBracket) {
            let index = start.expect("nonempty index expression");
            return Ok(Expr { kind: ExprKind::Index(Box::new(base), index), pos });
        }
        let adjacent = if self.eat(&Tok::ColonColon) {
            true
        } else {
            if !self.eat(&Tok::Colon) {
                return Err(Diagnostic::new(self.pos(), "E_SLICE_SYNTAX",
                    "expected ':' or ']' after index expression"));
            }
            false
        };
        let end = if adjacent || matches!(self.peek(), Tok::Colon | Tok::ColonColon | Tok::RBracket) {
            None
        } else {
            Some(Box::new(self.parse_expr()?))
        };
        let step = if adjacent || self.eat(&Tok::Colon) {
            if matches!(self.peek(), Tok::RBracket | Tok::Colon | Tok::ColonColon) {
                return Err(Diagnostic::new(self.pos(), "E_SLICE_SYNTAX",
                    "a second ':' requires a stride expression"));
            }
            let stride = self.parse_expr()?;
            let zero = match &stride.kind {
                ExprKind::Int(Some(0)) => true,
                ExprKind::Unary(UnOp::Neg | UnOp::Plus, inner) =>
                    matches!(inner.kind, ExprKind::Int(Some(0))),
                _ => false,
            };
            if zero {
                return Err(Diagnostic::new(stride.pos, "E_SLICE_STEP_ZERO",
                    "slice stride must not be zero"));
            }
            Some(Box::new(stride))
        } else {
            None
        };
        if !self.eat(&Tok::RBracket) {
            return Err(Diagnostic::new(self.pos(), "E_SLICE_SYNTAX",
                "expected ']' after slice bounds; at most two ':' separators are permitted"));
        }
        Ok(Expr { kind: ExprKind::Slice {
            base: Box::new(base), start, end, step,
        }, pos })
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
        let mut keyword_if_depth = 0usize;
        for t in self.toks.iter().skip(self.i + 1) {
            match &t.tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace if depth == 0 => return false,
                Tok::RParen | Tok::RBracket | Tok::RBrace => depth -= 1,
                Tok::Ident(w) if depth == 0 && matches!(w.as_str(), "if" | "ifnot" | "unless") => keyword_if_depth += 1,
                Tok::Ident(w) if depth == 0 && w == "fi" && keyword_if_depth != 0 => {
                    keyword_if_depth -= 1;
                }
                Tok::Colon if depth == 0 && keyword_if_depth == 0 => return true,
                Tok::Semi | Tok::Comma if depth == 0 && keyword_if_depth == 0 => return false,
                Tok::Eof => return false,
                Tok::Ident(w) if depth == 0 && keyword_if_depth == 0 && matches!(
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
                Tok::LParen if !self.at_grouped_result_clause()
                    || (self.named_item_at(1) && !self.separated(self.i)) => {
                    let name = match &e.kind {
                        ExprKind::Var(n) => n.clone(),
                        _ => return Err(unsupported(self.pos(), "calling a computed value")),
                    };
                    let args = self.parse_call_args(true)?;
                    e = Expr {
                        kind: ExprKind::Call(name, args),
                        pos,
                    };
                    if matches!(self.peek(), Tok::LParen) && !self.at_grouped_result_clause() {
                        return Err(unsupported(self.pos(), "calling a computed value"));
                    }
                }
                Tok::Dot => {
                    let dot = self.pos();
                    if let ExprKind::Var(base) = &e.kind {
                        if ((base == "stdio" && matches!(self.word_at(1), Some("out" | "stdout"))) || (base == "process" && self.word_at(1) == Some("stdout")))
                            && self.word_at(3) == Some("write") {
                            let qualified = format!("{base}.stdout.write");
                            self.advance(); self.advance();
                            if *self.peek() != Tok::Dot { return Err(self.expected("'.'")); }
                            self.advance(); self.advance();
                            if *self.peek() != Tok::LParen { return Err(self.expected("'('")); }
                            e = Expr { kind: ExprKind::Var(qualified), pos };
                            continue;
                        }
                        if base == "stdio" {
                            if let Some(m @ ("print" | "println" | "log")) = self.word_at(1) {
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
                        return Err(unsupported(dot, "stdio members other than print, println and log"));
                    }
                    self.advance();
                    if matches!(&e.kind, ExprKind::Var(base) if base == "Array")
                        && self.is_word("of") && *self.peek_at(1) == Tok::LParen {
                        self.advance();
                        self.has_array_literal = true;
                        e = Expr { kind: ExprKind::Array(self.parse_args()?), pos: e.pos };
                        continue;
                    }
                    let member = match self.peek().clone() {
                        // Qualified construction is contextual: keep the normal
                        // method-call AST; the checker resolves the nominal owner.
                        Tok::Ident(m) if m == "new"
                            && matches!(&e.kind, ExprKind::Var(_))
                            && *self.peek_at(1) == Tok::LParen => m,
                        // `true` and `false` may name *qualified* module exports
                        // (std.assert.true / std.assert.false), never bare variables (#401).
                        Tok::Ident(m) if !is_reserved(&m) || matches!(m.as_str(), "true" | "false") => m,
                        // The collection factory spelling is contextual, not a
                        // global relaxation of the reserved 'of' keyword.
                        // Keep a normal method-call AST; semantic resolution and
                        // backend allocation admission remain authoritative.
                        Tok::Ident(m) if m == "of"
                            && matches!(&e.kind, ExprKind::Var(base)
                                if matches!(base.as_str(), "Map" | "Set" | "Record" | "Entry"))
                            && *self.peek_at(1) == Tok::LParen => m,
                        // `t.0` is the first element of a tuple.
                        Tok::Int(Some(element)) => element.to_string(),
                        _ => return Err(self.expected("a member name after '.'")),
                    };
                    self.advance();
                    self.grow(1)?;
                    *chain += 1;
                    if *self.peek() == Tok::LParen && !self.at_grouped_result_clause() {
                        let args = if member == "apply" && self.immediate_apply_tuple_ahead(1) {
                            self.advance();
                            self.parse_immediate_apply_tuple()?
                        } else if member == "apply" && *self.peek_at(1) == Tok::LBrace {
                            self.advance();
                            self.parse_immediate_apply_record()?
                        } else {
                            self.parse_args()?
                        };
                        e = Expr {
                            kind: ExprKind::MethodCall(Box::new(e), member, args),
                            pos: dot,
                        };
                    } else if self.variant_value_ahead(&e, &member) {
                        let ExprKind::Var(owner) = &e.kind else { unreachable!("checked above") };
                        e = Expr { kind: self.parse_variant_value(owner, &member)?, pos };
                    } else {
                        e = Expr {
                            kind: ExprKind::Member(Box::new(e), member),
                            pos: dot,
                        };
                    }
                }
                Tok::LBracket => {
                    self.grow(1)?;
                    *chain += 1;
                    e = self.parse_index_or_slice(e)?;
                },
                Tok::Lt if matches!(&e.kind, ExprKind::Var(name) if self.generic_enums.contains(name)) => {
                    let ExprKind::Var(name) = &e.kind else { unreachable!("checked above") };
                    let name = name.clone();
                    self.grow(1)?;
                    *chain += 1;
                    e = Expr { kind: self.parse_generic_variant(&name, e.pos)?, pos: e.pos };
                }
                Tok::Ident(word) if word == "with" && *self.peek_at(1) == Tok::Lt => {
                    self.grow(1)?;
                    *chain += 1;
                    e = self.parse_variant_with(e)?;
                }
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
        self.with_lambda_budget(|parser| parser.parse_susp_lambda_inner())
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

    // Parenthesized parameter heads are only entered after an explicit
    // fnc expression token or a local 'fnc name =' declaration. Keep the
    // ordinary grouped-expression parser unchanged. This initial executable
    // lane deliberately admits fully typed int/bool formals and results only.
    fn parse_explicit_fnc_lambda(&mut self) -> R<ExprKind> {
        if self.lambda_nesting >= MAX_LAMBDA_NESTING {
            return Err(Diagnostic::new(self.pos(), "E_NESTING",
                "nested lambda expressions exceed the safe compiler stack budget"));
        }
        self.lambda_nesting += 1;
        let parsed = (|| -> R<ExprKind> {
            self.expect(Tok::LParen, "'(' after explicit fnc marker")?;
            let mut params = Vec::new();
            let mut parameter_types = Vec::new();
            if !self.eat(&Tok::RParen) {
                loop {
                    if params.len() >= MAX_PARAMS {
                        return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many lambda parameters"));
                    }
                    let type_pos = self.pos();
                    let ty = self.parse_lambda_type()?;
                    if !matches!(ty.as_str(), "int" | "bool") {
                        return Err(unsupported(type_pos, "explicit fnc expressions currently require int/bool parameters"));
                    }
                    let (name, pos) = self.ident("a lambda parameter")?;
                    if params.contains(&name) {
                        return Err(Diagnostic::new(pos, "E_DUPLICATE", format!("duplicate lambda parameter '{name}'")));
                    }
                    params.push(name);
                    parameter_types.push(Some(ty));
                    if self.eat(&Tok::RParen) { break; }
                    self.expect(Tok::Comma, "',' or ')' after explicit fnc parameter")?;
                }
            }
            self.expect(Tok::Colon, "':' before explicit fnc result type")?;
            let type_pos = self.pos();
            let ret = self.parse_lambda_type()?;
            if !matches!(ret.as_str(), "int" | "bool") {
                return Err(unsupported(type_pos, "explicit fnc expressions currently require int/bool results"));
            }
            self.expect(Tok::Arrow, "'->' before explicit fnc expression body")?;
            let body = LambdaBody::Expression(Box::new(self.parse_expr()?));
            Ok(ExprKind::Lambda { params, parameter_types, return_type: Some(ret), body })
        })();
        self.lambda_nesting -= 1;
        parsed
    }

    fn parse_lambda(&mut self) -> R<ExprKind> {
        self.parse_lambda_with_result(None)
    }

    fn parse_lambda_with_result(&mut self, leading_result: Option<String>) -> R<ExprKind> {
        self.with_lambda_budget(|parser| parser.parse_lambda_inner(leading_result))
    }

    fn with_lambda_budget(&mut self, parse: impl FnOnce(&mut Self) -> R<ExprKind>) -> R<ExprKind> {
        if self.lambda_nesting >= MAX_LAMBDA_NESTING {
            return Err(Diagnostic::new(self.pos(), "E_NESTING",
                "nested lambda expressions exceed the safe compiler stack budget"));
        }
        self.lambda_nesting += 1;
        let parsed = parse(self);
        self.lambda_nesting -= 1;
        parsed
    }

    // #890: a parenthesized result type followed on the same line by a body.
    fn grouped_lambda_result(&self) -> bool {
        if *self.peek() != Tok::LParen { return false; }
        let mut depth = 0usize;
        for (i, token) in self.toks.iter().enumerate().skip(self.i) {
            match &token.tok {
                Tok::LParen => depth += 1,
                Tok::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        let Some(next) = self.toks.get(i + 1) else { return false; };
                        if next.pos.line != token.pos.line { return false; }
                        return match &next.tok {
                            Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Duration(_) |
                                Tok::LBrace => true,
                            Tok::Ident(word) => !matches!(word.as_str(),
                                "on" | "in" | "over" | "case" | "when" | "ashr" |
                                "pipe" | "rpipe" | "with" | "and" | "or" | "xor" |
                                "eq" | "neq" | "is" | "as" | "then" | "else" |
                                "elif" | "fi" | "end" | "done" | "of" | "default" |
                                "return" | "const" | "val" | "let" | "mut" |
                                "fnc" | "routine" | "pub" | "private"),
                            _ => false,
                        };
                    }
                }
                Tok::Eof => return false,
                _ => {}
            }
        }
        false
    }

    fn parse_lambda_inner(&mut self, leading_result: Option<String>) -> R<ExprKind> {
        // A leading result annotation is never a cast or a bare lambda head.
        // Keep all paths inside the existing lambda nesting budget.
        if leading_result.is_some() && *self.peek() != Tok::Pipe {
            return Err(self.expected("'|' after leading lambda result type"));
        }
        if self.eat(&Tok::LBrace) {
            self.expect(Tok::Arrow, "'->' after '{' in nullary lambda")?;
            let body = LambdaBody::Block(self.parse_block_contents()?);
            return Ok(ExprKind::Lambda { params: Vec::new(), parameter_types: Vec::new(), return_type: None, body });
        }
        // Only the contiguous Rust-style `||` head may omit its arrow (#895).
        let contiguous_empty_head = *self.peek() == Tok::Pipe
            && *self.peek_at(1) == Tok::Pipe && self.joined_at(0);
        let prefix_arrow = self.eat(&Tok::Arrow);
        let mut params = Vec::new();
        let mut parameter_types = Vec::new();
        if !prefix_arrow {
            self.expect(Tok::Pipe, "'|' to start lambda parameters")?;
        }
        if !prefix_arrow && !self.eat(&Tok::Pipe) {
            loop {
                if params.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many lambda parameters"));
                }
                self.reject_unlowered_callable_pattern()?;
                // Name-first `name: T`, type-first `T name`, or inferred name.
                // Use the existing bounded type parser, preserving source types
                // for the callable checker rather than inferring over them.
                let (name, pos, parameter_type) = if *self.peek_at(1) == Tok::Colon {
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
                parameter_types.push(parameter_type);
                if self.eat(&Tok::Pipe) { break; }
                self.expect(Tok::Comma, "',' or '|' after lambda parameter")?;
            }
        }
        if leading_result.is_none() && !prefix_arrow && params.is_empty() && *self.peek() == Tok::LBrace {
            if !contiguous_empty_head {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "omitted lambda arrow requires a contiguous '||' head"));
            }
            let body = LambdaBody::Block(self.parse_block()?);
            return Ok(ExprKind::Lambda { params, parameter_types, return_type: None, body });
        }
        let mut return_type = if leading_result.is_some() {
            if matches!(self.peek(), Tok::Colon | Tok::FatArrow) {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate lambda result annotation"));
            }
            leading_result
        } else if !prefix_arrow && self.eat(&Tok::Colon) {
            Some(self.parse_lambda_type()?)
        } else { None };
        if !prefix_arrow && *self.peek() == Tok::LParen
            && matches!(self.peek_at(1), Tok::Colon | Tok::FatArrow)
        {
            // Grouped `(: T)` / `(=> T)` result clause after a complete pipe
            // head (atto-spec unified-result-clauses-v1). Once selected, a
            // malformed clause fails instead of becoming a different body.
            if return_type.is_some() {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate lambda result annotation"));
            }
            self.advance();
            self.advance();
            return_type = Some(self.parse_lambda_type()?);
            self.expect(Tok::RParen, "')' after lambda return clause")?;
        }
        if !prefix_arrow && self.eat(&Tok::FatArrow) {
            if return_type.is_some() {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX",
                    "use ':' rather than combining a return annotation with '=>'"));
            }
            return_type = Some(self.parse_lambda_type()?);
            self.expect(Tok::Arrow, "'->' after legacy '=>' return type")?;
        } else {
            if !prefix_arrow {
                self.expect(Tok::Arrow, "'->' after lambda parameters and optional return type")?;
            }
            if return_type.is_some() && *self.peek() == Tok::Lt {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate lambda result annotation"));
            }
            if return_type.is_none() && self.eat(&Tok::Lt) {
                return_type = Some(self.parse_lambda_type()?);
                self.expect(Tok::Gt, "'>' after lambda return type")?;
            } else if return_type.is_none() && self.grouped_lambda_result() {
                self.expect(Tok::LParen, "'(' before lambda result type")?;
                return_type = Some(self.parse_lambda_type()?);
                self.expect(Tok::RParen, "')' after lambda result type")?;
            } else if return_type.is_none() && matches!(self.peek(), Tok::Ident(_)) {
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
        } else if self.is_word("return") || *self.peek() == Tok::Caret {
            // Unlike ordinary statements, a braceless lambda's return must
            // have a literal semicolon. A newline before the closing ')' does
            // not terminate this lambda body.
            let pos = self.pos();
            let keyword = self.is_word("return");
            self.advance();
            if keyword && *self.peek() == Tok::Caret {
                self.warnings.push(Diagnostic::new(self.pos(), "W_REDUNDANT_RETURN", "redundant caret after return"));
                self.advance();
            }
            let value = if *self.peek() == Tok::Semi {
                None
            } else if self.unbounded_sequence() {
                self.advance();
                Some(self.parse_comma_sequence(Tok::Semi, pos)?)
            } else {
                let first = self.parse_expr()?;
                Some(if *self.peek() == Tok::Comma {
                    self.parse_return_comma_sequence(first, pos)?
                } else { first })
            };
            if !self.eat(&Tok::Semi) {
                return Err(Diagnostic::new(self.pos(), "E_SEMICOLON",
                    "a braceless lambda return requires ';' before its closing delimiter"));
            }
            LambdaBody::Statement(Box::new(Stmt::Return(value, pos)))
        } else {
            let first = self.parse_expr_with_result_boundary(true)?;
            let value = if *self.peek() == Tok::Comma && !self.erlang_body {
                // Only a semicolon-terminated binding owns these commas.
                // A lambda in an argument list must leave sibling arguments intact.
                let mut trial = self.clone();
                let at = first.pos;
                match trial.parse_return_comma_sequence(first.clone(), at) {
                    Ok(value) if *trial.peek() == Tok::Semi => {
                        *self = trial;
                        value
                    }
                    _ => first,
                }
            } else { first };
            LambdaBody::Expression(Box::new(value))
        };
        if !matches!(&body, LambdaBody::Statement(_))
            && self.is_word("as") && *self.peek_at(1) == Tok::Lt
        {
            // Trailing `body as <T>` result clause.
            if return_type.is_some() {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate lambda result annotation"));
            }
            self.advance();
            self.advance();
            return_type = Some(self.parse_lambda_type()?);
            self.expect(Tok::Gt, "'>' after lambda result ascription")?;
            if self.is_word("as") && *self.peek_at(1) == Tok::Lt {
                return Err(Diagnostic::new(self.pos(), "E_SYNTAX", "duplicate lambda result annotation"));
            }
        }
        Ok(ExprKind::Lambda { params, parameter_types, return_type, body })
    }

    fn parse_array_literal(&mut self) -> R<ExprKind> {
        self.expect(Tok::LBracket, "'['")?;
        let mut items = Vec::new();
        if !self.eat(&Tok::RBracket) {
            loop {
                if items.len() >= 1024 {
                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "array literal exceeds 1024 elements"));
                }
                if *self.peek() == Tok::Ellipsis {
                    let pos = self.pos();
                    self.advance();
                    let source = self.parse_unary()?;
                    items.push(Expr { kind: ExprKind::Spread(Box::new(source)), pos });
                } else {
                    items.push(self.parse_expr()?);
                }
                if !self.eat(&Tok::Comma) { break; }
                if *self.peek() == Tok::RBracket { break; }
            }
            self.expect(Tok::RBracket, "']' after array items")?;
        }
        self.has_array_literal = true;
        Ok(ExprKind::Array(items))
    }

    fn parse_value_arm(&mut self) -> R<Expr> {
        let pos = self.pos();
        let mut steps = Vec::new();
        loop {
            if steps.len() > 32 || matches!(self.word_at(0),
                Some("fi" | "else" | "elif" | "return" | "do" | "set" | "let")) {
                return Err(Diagnostic::new(self.pos(), "E_VALUE_ARM", "expected final value in bounded arm"));
            }
            if matches!(self.word_at(0), Some("const" | "val")) {
                let binding = self.parse_binding()?;
                if !matches!(binding, Stmt::Bind { kind: BindKind::Const | BindKind::Val, .. }) {
                    return Err(Diagnostic::new(pos, "E_IF_EFFECT", "immutable arm binding required"));
                }
                self.expect(Tok::Semi, "';' after arm local")?;
                steps.push(binding);
                continue;
            }
            let value = self.parse_expr()?;
            let comma = self.eat(&Tok::Comma);
            let semi = !comma && self.eat(&Tok::Semi);
            if !comma && matches!(self.word_at(0), Some("elif" | "else" | "fi")) {
                return if steps.is_empty() { Ok(value) } else {
                    Ok(Expr { kind: ExprKind::Sequence(steps, Box::new(value)), pos })
                };
            }
            if !comma && !semi { return Err(self.expected("an arm delimiter")); }
            steps.push(Stmt::Expr(value));
        }
    }

    fn parse_value_if(&mut self) -> R<Expr> {
        let pos = self.pos();
        let invert = self.eat_word("unless") || self.eat_word("ifnot");
        if !invert { self.expect_word("if")?; }
        let mut arms = Vec::new();
        loop {
            if arms.len() >= 127 {
                return Err(Diagnostic::new(self.pos(), "E_NESTING",
                    "value if exceeds 128 total arms"));
            }
            self.grow(1)?;
            let mut cond = self.parse_cond_head()?;
            if invert && arms.is_empty() {
                cond = Expr { kind: ExprKind::Unary(UnOp::Not, Box::new(cond)), pos };
            }
            self.expect_word("then")?;
            let value = self.parse_value_arm()?;
            arms.push((cond, value));
            if !self.eat_word("elif") {
                break;
            }
        }
        if !self.eat_word("else") {
            return Err(Diagnostic::new(self.pos(), "E_VALUE_ARM",
                "value if requires an else arm"));
        }
        let mut result = self.parse_value_arm()?;
        self.expect_word("fi")?;
        self.height -= arms.len() as u32;
        for (cond, value) in arms.into_iter().rev() {
            result = Expr {
                kind: ExprKind::Ternary(Box::new(cond), Box::new(value), Box::new(result)),
                pos,
            };
        }
        Ok(result)
    }

    fn parse_primary(&mut self) -> R<Expr> {
        let pos = self.pos();
        let close = if *self.peek() == Tok::LParen && *self.peek_at(1) == Tok::Gt && self.joined_at(0) {
            self.advance();
            self.advance();
            Some(Tok::RParen)
        } else if self.eat_word("begin") {
            Some(Tok::Ident("end".to_owned()))
        } else if self.eat_word("seq!") {
            self.expect(Tok::LParen, "'(' after seq!")?;
            Some(Tok::RParen)
        } else { None };
        if let Some(end) = close {
            let result = self.parse_comma_sequence(end.clone(), pos)?;
            self.expect(end, "sequence terminator")?;
            return Ok(result);
        }
        if self.is_word("Pair") && !self.own_pair
            && (*self.peek_at(1) == Tok::LParen || *self.peek_at(1) == Tok::Dot && self.word_at(2) == Some("of"))
        {
            // `Pair.of(key, value)`, `Pair.of<V>(key, value)` or `Pair(key, value)`
            self.advance();
            let mut class = crate::pair_value::ANY;
            if self.eat(&Tok::Dot) {
                self.advance();
                if *self.peek() == Tok::Lt { class = self.parse_pair_type()?; }
            }
            let args = self.parse_args()?;
            if class == crate::pair_value::ANY {
                self.pairs |= args.get(1).map_or(0, crate::pair_value::bits_of);
            }
            return Ok(Expr { kind: ExprKind::New(class.into(), args), pos });
        }
        let t = self.peek().clone();
        let kind = match t {
            Tok::Int(v) => {
                self.advance();
                ExprKind::Int(v)
            }
            Tok::Str(s) | Tok::PipeStr(s) => {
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
                return Ok(inner.at(pos));
            }
            Tok::Lt => {
                self.advance();
                let declared = self.parse_lambda_type()?;
                self.expect(Tok::Gt, "'>' after leading lambda result type")?;
                self.parse_lambda_with_result(Some(declared))?
            }
            Tok::Ident(_) if *self.peek_at(1) == Tok::SignatureBullet => {
                let declared = self.parse_lambda_type()?;
                self.expect(Tok::SignatureBullet, "'•' after leading lambda result type")?;
                self.parse_lambda_with_result(Some(declared))?
            }
            Tok::Ident(s) => match s.as_str() {
                "if" | "ifnot" | "unless" => return self.parse_value_if(),
                // A stateless, single-break value loop has no observable
                // backedge or local bindings. Normalize only this exact
                // braced form to its operand; ordinary checker/effect/loan
                // handling remains authoritative. General CFG loops still
                // require typed result-join lowering.
                "loop" if *self.peek_at(1) == Tok::LBrace => {
                    self.advance();
                    self.advance();
                    self.expect_word("break")?;
                    if matches!(self.peek(), Tok::Semi | Tok::RBrace | Tok::Eof) {
                        return Err(Diagnostic::new(self.pos(), "E_BREAK_VALUE",
                            "value loop requires a break operand"));
                    }
                    let old = self.ascription_colon;
                    self.ascription_colon = true;
                    let operand = self.parse_expr();
                    self.ascription_colon = old;
                    let operand = operand?;
                    self.terminator()?;
                    self.expect(Tok::RBrace, "'}' after the single value break")?;
                    // Restrict this early normalization to ordinary scalar
                    // expression shapes. A bare variable, call or member
                    // would be reinterpreted by name-based call/pipeline
                    // parsing rather than remaining a computed value.
                    if !matches!(&operand.kind,
                        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) |
                        ExprKind::Str(_) | ExprKind::Unary(..) | ExprKind::Binary(..) |
                        ExprKind::Ternary(..) | ExprKind::Ascribe(..)) {
                        return Err(unsupported(pos, "value-loop operand requires typed CFG lowering"));
                    }
                    if *self.peek() == Tok::LParen {
                        return Err(unsupported(self.pos(), "calling a computed value loop"));
                    }
                    return Ok(operand.at(pos));
                }
                "fnc" if *self.peek_at(1) == Tok::LParen => {
                    self.advance();
                    self.parse_explicit_fnc_lambda()?
                }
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
                "self" if (self.state_method || self.in_actor) && *self.peek_at(1) == Tok::Dot
                    && self.word_at(2).is_some_and(Self::is_state_intrinsic) && *self.peek_at(3) == Tok::LParen => {
                    self.advance();
                    self.advance();
                    self.parse_state_critical_read()?
                }
                "self" => {
                    if self.state_method || self.state_binder.is_some() {
                        return Err(Diagnostic::new(pos, "E_STATE_ACCESS",
                            "state fields are sealed; use a critical state lease"));
                    }
                    self.advance();
                    self.self_value()
                }
                name if self.state_method && Self::is_state_intrinsic(name) => self.parse_state_critical_read()?,
                _ if self.struct_value_bindings.is_some() &&
                    ((*self.peek_at(1) == Tok::ColonColon && self.word_at(2) == Some("make"))
                    || (self.scalar_owners.contains(&s) && *self.peek_at(1) == Tok::Lt
                        && *self.peek_at(4) == Tok::ColonColon && self.word_at(5) == Some("make"))) => {
                    let (owner, _) = self.ident("a struct owner")?;
                    let owner = self.specialized_owner(owner)?;
                    self.advance();
                    self.advance();
                    if self.eat(&Tok::LBrace) {
                        let mut fields = Vec::new();
                        if *self.peek() != Tok::RBrace {
                            loop {
                                if fields.len() >= MAX_PARAMS {
                                    return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many positional fields"));
                                }
                                fields.push(self.parse_expr()?);
                                if !self.eat(&Tok::Comma) { break; }
                            }
                        }
                        self.expect(Tok::RBrace, "'}' after positional fields")?;
                        ExprKind::Call(format!("{STRUCT_SHAPE_PREFIX}{owner}"), fields)
                    } else {
                        ExprKind::Call(format!("{STRUCT_MAKE_PREFIX}{owner}"), self.struct_args()?)
                    }
                }
                "new" => {
                    self.advance();
                    let (class, class_pos) = self.ident("a class name after 'new'")?;
                    if class == "Array" && *self.peek() == Tok::Lt {
                        return self.parse_new_array(class_pos, pos);
                    }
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
                    let inline = self.is_word("actor") || ["serial", "shared", "isolated", "untrusted", "durable", "persistent"].iter()
                        .any(|word| self.is_word(word)) && *self.peek_at(1) != Tok::LParen;
                    let actor = if inline {
                        self.parse_inline_actor()?
                    } else {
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
                        actor
                    };
                    let selected = self.parse_spawn_supervisor()?;
                    ExprKind::Spawn(actor, selected)
                }
                "task" if matches!(self.peek_at(1), Tok::Lt | Tok::LBrace) => {
                    return Err(unsupported(pos, "typed or inferred task expressions"));
                }
                "nb" if self.word_at(1) == Some("select")
                    || (*self.peek_at(1) == Tok::Minus && self.word_at(2) == Some("select")) => {
                    return Err(Diagnostic::new(pos, "E_SELECT_RETIRED",
                        "'nb select' is retired; use 'select' or 'await select'"))
                }
                "await" | "sync" | "nb" | "super" | "match" | "maybe" | "select" | "readch" | "writech" | "obj" | "arr" | "typeof" => {
                    return Err(unsupported(pos, &format!("'{s}' expressions")))
                }
                "cpu" | "gpu" | "quantum" => {
                    return Err(Diagnostic::new(pos, "E_EXECUTION_DOMAIN_UNSUPPORTED",
                        format!("execution domain '{s}' is reserved and not lowered by the browser compiler; no implicit CPU fallback")));
                }
                w if is_reserved(w) && !(w == "types" && *self.peek_at(1) == Tok::Dot) => {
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
            Tok::LBrace if *self.peek_at(1) == Tok::Arrow => self.parse_lambda()?,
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
        Tok::Str(_) | Tok::PipeStr(_) => "a string".into(),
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
                Tok::SignatureBullet => "•",
                Tok::FatArrow => "=>",
                Tok::Dot => ".",
                Tok::Ellipsis => "...",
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
                Tok::UnicodeNot => "¬",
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

#[cfg(test)]
mod trap_tests {
    use super::*;
    use crate::lexer::lex;

    #[test]
    fn both_trap_spellings_take_one_operand() {
        for source in ["trap! 7", "trap 7", "trap! Some(7)", "trap Some(7)", "trap! parse_id(\"42\")", "trap parse_id(\"42\")"] {
            let expression = Parser::new(lex(source).unwrap()).parse_unary().expect(source);
            assert!(matches!(expression.kind, ExprKind::Trap(_)), "{source}");
        }
    }
}

// Syntax preview only. No AST capable of executing an actor effect is emitted.
#[derive(Debug, PartialEq, Eq)]
pub struct LifecycleSyntax {
    pub binding: Option<String>,
    pub operation: String,
    pub operand: String,
    pub destination: Option<String>,
}

impl Parser {
    fn lifecycle_start(&self) -> bool {
        let n = if self.is_word("const") && *self.peek_at(2) == Tok::Assign {
            3
        } else {
            0
        };
        matches!(
            self.word_at(n),
            Some(
                "checkpoint"
                    | "fork"
                    | "migrate"
                    | "hibernate"
                    | "restore"
                    | "suspend"
                    | "resume"
                    | "terminate"
            )
        ) && *self.peek_at(n + 1) == Tok::Bang
            && !(self.word_at(n + 2) == Some("eq") && self.joined_at(n + 1))
    }

    /// Exactly one statement. Reject trailing tokens even on direct API use.
    pub fn parse_lifecycle_preview(&mut self) -> R<LifecycleSyntax> {
        let syntax = self.lifecycle_statement()?;
        self.expect(Tok::Eof, "end of lifecycle preview")?;
        Ok(syntax)
    }

    fn lifecycle_statement(&mut self) -> R<LifecycleSyntax> {
        if !self.lifecycle_start() {
            return Err(self.expected("an actor lifecycle operation"));
        }
        let binding = if self.eat_word("const") {
            let name = self.ident("a result name")?.0;
            self.expect(Tok::Assign, "'='")?;
            Some(name)
        } else {
            None
        };
        let pos = self.pos();
        let op = self.word_at(0).ok_or_else(|| self.expected("operation"))?.to_owned();
        self.advance();
        if self.pos().line != pos.line
            || Some(self.pos().col) != pos.col.checked_add(op.len() as u32)
        {
            return Err(Diagnostic::new(
                self.pos(),
                "E_BANG_KEYWORD_WHITESPACE",
                "attach ! to the actor operation",
            ));
        }
        self.advance();
        if matches!(op.as_str(), "checkpoint" | "fork") != binding.is_some() {
            return Err(Diagnostic::new(
                pos,
                "E_SYNTAX",
                "only checkpoint! and fork! take a const result in this preview",
            ));
        }
        let operand = if !matches!(op.as_str(), "fork" | "restore") && self.eat_word("actor") {
            "actor".to_owned()
        } else {
            self.ident("a lifecycle operand")?.0
        };
        let destination = if op == "migrate" {
            self.expect(Tok::Comma, "',' before destination")?;
            Some(self.ident("a destination")?.0)
        } else {
            None
        };
        self.expect(Tok::Semi, "';' after lifecycle operation")?;
        Ok(LifecycleSyntax {
            binding,
            operation: op,
            operand,
            destination,
        })
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::lexer::lex;
    fn preview(source: &str) -> R<LifecycleSyntax> {
        let mut p = Parser::new(lex(source)?);
        p.parse_lifecycle_preview()
    }
    #[test]
    fn lifecycle_forms() {
        for (src, name, arg, dest, binding) in [
            (
                "const snapshot = checkpoint! actor;",
                "checkpoint",
                "actor",
                None,
                Some("snapshot"),
            ),
            (
                "const replica = fork! snapshot;",
                "fork",
                "snapshot",
                None,
                Some("replica"),
            ),
            (
                "migrate! actor, destination;",
                "migrate",
                "actor",
                Some("destination"),
                None,
            ),
            ("hibernate! actor;", "hibernate", "actor", None, None),
            ("restore! snapshot;", "restore", "snapshot", None, None),
            ("suspend! actor;", "suspend", "actor", None, None),
            ("resume! actor;", "resume", "actor", None, None),
            ("terminate! actor;", "terminate", "actor", None, None),
        ] {
            let syntax = preview(src).unwrap();
            assert_eq!(
                (
                    syntax.operation.as_str(),
                    syntax.operand.as_str(),
                    syntax.destination.as_deref(),
                    syntax.binding.as_deref()
                ),
                (name, arg, dest, binding)
            );
            let mut p = Parser::new(lex(src).unwrap());
            assert_eq!(p.parse_stmt(&[]).err().unwrap().code, "E_UNSUPPORTED");
            for tail in ["!x", "!(x)", "! (x)", "!/*gap*/ x", " ! x"] {
                let bad = src.replace(&format!("! {arg}"), tail);
                assert!(preview(&bad).is_err(), "{bad}");
            }
            for cmp in ["!=", "!eq"] {
                let mut p = Parser::new(lex(&format!("{name}{cmp} other")).unwrap());
                assert!(!p.lifecycle_start());
                p.parse_expr().unwrap();
                assert_eq!(p.peek(), &Tok::Eof);
            }
        }
    }
    #[test]
    fn lifecycle_exact_input() {
        for bad in ["migrate! a, b; resume! a;", "resume! actor; 0", "terminate! actor;;",
            "const actor = checkpoint! a;", "restore! actor;", "migrate! actor, actor;",
            "const x = fork! return;", "resume! a.b;", "resume! a();"] {
            assert!(preview(bad).is_err(), "{bad}");
        }
        for gap in [" ", "\t", "\r", "\n", "\r\n", "\u{b}", "\u{c}", " /*gap*/ "] {
            assert!(preview(&format!("resume!{gap}a;")).is_ok());
        }
        let mut p = Parser::new(lex("pub fnc main(): int { resume! actor; return 0; }").unwrap());
        assert_eq!(p.parse_program().err().unwrap().code, "E_UNSUPPORTED");
    }

    #[test]
    fn lifecycle_arity() {
        for s in [
            "migrate! a;",
            "migrate! a b;",
            "migrate! a, b, c;",
            "migrate! a, ;",
            "restore! ;",
            "resume! a, b;",
            "const x = fork! s, t;",
            "const x = migrate! a, b;",
            "checkpoint! a;",
            "suspend! a",
        ] {
            assert!(preview(s).is_err(), "{s}");
        }
    }
}

#[cfg(test)]
mod inherited_class_headers {
    use super::Parser;
    use crate::lexer::lex;

    #[test]
    fn retain_parents_and_reject_invalid_clause_owners() {
        let mut parser = Parser::new(lex("define class Child extends Base implements Readable as end").unwrap());
        let program = parser.parse_program().expect("class parent list");
        assert_eq!(program.classes[0].bases[0].0, "Base");
        assert_eq!(program.classes[0].implements[0].0, "Readable");
        for invalid in [
            "define class Child extends Base, Base as end",
            "define enum Child extends Base as Value end",
            "define class Child conforms Base as end",
        ] {
            assert!(Parser::new(lex(invalid).unwrap()).parse_program().is_err(), "{invalid}");
        }
    }
}

