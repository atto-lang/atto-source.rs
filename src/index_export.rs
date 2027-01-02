//! Opt-in AttoIndex fact exporter (`atto-index-facts-v1`).
//!
//! While the ordinary checker runs, every checked body records the facts the
//! compiler itself resolved: bindings (lexical slots, so shadowing is exact),
//! reads and writes of those bindings, resolved call targets (after overload
//! selection), value-lineage edges (copy / move / borrow / derive / argument
//! passing / returned-from), the branch guards that dominate each statement,
//! and statement sites. Nothing here is reconstructed from text.
//!
//! The consumer is `atto-lang/atto-index.rs`, which ingests one unit at a time
//! into an incremental SQLite store (`docs/FACTS_V1.md` there is normative).
//!
//! Fail closed on coverage: constructs this exporter does not yet model are
//! listed in the function's `gaps`, so a query can say "partial" instead of
//! implying that an absent edge does not exist.
//!
//! Positions are the compiler's start positions (1-based line, Unicode-scalar
//! column). The AST has no end positions yet, so spans are start-only.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

use crate::ast::{Expr, ExprKind, Func, LambdaBody, OwnershipOp, Program, Stmt, Type};
use crate::diag::{Diagnostic, Pos};

pub const SCHEMA: &str = "atto-index-facts-v1";

#[derive(Clone, Debug)]
pub struct Binding {
    pub slot: u32,
    pub name: String,
    pub ty: String,
    pub mutable: bool,
    /// `param`, `self`, `local` or `mail`
    pub role: &'static str,
    pub pos: Pos,
}

#[derive(Clone, Debug)]
pub struct Ref {
    pub slot: u32,
    pub write: bool,
    pub pos: Pos,
    pub guard: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Callee {
    /// Resolved function index in the checked program (overloads resolved).
    Func(u32),
    /// A qualified name the exporter resolves against recorded functions
    /// (for example `Class.constructor` for `new Class(..)`).
    Named(String),
    /// A function of another file, as that file's index names it
    /// (`src/math.atto::square/1`).
    Linked(String),
    /// A compiler builtin or host import (`stdio.println`, `And`, ..).
    Builtin(String),
    /// `spawn Actor()`.
    Spawn(String),
    /// `ref.send(v)` to an actor of the named type, when the type is known.
    Send(Option<String>),
}

#[derive(Clone, Debug)]
pub struct Call {
    pub callee: Callee,
    pub pos: Pos,
    pub guard: Option<u32>,
    /// Bindings read by each argument expression.
    pub args: Vec<Vec<u32>>,
    /// Whether each argument is exactly a binding (`f(x)`) rather than a
    /// computed value (`f(x + 1)`).
    pub direct: Vec<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Slot(u32),
    /// This function's return value.
    Ret,
    /// Return value of another callee.
    CalleeRet(Callee),
    /// Parameter `i` of a callee.
    Param(Callee, u32),
    /// A class/actor state field, `Owner.field`.
    Field(String),
}

#[derive(Clone, Debug)]
pub struct Flow {
    pub dst: Node,
    pub src: Node,
    pub rel: &'static str,
    pub pos: Pos,
    pub guard: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct Guard {
    pub parent: Option<u32>,
    pub pos: Pos,
    /// `if`, `elif`, `else`, `while`, `for`, `for-in`, `match`
    pub form: &'static str,
    /// Arm index inside one if/elif/else chain.
    pub arm: u32,
    /// Bindings read by the condition (for `else`, by all prior conditions).
    pub reads: Vec<u32>,
    /// Earlier sibling conditions that must have been false to reach this arm.
    pub negates: Vec<u32>,
}

/// An observed, successfully checked constructor expression. This is not
/// source allocation provenance: earlier lowering may synthesize it.
#[derive(Clone, Debug)]
pub struct CheckedNewSite {
    pub class: String,
    pub pos: Pos,
    /// Observed typed direct return; never implies complete escape coverage.
    pub direct_return: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FnIx {
    interface_hash: Option<String>,
    effect_hash: Option<String>,
    pub(crate) heap_sites: BTreeSet<(u32, u32)>,
    pub(crate) overflow_sites: BTreeSet<(u32, u32)>,
    pub checked_new_sites: Vec<CheckedNewSite>,
    pub checked_new_overflow: bool,
    /// (holder site ordinal, referent site ordinal, checked field offset).
    pub checked_new_retains: Vec<(usize, usize, u32)>,
    pub bindings: Vec<Binding>,
    pub refs: Vec<Ref>,
    pub calls: Vec<Call>,
    pub flows: Vec<Flow>,
    pub guards: Vec<Guard>,
    pub sites: Vec<(Pos, Option<u32>)>,
    /// (`Owner.field`, write, pos, guard)
    pub field_refs: Vec<(String, bool, Pos, Option<u32>)>,
    pub gaps: BTreeSet<String>,
    stack: Vec<u32>,
    seen_calls: BTreeSet<(u32, u32, Callee)>,
    seen_refs: BTreeSet<(u32, u32, u32, bool)>,
}

impl FnIx {
    pub fn new() -> Self { Self::default() }

    pub fn guard(&self) -> Option<u32> { self.stack.last().copied() }

    pub fn bind(&mut self, slot: u32, name: &str, ty: String, mutable: bool, role: &'static str, pos: Pos) {
        if name.starts_with('\0') || name.starts_with('$') { return; }
        self.bindings.retain(|b| b.slot != slot);
        self.bindings.push(Binding { slot, name: name.to_string(), ty, mutable, role, pos });
    }

    pub fn known(&self, slot: u32) -> bool { self.bindings.iter().any(|b| b.slot == slot) }

    pub fn reference(&mut self, slot: u32, write: bool, pos: Pos) {
        if !self.known(slot) { return; }
        if self.seen_refs.insert((slot, pos.line, pos.col, write)) {
            let guard = self.guard();
            self.refs.push(Ref { slot, write, pos, guard });
        }
    }

    pub fn call(&mut self, callee: Callee, pos: Pos, mut args: Vec<Vec<u32>>, direct: Vec<bool>) {
        if args.len() != direct.len() {
            self.gap("call argument metadata length mismatch");
            return; // never publish a zip-truncated argument inventory
        }
        // Argument reads describe lexical dependencies, not evaluation counts.
        // Preserve first occurrence order, matching Java and LLVM. Emit the
        // same normalized inventory in both call and PASSED_* facts.
        for reads in &mut args {
            let mut seen = BTreeSet::new();
            reads.retain(|slot| seen.insert(*slot));
        }
        if args.iter().zip(&direct).any(|(reads, d)| *d && reads.len() != 1) {
            self.gap("direct argument without one resolved lexical read");
        }
        if !self.seen_calls.insert((pos.line, pos.col, callee.clone())) { return; }
        let guard = self.guard();
        for (i, (reads, d)) in args.iter().zip(&direct).enumerate() {
            for s in reads {
                self.flows.push(Flow {
                    dst: Node::Param(callee.clone(), i as u32),
                    src: Node::Slot(*s),
                    rel: match (&callee, *d) {
                        (Callee::Send(_), _) => "SENT_AS",
                        (_, true) => "PASSED_AS",
                        (_, false) => "PASSED_DERIVED",
                    },
                    pos,
                    guard,
                });
            }
        }
        self.calls.push(Call { callee, pos, guard, args, direct });
    }

    pub fn flow(&mut self, dst: Node, src: Node, rel: &'static str, pos: Pos) {
        let guard = self.guard();
        self.flows.push(Flow { dst, src, rel, pos, guard });
    }

    pub fn push_guard(&mut self, form: &'static str, pos: Pos, arm: u32, reads: Vec<u32>, negates: Vec<u32>) -> u32 {
        let id = self.guards.len() as u32;
        let parent = self.guard();
        self.guards.push(Guard { parent, pos, form, arm, reads, negates });
        self.stack.push(id);
        id
    }

    pub fn pop_guard(&mut self) { self.stack.pop(); }

    pub fn site(&mut self, pos: Pos) {
        if pos.line == 0 { return; }
        let g = self.guard();
        self.sites.push((pos, g));
    }

    pub fn gap(&mut self, what: &str) { self.gaps.insert(what.to_string()); }

    pub fn field_ref(&mut self, field: String, write: bool, pos: Pos) {
        let g = self.guard();
        if !self.field_refs.iter().any(|(f, w, p, _)| *f == field && *w == write && *p == pos) {
            self.field_refs.push((field, write, pos, g));
        }
    }
}

/// One checked body.
#[derive(Clone, Debug)]
pub struct FnRecord {
    pub index: u32,
    pub qname: String,
    pub arity: u32,
    /// `top`, `class:Name`, `actor:Name`
    pub owner: String,
    pub pos: Pos,
    pub ret: String,
    pub suspends: bool,
    pub rejected: Option<(String, String, Pos)>,
    pub ix: FnIx,
}

thread_local! {
    static SINK: RefCell<Option<Vec<FnRecord>>> = const { RefCell::new(None) };
    static LIBRARY: Cell<Library> = const { Cell::new(Library::Off) };
}

/// Fact collection for a file that is checked but never emitted.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Library { Off, Allowed, Entered }

pub fn begin() {
    LIBRARY.with(|l| l.set(Library::Off));
    SINK.with(|s| *s.borrow_mut() = Some(Vec::new()));
}

/// Like `begin`, but a source that declares no `main` is checked as a library.
/// Only for check-only runs: every path that publishes a program must keep
/// rejecting such a source with E_ENTRY.
pub fn begin_check_only() {
    begin();
    LIBRARY.with(|l| l.set(Library::Allowed));
}

/// Name of the entry a library gets. Source cannot spell it, so a call to an
/// undeclared `main` stays an unknown function instead of finding this one.
pub(crate) const LIBRARY_ENTRY: &str = "<library entry>";

/// True once the current unit was checked as a library. Read before `finish`.
pub fn is_library() -> bool { LIBRARY.with(|l| l.get() == Library::Entered) }

/// Give a library an empty entry so the ordinary checker runs unchanged on
/// every declared body. `finish` drops its record. A declared `main`, even one
/// with an invalid signature, is left for the checker to judge.
pub(crate) fn enter_library(p: &mut Program) {
    if LIBRARY.with(|l| l.get() == Library::Off) || p.funcs.iter().any(|f| f.name == "main") {
        return;
    }
    p.funcs.push(Func {
        name: LIBRARY_ENTRY.into(), pos: Pos { line: 1, col: 1 }, is_generator: false,
        // The task scheduler requires a suspending entry for suspending code.
        is_suspending: p.funcs.iter().any(|f| f.is_suspending),
        is_pure: false, declared_effects: None, params: Vec::new(), ret: Type::Void,
        body: Vec::new(),
    });
    LIBRARY.with(|l| l.set(Library::Entered));
}

pub fn enabled() -> bool { SINK.with(|s| s.borrow().is_some()) }

/// Positions of calls that stay inside a cycle of functions, by caller. The
/// guest checks its call depth at exactly these calls; a call that enters a
/// cycle from outside is not checked.
fn recursive_call_sites(records: &[FnRecord]) -> std::collections::BTreeMap<u32, BTreeSet<(u32, u32)>> {
    use std::collections::BTreeMap;
    let mut names = BTreeMap::<&str, Option<u32>>::new();
    for r in records {
        names.entry(r.qname.as_str()).and_modify(|i| *i = None).or_insert(Some(r.index));
    }
    let node: BTreeMap<u32, usize> = records.iter().enumerate().map(|(i, r)| (r.index, i)).collect();
    let edges: Vec<Vec<(usize, Pos)>> = records.iter().map(|r| r.ix.calls.iter().filter_map(|c| {
        let target = match &c.callee {
            Callee::Func(i) => Some(*i),
            Callee::Named(n) => names.get(n.as_str()).copied().flatten(),
            _ => None,
        }?;
        Some((*node.get(&target)?, c.pos))
    }).collect()).collect();
    // Two passes of depth-first search give each function the number of its cycle.
    let n = edges.len();
    let (mut order, mut seen) = (Vec::with_capacity(n), vec![false; n]);
    for start in 0..n {
        if std::mem::replace(&mut seen[start], true) { continue; }
        let mut work = vec![(start, 0)];
        while let Some((at, next)) = work.pop() {
            if let Some((to, _)) = edges[at].get(next) {
                work.push((at, next + 1));
                if !std::mem::replace(&mut seen[*to], true) { work.push((*to, 0)); }
            } else { order.push(at); }
        }
    }
    let mut back = vec![Vec::new(); n];
    for (from, calls) in edges.iter().enumerate() {
        for (to, _) in calls { back[*to].push(from); }
    }
    let mut cycle = vec![usize::MAX; n];
    for &root in order.iter().rev() {
        let mut work = vec![root];
        while let Some(at) = work.pop() {
            if cycle[at] != usize::MAX { continue; }
            cycle[at] = root;
            work.extend(back[at].iter().copied());
        }
    }
    records.iter().enumerate().map(|(from, r)| (r.index, edges[from].iter()
        .filter(|(to, _)| cycle[*to] == cycle[from]).map(|(_, p)| (p.line, p.col)).collect())).collect()
}

/// Attach metadata to the last checked body, as finish() does on retries.
pub(crate) fn checked_records(f: impl FnOnce(&mut [FnRecord])) {
    SINK.with(|sink| {
        if let Some(records) = sink.borrow_mut().as_mut() { f(records); }
    });
}

impl FnRecord {
    pub(crate) fn record_contract(&mut self, decl: &crate::ast::Func, throws: bool, raises: bool) {
        use crate::ast::Type;
        let declared = decl.declared_effects.map(|d| (d.throws, d.raises, d.panics));
        // This projection covers the checked exception channels and execution
        // flags. Never infer a no-panic guarantee from these two escape bits.
        let effect = format!("guest-effects-v1/{}/{}/{}/{}/{declared:?}/{throws}/{raises}",
            decl.is_pure, decl.is_suspending, decl.is_generator, self.suspends);
        self.ix.effect_hash = Some(crate::sha256::hex_digest(effect.as_bytes()));
        let scalar = |t| matches!(t, Type::Int | Type::Bool | Type::Float | Type::Str);
        if self.owner != "top" || decl.is_generator || decl.params.len() != self.arity as usize
            || !(scalar(decl.ret) || decl.ret == Type::Void)
            || decl.params.iter().any(|p| !scalar(p.ty) || p.omittable ||
                p.none_default.is_some() || p.omission_default.is_some()) { return; }
        let mut sig = format!("scalar-interface-v1/{}/{}/{}", esc(&self.qname), self.arity, esc(&self.ret));
        for p in &decl.params {
            sig.push_str(&format!("/{}/{}/{}", esc(&p.name), p.ty.name(), p.mutable));
        }
        self.ix.interface_hash = Some(crate::sha256::hex_digest(sig.as_bytes()));
    }
}

pub fn finish() -> Vec<FnRecord> {
    let mut all = SINK.with(|s| s.borrow_mut().take()).unwrap_or_default();
    // A body can be checked more than once (lowering retries); keep the last.
    let mut seen = BTreeSet::new();
    all.reverse();
    all.retain(|r| seen.insert((r.index, r.qname.clone())));
    all.reverse();
    all.sort_by_key(|r| r.index);
    if LIBRARY.with(|l| l.replace(Library::Off)) == Library::Entered {
        all.retain(|r| !(r.owner == "top" && r.qname == LIBRARY_ENTRY));
    }
    all
}

pub(crate) fn record(mut r: FnRecord, outcome: Option<&Diagnostic>) {
    if let Some(d) = outcome {
        r.rejected = Some((d.code.to_string(), d.message.clone(), d.pos));
    }
    SINK.with(|s| {
        if let Some(v) = s.borrow_mut().as_mut() { v.push(r); }
    });
}

// ---------------------------------------------------------------------------
// Syntactic name collection. Names are resolved by the caller through the
// checker's live lexical scope, so the result is the compiler's resolution.
// ---------------------------------------------------------------------------

/// Names read by `e` (not descending into closure bodies; those are gaps).
pub fn expr_names(e: &Expr, out: &mut Vec<(String, Pos)>, gaps: &mut Vec<&'static str>) {
    match &e.kind {
        ExprKind::Var(n) => out.push((n.clone(), e.pos)),
        ExprKind::Member(base, f) if matches!(base.kind, ExprKind::SelfRef) =>
            out.push((format!("self.{f}"), e.pos)),
        ExprKind::StateRead(f) => out.push((format!("self.{f}"), e.pos)),
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_)
        | ExprKind::Duration(_) | ExprKind::SelfRef | ExprKind::Spawn(..) => {}
        ExprKind::Unary(_, a) | ExprKind::Trap(a) | ExprKind::Ownership(_, _, a)
        | ExprKind::Ascribe(a, _, _) | ExprKind::Propagate(a) | ExprKind::Member(a, _)
        | ExprKind::Await(a) => expr_names(a, out, gaps),
        ExprKind::Binary(_, a, b) => { expr_names(a, out, gaps); expr_names(b, out, gaps); }
        ExprKind::Sequence(_, tail) => {
            gaps.push("sequence locals require scope-aware indexing");
            expr_names(tail, out, gaps);
        }
        ExprKind::Ternary(a, b, c) => {
            expr_names(a, out, gaps); expr_names(b, out, gaps); expr_names(c, out, gaps);
        }
        ExprKind::Index(base, index) => { expr_names(base, out, gaps); expr_names(index, out, gaps); }
        ExprKind::Slice { base, start, end, step } => {
            expr_names(base, out, gaps);
            for e in [start, end, step].into_iter().flatten() { expr_names(e, out, gaps); }
        }
        ExprKind::Spread(item) => expr_names(item, out, gaps),
        ExprKind::Call(_, args) | ExprKind::New(_, args) | ExprKind::Array(args)
        | ExprKind::SpawnTask { args, .. } => for a in args { expr_names(a, out, gaps) },
        ExprKind::MethodCall(_, member, _) if member == crate::parser::SIGNED_BARE_CALL => {
            gaps.push("signed callable candidate provenance is not indexed");
        }
        ExprKind::MethodCall(base, _, args) => {
            expr_names(base, out, gaps);
            for a in args { expr_names(a, out, gaps) }
        }
        ExprKind::Lambda { body, .. } => {
            if let LambdaBody::Expression(inner) = body { expr_names(inner, out, gaps); }
            gaps.push("closure captures are approximated by the names they mention");
        }
        ExprKind::Task { .. } | ExprKind::SuspLambda { .. } =>
            gaps.push("task / suspending-lambda bodies are not indexed"),
    }
}

/// How a binding initialized from `init` relates to the bindings it reads.
pub fn init_relation(init: &Expr, copy_scalar: bool) -> &'static str {
    match &init.kind {
        ExprKind::Var(_) => if copy_scalar { "COPIED_FROM" } else { "MOVED_FROM" },
        ExprKind::Ownership(op, _, inner) if matches!(inner.kind, ExprKind::Var(_)) => match op {
            OwnershipOp::Take => "MOVED_FROM",
            OwnershipOp::Copy | OwnershipOp::DeepCopy => "COPIED_FROM",
            OwnershipOp::Borrow => "BORROWED_FROM",
            _ => "DERIVED_FROM",
        },
        _ => "DERIVED_FROM",
    }
}

pub fn stmt_pos(s: &Stmt) -> Option<Pos> {
    // `set n += 1` is staged as a capture and a store. The store stands for the
    // source statement; compiler-named captures are not statements.
    if matches!(s, Stmt::Bind { name, .. } if name.starts_with("$atto_set_")) {
        return None;
    }
    Some(match s {
        Stmt::Bind { pos, .. } | Stmt::Assign { pos, .. } | Stmt::StateWrite { pos, .. }
        | Stmt::FieldAssign { pos, .. } | Stmt::Throw(_, pos) | Stmt::Raise(_, pos)
        | Stmt::UsingTelemetry { pos, .. } | Stmt::Try { pos, .. } | Stmt::Defer { pos, .. }
        | Stmt::Recover { pos, .. } | Stmt::Yield(_, pos) | Stmt::YieldFrom(_, pos)
        | Stmt::Return(_, pos) | Stmt::If { pos, .. } | Stmt::While { pos, .. }
        | Stmt::Loop { pos, .. } | Stmt::For { pos, .. } | Stmt::ForIn { pos, .. }
        | Stmt::Break(pos) | Stmt::Continue(pos) | Stmt::Match { pos, .. } => *pos,
        Stmt::Expr(e) => e.pos,
        Stmt::Block(_) => return None,
    })
}

// ---------------------------------------------------------------------------
// atto-index-facts-v1 JSONL output
// ---------------------------------------------------------------------------

pub struct FactsContext<'a> {
    pub unit: &'a str,
    pub source: &'a str,
    pub source_sha256: &'a str,
    pub compiler: &'a str,
    pub compiler_version: &'a str,
    pub compiler_git_sha: Option<&'a str>,
    /// Module-level outcome (`None` = accepted).
    pub rejected: Option<&'a Diagnostic>,
    /// Checked without a `main`: facts are complete, but nothing can run.
    pub library: bool,
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn opt_guard(fid: &str, g: Option<u32>) -> String {
    match g { Some(g) => esc(&format!("{fid}/g{g}")), None => "null".into() }
}

/// Stable per-function binding key: `name@n`, the n-th binding of that name in
/// declaration order. Independent of slot numbering and of whitespace.
fn binding_keys(ix: &FnIx) -> Vec<(u32, String)> {
    let mut sorted: Vec<&Binding> = ix.bindings.iter().collect();
    sorted.sort_by_key(|b| (b.pos.line, b.pos.col, b.slot));
    let mut counts: std::collections::BTreeMap<&str, u32> = Default::default();
    sorted.iter().map(|b| {
        let n = counts.entry(b.name.as_str()).or_insert(0);
        let key = format!("{}@{}", b.name, n);
        *n += 1;
        (b.slot, key)
    }).collect()
}

fn condition_text(source: &str, pos: Pos) -> String {
    let Some(line) = source.lines().nth(pos.line.saturating_sub(1) as usize) else { return String::new() };
    // Binary conditions are positioned at their operator, so take the
    // whole statement line and strip the control keyword and block opener.
    let mut t = line.trim().trim_start_matches('}').trim().to_string();
    for prefix in ["} ", "else if ", "elif ", "if ", "while ", "for ", "match "] {
        if let Some(s) = t.strip_prefix(prefix) { t = s.trim_start().to_string(); }
    }
    for suffix in ["{", "then", "do", "over"] {
        if let Some(s) = t.strip_suffix(suffix) { t = s.trim_end().to_string(); }
    }
    t.chars().take(200).collect()
}

/// Build-scoped checked function identity. Shared with the full-coverage
/// forward-port; resolved indices distinguish same-name/arity overloads.
/// Do not use these indices to migrate identity across builds.
pub(crate) fn checked_function_key(base: &str, index: u32, overloaded: bool) -> String {
    if overloaded { format!("{base}~{index}") } else { base.to_string() }
}

/// Compiler-issued region identity, scoped to a checked body and its site
/// enumeration. Qualification additionally requires the exact build/map and
/// static manifest. An edit can renumber sites; never migrate hits by ordinal.
pub fn site_key(function_key: &str, ordinal: usize) -> String {
    format!("{function_key}/site/{ordinal}")
}

/// Serialize one unit as `atto-index-facts-v1` JSONL (header line first).
pub fn facts_lines(records: &[FnRecord], ctx: &FactsContext<'_>) -> String {
    linked_facts_lines(records, ctx, &[])
}

/// `facts_lines` for a unit that imports files. Each dependency is the unit
/// key and source hash of a file the checker read, or tried to read (`None`).
pub fn linked_facts_lines(records: &[FnRecord], ctx: &FactsContext<'_>, dependencies: &[(String, Option<String>)]) -> String {
    let mut out = String::new();
    // Include empty summaries for callers and for contracts with no direct sites.
    let diagnostics = ctx.rejected.is_none() && records.iter().any(|r| r.ix.effect_hash.is_some()
        || !r.ix.overflow_sites.is_empty() || !r.ix.heap_sites.is_empty());
    // The index refuses a whole update when a file exceeds these limits.
    const MAX_FUNCTION_SITES: usize = 4096;
    let mut site_budget = 100_000usize.saturating_sub(records.len());
    let diagnostics = diagnostics && site_budget > 0 && ctx.unit.len() <= 512;
    let recursive = if diagnostics { recursive_call_sites(records) } else { Default::default() };
    let none = BTreeSet::new();
    let lines = ctx.source.lines().count();
    // A name/arity pair is not an overload identity. Preserve legacy keys
    // for unique signatures; disambiguate collisions using the checker's
    // resolved function index (valid within this exact build).
    let mut counts = std::collections::BTreeMap::<(&str,u32),usize>::new();
    for r in records { *counts.entry((r.qname.as_str(),r.arity)).or_default() += 1; }
    let fkey = |r: &FnRecord| {
        let base=format!("{}/{}",r.qname,r.arity);
        checked_function_key(&base, r.index, counts.get(&(r.qname.as_str(),r.arity)).copied().unwrap_or(0)>1)
    };
    let by_index: std::collections::BTreeMap<u32, String> =
        records.iter().map(|r| (r.index, fkey(r))).collect();
    let mut by_name = std::collections::BTreeMap::<&str,Option<String>>::new();
    for r in records {
        by_name.entry(r.qname.as_str()).and_modify(|k| *k=None).or_insert_with(||Some(fkey(r)));
    }
    let callee_key = |c: &Callee| -> (String, &'static str) {
        match c {
            Callee::Func(i) => match by_index.get(i) {
                Some(k) => (k.clone(), "EXACT"),
                None => (format!("#fn{i}"), "UNKNOWN"),
            },
            Callee::Named(n) => match by_name.get(n.as_str()) {
                Some(Some(k)) => (k.clone(), "EXACT"),
                _ => (n.clone(), "UNKNOWN"),
            },
            Callee::Linked(key) => (key.clone(), "EXACT"),
            Callee::Builtin(n) => (format!("builtin:{n}"), "EXACT"),
            Callee::Spawn(a) => (format!("actor:{a}"), "EXACT"),
            Callee::Send(Some(a)) => match by_name.get(format!("{a}.receive").as_str()) {
                Some(Some(k)) => (k.clone(), "EXACT"),
                _ => (format!("actor:{a}.receive"), "UNKNOWN"),
            },
            Callee::Send(None) => ("actor:?".into(), "MAY"),
        }
    };
    let module_diag = match ctx.rejected {
        Some(d) => format!(r#"{{"code":{},"message":{},"line":{},"col":{}}}"#,
            esc(d.code), esc(&d.message), d.pos.line, d.pos.col),
        None => "null".into(),
    };
    out.push_str(&format!(
        r#"{{"kind":"unit","schema":{},"unit":{},"source_sha256":{},"compiler":{},"compiler_version":{},"compiler_git_sha":{},"outcome":{},"diagnostic":{},"precision":"start-pos","lines":{}{}{}}}"#,
        esc(SCHEMA), esc(ctx.unit), esc(ctx.source_sha256), esc(ctx.compiler), esc(ctx.compiler_version),
        ctx.compiler_git_sha.map(esc).unwrap_or_else(|| "null".into()),
        esc(if ctx.rejected.is_some() { "rejected" } else { "accepted" }), module_diag,
        ctx.source.lines().count(),
        if ctx.library { r#","library":true"# } else { "" },
        if dependencies.is_empty() { String::new() } else {
            format!(r#","dependencies":[{}]"#, dependencies.iter().map(|(unit, sha256)| format!(
                r#"{{"unit":{},"sha256":{}}}"#, esc(unit), sha256.as_deref().map(esc).unwrap_or_else(|| "null".into())))
                .collect::<Vec<_>>().join(","))
        }));
    out.push('\n');
    for r in records {
        let fid = fkey(r);
        let keys = binding_keys(&r.ix);
        let bkey = |slot: u32| keys.iter().find(|(s, _)| *s == slot)
            .map(|(_, k)| format!("{fid}#{k}"));
        let mut end_line = r.ix.sites.iter().map(|(p, _)| p.line).max().unwrap_or(r.pos.line).max(r.pos.line);
        let mut extra = String::new();
        let mut sites_cut = false;
        if diagnostics {
            let mut sites = Vec::new();
            for (code, positions) in [
                ("E_INT_OVERFLOW", &r.ix.overflow_sites),
                ("E_HEAP_EXHAUSTED", &r.ix.heap_sites),
                ("E_STACK_EXHAUSTED", recursive.get(&r.index).unwrap_or(&none)),
            ] {
                for &(line,col) in positions {
                    if line == 0 || col == 0 || line < r.pos.line || line as usize > lines { continue; }
                    if sites.len() == MAX_FUNCTION_SITES || site_budget == 0 { sites_cut = true; break; }
                    site_budget -= 1;
                    end_line = end_line.max(line);
                    sites.push(format!(r#"{{"line":{line},"col":{col},"code":"{code}","relation":"may_trigger"}}"#));
                }
            }
            let mut hashes = Vec::new();
            for (name, value) in [("interface", &r.ix.interface_hash), ("effects", &r.ix.effect_hash)] {
                if let Some(hash) = value { hashes.push(format!(r#""{name}":"{hash}""#)); }
            }
            extra = format!(r#","diagnostic_index_v1":{{"fingerprints":{{{}}},"sites":[{}]}}"#,
                hashes.join(","), sites.join(","));
        }
        let mut gaps: Vec<String> = r.ix.gaps.iter().cloned().collect();
        if sites_cut { gaps.push("too many possible panic sites; the list is cut".into()); }
        if r.rejected.is_some() { gaps.push("body rejected by the checker; facts are a prefix".into()); }
        if r.ix.calls.iter().any(|c| c.args.iter().flatten().any(|s| bkey(*s).is_none())) {
            gaps.push("call argument references a missing emitted binding".into());
        }
        if r.ix.calls.iter().any(|c| callee_key(&c.callee).1 != "EXACT") {
            gaps.push("unresolved or ambiguous call target".into());
        }
        let rejected = match &r.rejected {
            Some((c, m, p)) => format!(r#"{{"code":{},"message":{},"line":{},"col":{}}}"#, esc(c), esc(m), p.line, p.col),
            None => "null".into(),
        };
        out.push_str(&format!(
            r#"{{"kind":"function","id":{},"qname":{},"arity":{},"owner":{},"ret":{},"suspends":{},"line":{},"col":{},"end_line":{},"coverage":{},"gaps":[{}],"rejected":{}{extra}}}"#,
            esc(&fid), esc(&r.qname), r.arity, esc(&r.owner), esc(&r.ret), r.suspends,
            r.pos.line, r.pos.col, end_line,
            esc(if gaps.is_empty() { "full" } else { "partial" }),
            gaps.iter().map(|g| esc(g)).collect::<Vec<_>>().join(","), rejected));
        out.push('\n');
        let mut params: Vec<u32> = r.ix.bindings.iter().filter(|b| b.role == "param" || b.role == "mail")
            .map(|b| b.slot).collect();
        params.sort_unstable();
        for b in &r.ix.bindings {
            let Some(id) = bkey(b.slot) else { continue };
            let pi = params.iter().position(|s| *s == b.slot)
                .map(|i| i.to_string()).unwrap_or_else(|| "null".into());
            out.push_str(&format!(
                r#"{{"kind":"binding","id":{},"fn":{},"name":{},"type":{},"mutable":{},"role":{},"param_index":{},"line":{},"col":{}}}"#,
                esc(&id), esc(&fid), esc(&b.name), esc(&b.ty), b.mutable, esc(b.role), pi, b.pos.line, b.pos.col));
            out.push('\n');
        }
        for (i, g) in r.ix.guards.iter().enumerate() {
            let reads: Vec<String> = g.reads.iter().filter_map(|s| bkey(*s)).map(|k| esc(&k)).collect();
            let neg: Vec<String> = g.negates.iter().map(|n| esc(&format!("{fid}/g{n}"))).collect();
            let text = if g.form == "else" { "else".to_string() } else { condition_text(ctx.source, g.pos) };
            out.push_str(&format!(
                r#"{{"kind":"guard","id":{},"fn":{},"parent":{},"form":{},"arm":{},"line":{},"col":{},"text":{},"reads":[{}],"negates":[{}]}}"#,
                esc(&format!("{fid}/g{i}")), esc(&fid), opt_guard(&fid, g.parent), esc(g.form), g.arm,
                g.pos.line, g.pos.col, esc(&text), reads.join(","), neg.join(",")));
            out.push('\n');
        }
        for rf in &r.ix.refs {
            let Some(id) = bkey(rf.slot) else { continue };
            out.push_str(&format!(
                r#"{{"kind":"ref","binding":{},"fn":{},"access":{},"line":{},"col":{},"guard":{}}}"#,
                esc(&id), esc(&fid), esc(if rf.write { "write" } else { "read" }),
                rf.pos.line, rf.pos.col, opt_guard(&fid, rf.guard)));
            out.push('\n');
        }
        for c in &r.ix.calls {
            let (callee, certainty) = callee_key(&c.callee);
            let args: Vec<String> = c.args.iter().zip(&c.direct).map(|(reads, d)| {
                let ks: Vec<String> = reads.iter().filter_map(|s| bkey(*s)).map(|k| esc(&k)).collect();
                format!(r#"{{"reads":[{}],"direct":{}}}"#, ks.join(","), d)
            }).collect();
            let kind = match c.callee {
                Callee::Spawn(_) => "spawn",
                Callee::Send(_) => "send",
                Callee::Builtin(_) => "builtin",
                _ => "call",
            };
            out.push_str(&format!(
                r#"{{"kind":"call","fn":{},"callee":{},"call_kind":{},"certainty":{},"line":{},"col":{},"guard":{},"args":[{}]}}"#,
                esc(&fid), esc(&callee), esc(kind), esc(certainty), c.pos.line, c.pos.col,
                opt_guard(&fid, c.guard), args.join(",")));
            out.push('\n');
        }
        let node = |n: &Node| -> Option<String> {
            Some(match n {
                Node::Slot(s) => bkey(*s)?,
                Node::Ret => format!("{fid}#return"),
                Node::CalleeRet(c) => format!("{}#return", callee_key(c).0),
                Node::Param(c, i) => format!("{}#param{}", callee_key(c).0, i),
                Node::Field(f) => format!("field:{f}"),
            })
        };
        for f in &r.ix.flows {
            let (Some(d), Some(s)) = (node(&f.dst), node(&f.src)) else { continue };
            out.push_str(&format!(
                r#"{{"kind":"flow","fn":{},"dst":{},"src":{},"rel":{},"line":{},"col":{},"guard":{}}}"#,
                esc(&fid), esc(&d), esc(&s), esc(f.rel), f.pos.line, f.pos.col, opt_guard(&fid, f.guard)));
            out.push('\n');
        }
        for (f, w, p, g) in &r.ix.field_refs {
            out.push_str(&format!(
                r#"{{"kind":"field_ref","field":{},"fn":{},"access":{},"line":{},"col":{},"guard":{}}}"#,
                esc(&format!("field:{f}")), esc(&fid), esc(if *w { "write" } else { "read" }),
                p.line, p.col, opt_guard(&fid, *g)));
            out.push('\n');
        }
        for (ordinal, (p, g)) in r.ix.sites.iter().enumerate() {
            out.push_str(&format!(
                r#"{{"kind":"site","id":{},"fn":{},"line":{},"col":{},"guard":{}}}"#,
                esc(&site_key(&fid, ordinal)), esc(&fid), p.line, p.col, opt_guard(&fid, *g)));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod site_identity_tests {
    use super::*;
    #[test]
    fn same_arity_overloads_keep_distinct_exact_keys() {
        let pos=Pos { line:1, col:1 };
        let record=|index|FnRecord {
            index,qname:"foo".into(),arity:1,owner:"top".into(),pos,ret:"int".into(),
            suspends:false,rejected:None,ix:FnIx::new()
        };
        let mut a=record(0);
        a.ix.site(pos);
        a.ix.call(Callee::Func(1),pos,vec![],vec![]);
        a.ix.call(Callee::Named("foo".into()),pos,vec![],vec![]);
        let mut b=record(1);
        b.ix.site(pos);
        let out=facts_lines(&[a,b],&FactsContext{
            unit:"foo.atto",source:"",source_sha256:"test",compiler:"test",
            compiler_version:"test",compiler_git_sha:None,rejected:None, library: false
        });
        assert!(out.contains(r#""id":"foo/1~0/site/0""#));
        assert!(out.contains(r#""id":"foo/1~1/site/0""#));
        assert!(out.contains(r#""callee":"foo/1~1","call_kind":"call","certainty":"EXACT""#));
        assert!(out.contains(r#""callee":"foo","call_kind":"call","certainty":"UNKNOWN""#));
    }
    #[test]
    fn repeated_argument_reads_preserve_first_occurrence_without_extra_flows() {
        let pos=Pos { line:1, col:1 };
        let mut ix=FnIx::new();
        ix.call(Callee::Func(1),pos,vec![vec![9,2,9,4,2],vec![9]],vec![false,true]);
        assert_eq!(ix.calls[0].args,vec![vec![9,2,4],vec![9]]);
        assert_eq!(ix.flows.len(),4);
        assert!(ix.gaps.is_empty());
    }

    #[test]
    fn inconsistent_call_argument_metadata_is_partial_and_never_truncated() {
        let pos=Pos { line:1, col:1 };
        let mut ix=FnIx::new();
        ix.call(Callee::Func(1),pos,vec![vec![],vec![]],vec![false]);
        assert!(ix.calls.is_empty());
        assert!(ix.flows.is_empty());
        assert!(ix.gaps.contains("call argument metadata length mismatch"));
        ix.call(Callee::Func(1),pos,vec![vec![]],vec![true]);
        assert_eq!(ix.calls.len(),1);
        assert!(ix.gaps.contains("direct argument without one resolved lexical read"));
        let record=FnRecord {
            index:0,qname:"main".into(),arity:0,owner:"top".into(),pos,ret:"int".into(),
            suspends:false,rejected:None,ix
        };
        let out=facts_lines(&[record],&FactsContext{
            unit:"main.atto",source:"",source_sha256:"test",compiler:"test",
            compiler_version:"test",compiler_git_sha:None,rejected:None, library: false
        });
        assert!(out.contains(r#""coverage":"partial""#));
        assert!(out.contains("unresolved or ambiguous call target"));
    }

    #[test]
    fn site_ids_are_distinct_and_do_not_use_source_positions() {
        assert_eq!(site_key("process/1", 0), "process/1/site/0");
        assert_ne!(site_key("process/1", 0), site_key("process/1", 1));
        assert_ne!(site_key("process/1", 0), site_key("other/1", 0));
    }
}

/// Closed scalar direct-call evidence, NOT a complete dependency manifest.
/// Facts and the declared lower bound are emitted in a single JSON object.
/// Do not infer interface/implementation/analysis fingerprints from these.
pub fn dependency_evidence(records: &[FnRecord], ctx: &FactsContext<'_>) -> Result<String, &'static str> {
    use std::collections::BTreeMap;
    if ctx.rejected.is_some() || records.is_empty() || records.len() > 4096 {
        return Err("dependency evidence requires a nonempty accepted unit");
    }
    let mut ids=BTreeSet::new();
    let mut by_index=BTreeMap::new();
    let scalar=|s:&str|matches!(s,"int"|"bool"|"void");
    for r in records {
        if r.owner!="top" || r.suspends || r.rejected.is_some() || !r.ix.gaps.is_empty()
            || !r.ix.field_refs.is_empty() || !scalar(&r.ret)
            || r.qname.is_empty() || r.qname.len()>128
            || !r.qname.bytes().enumerate().all(|(i,b)|b==b'_' || b.is_ascii_alphabetic() || (i>0 && b.is_ascii_digit()))
            || r.ix.bindings.iter().any(|b|!scalar(&b.ty) || b.ty=="void" || !matches!(b.role,"param"|"local"))
        {
            return Err("unsupported closed scalar dependency evidence profile");
        }
        let id=format!("{}/{}",r.qname,r.arity);
        if !ids.insert(id.clone()) || by_index.insert(r.index,id).is_some() {
            return Err("ambiguous dependency declaration identity");
        }
    }
    let mut edges=BTreeSet::new();
    for r in records {
        let owner=by_index.get(&r.index).ok_or("missing declaration")?;
        for call in &r.ix.calls {
            let Callee::Func(index)=&call.callee else {
                return Err("dependency evidence requires checker-resolved local direct calls");
            };
            let target=by_index.get(index).ok_or("unrecorded dependency target")?;
            edges.insert((owner.clone(),target.clone()));
            if edges.len()>200000 { return Err("dependency edge budget exceeded"); }
        }
    }
    let facts=facts_lines(records,ctx);
    if facts.len()>16*1024*1024 { return Err("fact stream budget exceeded"); }
    let digest=crate::sha256::hex_digest(facts.as_bytes());
    let nodes=ids.iter().map(|id|esc(id)).collect::<Vec<_>>().join(",");
    let links=edges.iter().map(|(a,b)|format!("[{},{}]",esc(a),esc(b))).collect::<Vec<_>>().join(",");
    Ok(format!(r#"{{"schema":"atto-index-dependency-evidence-v1","unit":{},"source_sha256":{},"facts_sha256":{},"facts_jsonl":{},"declarations":[{}],"direct_calls":[{}],"dependency_complete":false}}"#,
        esc(ctx.unit),esc(ctx.source_sha256),esc(&digest),esc(&facts),nodes,links))
}

#[cfg(test)]
mod dependency_evidence_tests {
    use super::*;
    #[test]
    fn direct_edges_and_unsupported_profiles() {
        let pos=Pos{line:1,col:1};
        let record=|index,name:&str|FnRecord{index,qname:name.into(),arity:0,owner:"top".into(),pos,
            ret:"int".into(),suspends:false,rejected:None,ix:FnIx::new()};
        let mut a=record(0,"a");let b=record(1,"b");
        a.ix.call(Callee::Func(1),pos,vec![],vec![]);
        let ctx=FactsContext{unit:"src/a.atto",source:"",source_sha256:"test",compiler:"test",
            compiler_version:"test",compiler_git_sha:None,rejected:None, library: false};
        let evidence=dependency_evidence(&[a.clone(),b.clone()],&ctx).unwrap();
        assert!(evidence.contains(r#""direct_calls":[["a/0","b/0"]]"#));
        assert!(evidence.contains(r#""dependency_complete":false"#));
        assert!(dependency_evidence(&[a.clone()],&ctx).is_err());
        a.ix.call(Callee::Named("b".into()),pos,vec![],vec![]);
        assert!(dependency_evidence(&[a,b],&ctx).is_err());
        assert!(dependency_evidence(&[record(0,"a"),record(1,"a")],&ctx).is_err());
    }
}

#[cfg(test)]
mod arithmetic_diagnostic_tests {
    use super::*;

    #[test]
    fn checked_arithmetic_reports_expression_positions_and_excludes_floats() {
        let source = "fnc scale(int x): int {\n return (x + 1) * 2;\n}\nfnc main(): int { return scale(2); }";
        let program = crate::parser::Parser::new(crate::lexer::lex(source).unwrap())
            .parse_program().unwrap();
        begin();
        let checked = crate::check::check(&program);
        let records = finish();
        checked.unwrap();
        let facts = facts_lines(&records, &FactsContext {
            unit: "main.atto", source, source_sha256: &crate::sha256::hex_digest(source.as_bytes()),
            compiler: "atto-source.rs", compiler_version: "test", compiler_git_sha: None, rejected: None, library: false,
        });
        assert_eq!(facts.matches("E_INT_OVERFLOW").count(), 2, "{facts}");
        // Parentheses anchor the inner expression at its opening delimiter.
        assert!(facts.contains(r#""line":2,"col":9,"code":"E_INT_OVERFLOW""#), "{facts}");
        assert!(facts.contains(r#""line":2,"col":17,"code":"E_INT_OVERFLOW""#), "{facts}");
        assert!(facts.contains(r#""sites":[]"#));

        let float = "fnc main(): int { val y = 2.0 + 3.0; return 1; }";
        let program = crate::parser::Parser::new(crate::lexer::lex(float).unwrap())
            .parse_program().unwrap();
        begin();
        let checked = crate::check::check(&program);
        let records = finish();
        checked.unwrap();
        assert!(records.iter().all(|r| r.ix.overflow_sites.is_empty()));
    }
}
