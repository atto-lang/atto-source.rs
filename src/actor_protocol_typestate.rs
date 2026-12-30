//! AttoLang actor-protocol source preflight (static only; NO guest runtime).
//!
//! Protocols refine ordinary actors, never create another actor kind. This pass
//! runs before actor / mailbox lowering and never emits a fake Wasm result.
//! The deliberately narrow flow subset proves sequential affine handles; all
//! other protocol source fails closed until CFG/borrow/runtime integration.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type R<T> = Result<T, Diagnostic>;
const MAX_STATES: usize = 64;
const MAX_TRANSITIONS: usize = 256;
const MAX_STEPS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Unary(String),
    Stream(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub from: String,
    pub message: String,
    pub to: String,
    pub response: Response,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Protocol {
    pub name: String,
    pub initial: String,
    pub states: BTreeSet<String>,
    pub terminal: BTreeSet<String>,
    pub transitions: Vec<Transition>,
    pub pos: Pos,
}
#[derive(Clone, Debug, Default)]
pub struct ProtocolIndex {
    pub protocols: BTreeMap<String, Protocol>,
    pub actors: BTreeMap<String, String>,
    pub completed_handles: usize,
    session_steps: Vec<SessionStep>,
}

impl ProtocolIndex {
    /// Source-checked operations in the order accepted by the sequential pass.
    /// This plan contains no runtime capabilities or payload lowering.
    pub fn session_steps(&self) -> &[SessionStep] {
        &self.session_steps
    }
}

/// Identity of a spawn site within this checked source plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionSite(usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStep {
    pub site: SessionSite,
    pub pos: Pos,
    pub operation: SessionOperation,
    /// Source-local operand names; not runtime identities or capabilities.
    pub bindings: SessionBindings,
    /// Checked scalar argument syntax in source order, not resolved types or values.
    pub arguments: Vec<SessionArgument>,
}

/// Retain the original scalar token and location for later typed lowering.
/// In particular, an identifier is unresolved and must never be treated as a capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionArgument {
    pub token: Tok,
    pub pos: Pos,
}

/// Operand names for eventual typed lowering. "_" in the reply binder is
/// a payload discard, never an authority discard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionBindings {
    Spawn { handle: String },
    Call { handle: String, ticket: String },
    Await { ticket: String, reply: String, successor: String },
    Complete { handle: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOperation {
    Spawn {
        actor: String,
        initial: ScopedState,
    },
    Call {
        message: String,
        states: Vec<ScopedState>,
    },
    Await {
        reply: String,
        successors: Vec<ScopedState>,
    },
    Complete {
        states: Vec<ScopedState>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendProof {
    pub response: Response,
    pub next_states: Vec<String>,
}


/// Compilation-unit-local nominal identity. Package/module resolution is
/// intentionally deferred; these descriptors are not runtime authority.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScopedState {
    protocol: String,
    state: String,
}
impl ScopedState {
    pub fn protocol(&self) -> &str { &self.protocol }
    pub fn name(&self) -> &str { &self.state }
}
/// Compiler-local state-indexed transition result, not an executable handle.
/// Package-qualified identities and actual type/borrow checking remain gated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSendProof {
    pub response: Response,
    pub next_states: Vec<ScopedState>,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionNode {
    State(ScopedState),
    Pending { from: ScopedState, message: String },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionDirection { Send, Receive }
impl SessionDirection {
    fn dual(self) -> Self {
        match self { Self::Send => Self::Receive, Self::Receive => Self::Send }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SessionEdge {
    pub from: SessionNode,
    pub direction: SessionDirection,
    pub message: String,
    pub to: SessionNode,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnarySessionGraph {
    pub initial: SessionNode,
    pub terminals: BTreeSet<SessionNode>,
    pub edges: Vec<SessionEdge>,
}
impl UnarySessionGraph {
    pub fn dual(&self) -> Self {
        let mut result = self.clone();
        for edge in &mut result.edges { edge.direction = edge.direction.dual(); }
        result.edges.sort();
        result
    }
}
impl Protocol {
    /// Elaborate only the unary pilot into client request/reply edges.
    /// Streaming graphs require distinct demand/EOF semantics and are not
    /// silently reduced to unary graphs. No guest lowering consumes this yet.
    pub fn unary_session_graph(&self) -> R<UnarySessionGraph> {
        validate_protocol(self)?;
        if self.states.len() > MAX_STATES || self.transitions.len() > MAX_TRANSITIONS {
            return Err(Diagnostic::new(self.pos, "E_PROTOCOL_BUDGET", "protocol graph exceeds budget"));
        }
        let state = |s: &str| ScopedState { protocol: self.name.clone(), state: s.into() };
        let mut seen = BTreeSet::new();
        let mut responses = BTreeMap::new();
        let mut edges = Vec::new();
        for t in &self.transitions {
            if !seen.insert((&t.from, &t.message)) {
                return Err(Diagnostic::new(self.pos, "E_PROTOCOL_DUPLICATE", "duplicate state/message edge"));
            }
            let Response::Unary(reply) = &t.response else {
                return Err(Diagnostic::new(self.pos, "E_PROTOCOL_REPLY_MISMATCH", "unary session graph cannot represent streaming response"));
            };
            if let Some(old) = responses.insert(&t.message, reply) {
                if old != reply {
                    return Err(Diagnostic::new(self.pos, "E_PROTOCOL_REPLY_MISMATCH", "request has inconsistent nominal reply names"));
                }
            }
            let source = state(&t.from);
            let pending = SessionNode::Pending { from: source.clone(), message: t.message.clone() };
            edges.push(SessionEdge { from: SessionNode::State(source), direction: SessionDirection::Send, message: t.message.clone(), to: pending.clone() });
            edges.push(SessionEdge { from: pending, direction: SessionDirection::Receive, message: reply.clone(), to: SessionNode::State(state(&t.to)) });
        }
        edges.sort();
        Ok(UnarySessionGraph {
            initial: SessionNode::State(state(&self.initial)),
            terminals: self.terminal.iter().map(|s| SessionNode::State(state(s))).collect(),
            edges,
        })
    }
}

fn at(t: &[Token], i: usize) -> Option<&Tok> { t.get(i).map(|v| &v.tok) }
fn word(t: &[Token], i: usize, w: &str) -> bool {
    matches!(at(t, i), Some(Tok::Ident(v)) if v == w)
}
fn err(t: &[Token], i: usize, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(t.get(i).map_or(Pos::default(), |v| v.pos), code, message)
}
fn name(t: &[Token], i: &mut usize) -> R<String> {
    match at(t, *i) {
        Some(Tok::Ident(v)) if v.len() <= 96 &&
            !crate::parser::is_reserved(v) &&
            !matches!(v.as_str(),
                "protocol" | "state" | "initial" | "terminal" |
                "on" | "replies" | "streams") &&
            v.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') &&
            v.chars().all(|c| c.is_alphanumeric() || c == '_') => {
            *i += 1;
            Ok(v.clone())
        }
        _ => Err(err(t, *i, "E_PROTOCOL_SYNTAX", "expected protocol identifier")),
    }
}
fn require_word(t: &[Token], i: &mut usize, expected: &str) -> R<()> {
    if word(t, *i, expected) { *i += 1; Ok(()) }
    else { Err(err(t, *i, "E_PROTOCOL_SYNTAX", format!("expected '{expected}'"))) }
}
fn require_tok(t: &[Token], i: &mut usize, expected: Tok) -> R<()> {
    if at(t, *i) == Some(&expected) { *i += 1; Ok(()) }
    else { Err(err(t, *i, "E_PROTOCOL_SYNTAX", "missing protocol delimiter")) }
}
fn group_end(t: &[Token], open: usize) -> R<usize> {
    if at(t, open) != Some(&Tok::LParen) {
        return Err(err(t, open, "E_PROTOCOL_SYNTAX", "expected '('"));
    }
    let mut depth = 0_usize;
    for (i, token) in t.iter().enumerate().skip(open) {
        match token.tok {
            Tok::LParen => { depth += 1; if depth > 64 {
                return Err(err(t, i, "E_PROTOCOL_BUDGET", "call nesting exceeds budget"));
            }}
            Tok::RParen => { depth -= 1; if depth == 0 { return Ok(i); } }
            Tok::Eof => break,
            _ => {}
        }
    }
    Err(err(t, open, "E_PROTOCOL_SYNTAX", "unterminated call"))
}
/// This restricted preflight cannot prove effects in arbitrary argument
/// expressions. Only already-evaluated bare names and scalar literals are
/// admissible; no nested calls, accessors, lambdas or protocol authorities.
fn check_payload(t: &[Token], open: usize, close: usize,
                 protected: &BTreeSet<String>) -> R<Vec<SessionArgument>> {
    let mut arguments = Vec::new();
    let mut need_value = true;
    for i in open+1..close {
        let item = at(t, i);
        if need_value {
            match item {
                Some(Tok::Ident(v)) if protected.contains(v) =>
                    return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                        "protocol authority cannot be embedded in an argument")),
                Some(Tok::Ident(v)) if !crate::parser::is_reserved(v) ||
                    matches!(v.as_str(), "true" | "false" | "null") => {},
                Some(Tok::Int(_)) | Some(Tok::Float(_)) | Some(Tok::Str(_)) => {},
                _ => return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                    "stateful call arguments require proven effect-free scalar values")),
            }
            arguments.push(SessionArgument { token: t[i].tok.clone(), pos: t[i].pos });
            need_value = false;
        } else if item == Some(&Tok::Comma) {
            need_value = true;
        } else {
            return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                "stateful call argument expressions require typed/effect CFG proof"));
        }
    }
    if need_value && close > open + 1 {
        return Err(err(t, close, "E_PROTOCOL_SYNTAX",
            "empty or trailing protocol argument"));
    }
    Ok(arguments)
}

fn parse_protocol(t: &[Token], start: usize) -> R<(Protocol, usize)> {
    let mut i = start;
    if word(t, i, "pub") { i += 1; }
    require_word(t, &mut i, "define")?;
    if word(t, i, "pub") { i += 1; }
    require_word(t, &mut i, "protocol")?;
    let protocol_name = name(t, &mut i)?;
    // Optional client-perspective message inventory, not a chronological trace.
    // Legacy headerless graphs retain their existing interpretation.
    let mut sends = BTreeSet::new();
    let mut receives = BTreeSet::new();
    let header_start = i;
    while word(t, i, "sends") || word(t, i, "receives") {
        let outgoing = word(t, i, "sends");
        i += 1;
        // Each direction accepts a comma-separated inventory, or repeated
        // directional clauses for compatibility with the earlier proposal.
        loop {
            let pos = i;
            let message = name(t, &mut i)?;
            if matches!(message.as_str(), "sends" | "receives") {
                return Err(err(t, pos, "E_PROTOCOL_SYNTAX", "expected message name after direction"));
            }
            let inventory = if outgoing { &mut sends } else { &mut receives };
            if !inventory.insert(message) {
                return Err(err(t, pos, "E_PROTOCOL_DUPLICATE", "duplicate protocol header message"));
            }
            if sends.len() + receives.len() > 2 * MAX_TRANSITIONS {
                return Err(err(t, pos, "E_PROTOCOL_BUDGET", "protocol header exceeds message budget"));
            }
            if at(t, i) != Some(&Tok::Comma) { break; }
            i += 1;
        }
        if at(t, i) == Some(&Tok::Semi) { i += 1; }
    }
    let has_header = i != header_start;
    require_word(t, &mut i, "as")?;
    let mut initial = None;
    let mut states = BTreeSet::new();
    let mut terminal = BTreeSet::new();
    let mut transitions = Vec::new();
    while i < t.len() && !word(t, i, "end") {
        if word(t, i, "initial") {
            let pos = i; i += 1;
            let state = name(t, &mut i)?;
            if initial.replace(state).is_some() {
                return Err(err(t, pos, "E_PROTOCOL_DUPLICATE", "duplicate initial state"));
            }
        } else if word(t, i, "terminal") {
            let pos = i; i += 1;
            require_word(t, &mut i, "state")?;
            let state = name(t, &mut i)?;
            if !states.insert(state.clone()) {
                return Err(err(t, pos, "E_PROTOCOL_DUPLICATE", "duplicate protocol state"));
            }
            terminal.insert(state);
            if states.len() > MAX_STATES {
                return Err(err(t, pos, "E_PROTOCOL_BUDGET", "too many protocol states"));
            }
        } else if word(t, i, "state") {
            i += 1;
            let state = name(t, &mut i)?;
            if !states.insert(state.clone()) {
                return Err(err(t, i, "E_PROTOCOL_DUPLICATE", "duplicate protocol state"));
            }
            if states.len() > MAX_STATES {
                return Err(err(t, i, "E_PROTOCOL_BUDGET", "too many protocol states"));
            }
            require_word(t, &mut i, "as")?;
            if word(t, i, "terminal") {
                i += 1;
                if at(t, i) == Some(&Tok::Semi) { i += 1; }
                if !word(t, i, "end") {
                    return Err(err(t, i, "E_PROTOCOL_STATE",
                        "terminal state must contain only its terminal marker"));
                }
                terminal.insert(state.clone());
            }
            while i < t.len() && !word(t, i, "end") {
                if word(t, i, "terminal") {
                    return Err(err(t, i, "E_PROTOCOL_STATE",
                        "terminal marker must be the sole item of a state"));
                }
                require_word(t, &mut i, "on")?;
                let message = name(t, &mut i)?;
                if at(t, i) == Some(&Tok::LParen) {
                    i = group_end(t, i)? + 1;
                }
                require_tok(t, &mut i, Tok::Arrow)?;
                let to = name(t, &mut i)?;
                let response = if word(t, i, "replies") {
                    i += 1;
                    Response::Unary(name(t, &mut i)?)
                } else if word(t, i, "streams") {
                    i += 1;
                    Response::Stream(name(t, &mut i)?)
                } else {
                    return Err(err(t, i, "E_PROTOCOL_REPLY_REQUIRED",
                        "transition must declare replies or streams"));
                };
                if transitions.iter().any(|r: &Transition| r.from == state && r.message == message) {
                    return Err(err(t, i, "E_PROTOCOL_DUPLICATE",
                        "duplicate state/message transition"));
                }
                transitions.push(Transition {from:state.clone(), message, to, response});
                if transitions.len() > MAX_TRANSITIONS {
                    return Err(err(t, i, "E_PROTOCOL_BUDGET", "too many transitions"));
                }
                if at(t, i) == Some(&Tok::Semi) { i += 1; }
            }
            require_word(t, &mut i, "end")?;
        } else {
            return Err(err(t, i, "E_PROTOCOL_SYNTAX", "invalid item in protocol declaration"));
        }
        if at(t, i) == Some(&Tok::Semi) { i += 1; }
    }
    require_word(t, &mut i, "end")?;
    if at(t, i) == Some(&Tok::Semi) { i += 1; }
    let initial = initial.ok_or_else(|| err(t, start, "E_PROTOCOL_SYNTAX", "missing initial state"))?;
    let protocol = Protocol {
        name:protocol_name, initial, states, terminal, transitions,
        pos:t[start].pos
    };
    validate_protocol(&protocol)?;
    if has_header {
        // A stream's declared element name is its receive inventory entry;
        // stream vs unary cardinality remains checked by the graph.
        let graph_sends: BTreeSet<_> = protocol.transitions.iter()
            .map(|rule| rule.message.clone()).collect();
        let graph_receives: BTreeSet<_> = protocol.transitions.iter()
            .map(|rule| match &rule.response {
                Response::Unary(name) | Response::Stream(name) => name.clone(),
            }).collect();
        if sends != graph_sends || receives != graph_receives {
            return Err(err(t, header_start, "E_PROTOCOL_HEADER_MISMATCH",
                "sends/receives inventory must exactly match client request/reply graph"));
        }
    }
    Ok((protocol, i))
}
fn validate_protocol(p: &Protocol) -> R<()> {
    let diagnostic = |code: &'static str, message: &'static str| Diagnostic::new(p.pos, code, message);
    if !p.states.contains(&p.initial) || p.terminal.is_empty() ||
        p.terminal.iter().any(|s| !p.states.contains(s)) {
        return Err(diagnostic("E_PROTOCOL_STATE", "initial or terminal state is undeclared"));
    }
    if p.terminal.contains(&p.initial) {
        return Err(diagnostic("E_PROTOCOL_STATE", "initial state is terminal"));
    }
    if p.transitions.is_empty() {
        return Err(diagnostic("E_PROTOCOL_STATE", "protocol has no transitions"));
    }
    for transition in &p.transitions {
        if !p.states.contains(&transition.from) || !p.states.contains(&transition.to) {
            return Err(diagnostic("E_PROTOCOL_STATE", "transition has undeclared state"));
        }
        if p.terminal.contains(&transition.from) {
            return Err(diagnostic("E_PROTOCOL_STATE", "terminal state cannot send protocol messages"));
        }
    }
    let mut reachable = BTreeSet::from([p.initial.clone()]);
    let mut todo = VecDeque::new();
    todo.push_back(p.initial.clone());
    while let Some(state) = todo.pop_front() {
        for rule in p.transitions.iter().filter(|r| r.from == state) {
            if reachable.insert(rule.to.clone()) { todo.push_back(rule.to.clone()); }
        }
    }
    if reachable != p.states {
        return Err(diagnostic("E_PROTOCOL_STATE", "unreachable protocol state"));
    }
    let mut can_finish = p.terminal.clone();
    let mut changed = true;
    while changed {
        changed = false;
        for rule in &p.transitions {
            if can_finish.contains(&rule.to) && can_finish.insert(rule.from.clone()) {
                changed = true;
            }
        }
    }
    if can_finish != p.states {
        return Err(diagnostic("E_PROTOCOL_STATE", "state cannot reach terminal protocol state"));
    }
    Ok(())
}
impl Protocol {
    pub fn scoped_state(&self, name: &str) -> R<ScopedState> {
        if !self.states.contains(name) {
            return Err(Diagnostic::new(self.pos, "E_PROTOCOL_UNPROVEN_STATE",
                "unknown protocol-local state"));
        }
        Ok(ScopedState { protocol: self.name.clone(), state: name.into() })
    }
    pub fn check_scoped_send(&self, possible: &[ScopedState], message: &str) -> R<ScopedSendProof> {
        if possible.is_empty() || possible.len() > MAX_STATES ||
            possible.iter().any(|s| s.protocol != self.name) {
            return Err(Diagnostic::new(self.pos, "E_PROTOCOL_UNPROVEN_STATE",
                "state proof belongs to another protocol or is unbounded"));
        }
        let names: Vec<_> = possible.iter().map(|s| s.state.clone()).collect();
        let proof = self.check_send(&names, message)?;
        let next_states = proof.next_states.iter()
            .map(|s| self.scoped_state(s)).collect::<R<Vec<_>>>()?;
        Ok(ScopedSendProof { response: proof.response, next_states })
    }
    pub fn check_send(&self, possible: &[String], message: &str) -> R<SendProof> {
        if possible.is_empty() || possible.len() > MAX_STATES {
            return Err(Diagnostic::new(self.pos, "E_PROTOCOL_UNPROVEN_STATE",
                "message requires a bounded, statically known state set"));
        }
        let mut reply = None;
        let mut next = BTreeSet::new();
        for state in possible {
            if !self.states.contains(state) {
                return Err(Diagnostic::new(self.pos, "E_PROTOCOL_UNPROVEN_STATE",
                    format!("unknown state '{state}'")));
            }
            let rule = self.transitions.iter().find(|r| r.from == *state && r.message == message)
                .ok_or_else(|| Diagnostic::new(self.pos, "E_PROTOCOL_ILLEGAL_MESSAGE_STATE",
                    format!("{message} is not permitted in state {state}")))?;
            if reply.as_ref().is_some_and(|kind| kind != &rule.response) {
                return Err(Diagnostic::new(self.pos, "E_PROTOCOL_REPLY_MISMATCH",
                    "possible states disagree on response type or cardinality"));
            }
            reply = Some(rule.response.clone());
            next.insert(rule.to.clone());
        }
        Ok(SendProof {response:reply.expect("nonempty state proof"), next_states:next.into_iter().collect()})
    }
}
fn bindings(t: &[Token], index: &mut ProtocolIndex) -> R<()> {
    let mut i = 0;
    let mut declared_actors = BTreeSet::new();
    let mut defined_actors = BTreeSet::new();
    while i < t.len() {
        let decl = i + usize::from(word(t, i, "pub"));
        if !word(t, decl, "define") && !word(t, decl, "declare") {
            i += 1; continue;
        }
        let kind_at = decl + 1 + usize::from(word(t, decl + 1, "pub"));
        let kind = match at(t, kind_at) {
            Some(Tok::Ident(kind)) => kind.as_str(),
            _ => { i += 1; continue; }
        };
        if !matches!(kind, "actor" | "class" | "struct") {
            i += 1; continue;
        }
        let actor_name = match at(t, kind_at + 1) {
            Some(Tok::Ident(name)) => name.clone(),
            _ => { i += 1; continue; }
        };
        if !word(t, kind_at + 2, "implements") {
            i += 1; continue;
        }
        let mut j = kind_at + 3;
        loop {
            let contract = name(t, &mut j)?;
            if index.protocols.contains_key(&contract) {
                if kind != "actor" {
                    return Err(err(t, kind_at, "E_PROTOCOL_IMPLEMENTATION_MISMATCH",
                        "only the existing actor kind may implement a protocol"));
                }
                if index.actors.get(&actor_name).is_some_and(|p| p != &contract) {
                    return Err(err(t, kind_at, "E_PROTOCOL_IMPLEMENTATION_MISMATCH",
                        "actor cannot bind two incompatible protocols"));
                }
                index.actors.insert(actor_name.clone(), contract);
                let declared = if word(t, decl, "define") {
                    &mut defined_actors
                } else { &mut declared_actors };
                if !declared.insert(actor_name.clone()) {
                    return Err(err(t, kind_at, "E_PROTOCOL_DUPLICATE",
                        "duplicate actor declaration or definition for this protocol"));
                }
            }
            if at(t, j) != Some(&Tok::Comma) { break; }
            j += 1;
        }
        i = j;
    }
    // A declaration does not establish any actor implementation. Without
    // a definition, spawn must never mint even a source-level state proof.
    for actor in index.actors.keys() {
        if !defined_actors.contains(actor) {
            return Err(Diagnostic::new(t.first().map_or(Pos::default(), |x| x.pos),
                "E_PROTOCOL_UNPROVEN_STATE",
                format!("protocol actor '{actor}' has only a forward declaration")));
        }
    }
    Ok(())
}
#[derive(Clone, Debug)]
struct Handle {
    site: SessionSite,
    protocol: String,
    states: Vec<ScopedState>,
}
#[derive(Clone, Debug)]
struct Pending {
    site: SessionSite,
    protocol: String,
    successor: Vec<ScopedState>,
    reply: String,
}
/// A bounded sequential proof checker for the proposal's call/await syntax.
/// It deliberately does not prove CFG joins, arbitrary methods or actual
/// mailbox processing; the compiler still rejects this feature for emission.
fn flow(t: &[Token], index: &mut ProtocolIndex) -> R<()> {
    let mut handles = BTreeMap::<String, Handle>::new();
    let mut consumed = BTreeSet::<String>::new();
    let mut settled_tickets = BTreeSet::<String>::new();
    let mut pending = BTreeMap::<String, Pending>::new();
    // A settled ticket or consumed handle name cannot be recycled as a
    // syntactic workaround for affine/replay checks.
    let mut ever_named = BTreeSet::<String>::new();
    let mut reply_names = BTreeSet::<String>::new();
    let mut completed = 0;
    // This pass is not a CFG: do not linearize branches, exception edges,
    // loops, lambda callbacks or early returns and claim success.
    let mut returned = false;
    let mut i = 0;
    while i < t.len() {
        if at(t, i) == Some(&Tok::Eof) {
            break;
        }
        if index.session_steps.len() > MAX_STEPS {
            return Err(err(t, i, "E_PROTOCOL_BUDGET", "too many protocol proof steps"));
        }
        if at(t, i) == Some(&Tok::RBrace) && (!pending.is_empty() || !handles.is_empty()) {
            return Err(err(t, i,
                if pending.is_empty() { "E_PROTOCOL_TERMINAL_INCOMPLETE" }
                else { "E_PROTOCOL_REPLY_REQUIRED" },
                "protocol authority cannot escape its enclosing source block"));
        }
        if [
            "if", "else", "elif", "elseif", "fi", "match", "switch",
            "select", "maybe", "guard", "while", "for", "loop",
            "break", "continue", "try", "catch", "finally",
            "throw", "raise", "panic", "recover", "defer", "yield",
        ].iter().any(|keyword| word(t, i, keyword)) {
            return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                "protocol source proof is linear only; CFG/exception proof is not implemented"));
        }
        if word(t, i, "return") {
            if !handles.is_empty() || !pending.is_empty() {
                return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                    "return before protocol reply settlement and terminal completion"));
            }
            returned = true;
        }
        // The recognized immutable binding below consumes its entire spawn.
        // Reaching this token directly means no owner was recorded, even
        // when every previous session has already completed.
        if word(t, i, "spawn") &&
            matches!(at(t, i+1), Some(Tok::Ident(actor)) if index.actors.contains_key(actor)) {
            return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                "protocol actor requires a standalone immutable awaited spawn binding"));
        }
        // val (reply[: ReplyType], next_handle) = await pending?;
        // Optional nominal ascription is checked against the transition
        // response type; unannotated reply type is inferred from the table.
        if (word(t, i, "val") || word(t, i, "let")) &&
            at(t, i + 1) == Some(&Tok::LParen) &&
            matches!(at(t, i + 2), Some(Tok::Ident(_)))
        {
            let shift = if at(t, i + 3) == Some(&Tok::Colon) { 2 } else { 0 };
            let typed_response = if shift == 2 {
                match at(t, i + 4) {
                    Some(Tok::Ident(v)) => Some(v.clone()),
                    _ => return Err(err(t, i + 4, "E_PROTOCOL_SYNTAX",
                        "expected nominal reply type"))
                }
            } else { None };
            if at(t, i + 3 + shift) == Some(&Tok::Comma) &&
                at(t, i + 5 + shift) == Some(&Tok::RParen) &&
                at(t, i + 6 + shift) == Some(&Tok::Assign) &&
                word(t, i + 7 + shift, "await")
            {
                let reply_name = match at(t, i + 2) {
                    Some(Tok::Ident(v)) => v.clone(),
                    _ => unreachable!(),
                };
                let next_name = match at(t, i + 4 + shift) {
                    Some(Tok::Ident(v)) => v.clone(),
                    _ => return Err(err(t, i, "E_PROTOCOL_SYNTAX", "invalid successor binder"))
                };
                let ticket_name = match at(t, i + 8 + shift) {
                    Some(Tok::Ident(v)) => v.clone(),
                    _ => return Err(err(t, i, "E_PROTOCOL_SYNTAX", "expected pending call"))
                };
                if let Some(ticket) = pending.remove(&ticket_name) {
                    if word(t, i, "let") {
                        return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                            "successor protocol handle must be immutable"));
                    }
                    if at(t, i + 9 + shift) != Some(&Tok::Question) {
                        return Err(err(t, i, "E_PROTOCOL_REPLY_REQUIRED",
                            "checked successful reply must precede next-state authority"));
                    }
                    if typed_response.as_ref().is_some_and(|declared| declared != &ticket.reply) {
                        return Err(err(t, i + 4, "E_PROTOCOL_REPLY_MISMATCH",
                            "reply binder nominal type disagrees with declared protocol response"));
                    }
                    if next_name == "_" || ever_named.contains(&next_name) ||
                        reply_names.contains(&next_name) || pending.contains_key(&next_name) {
                        return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                            "successor handle name reused"));
                    }
                    if reply_name != "_" && (reply_name == next_name ||
                        ever_named.contains(&reply_name) || !reply_names.insert(reply_name.clone())) {
                        return Err(err(t, i + 2, "E_PROTOCOL_AFFINE_HANDLE",
                            "reply payload binder must not reuse a protocol binding"));
                    }
                    // Awaiting success is not proof of execution here: this
                    // checks static syntax only; the runtime must authenticate
                    // correlation and commit before minting a successor.
                    ever_named.insert(next_name.clone());
                    settled_tickets.insert(ticket_name.clone());
                    index.session_steps.push(SessionStep {
                        site: ticket.site,
                        pos: t[i].pos,
                        arguments: Vec::new(),
                        bindings: SessionBindings::Await {
                            ticket: ticket_name,
                            reply: reply_name,
                            successor: next_name.clone(),
                        },
                        operation: SessionOperation::Await {
                            reply: ticket.reply,
                            successors: ticket.successor.clone(),
                        },
                    });
                    handles.insert(next_name, Handle {
                        site: ticket.site,
                        protocol: ticket.protocol,
                        states: ticket.successor,
                    });
                    i += 10 + shift; continue;
                } else if !pending.is_empty() {
                    return Err(err(t, i + 8 + shift, "E_PROTOCOL_REPLY_REQUIRED",
                        "awaited ticket is not the outstanding protocol reply obligation"));
                }
            }
        }
        // val h0 = await spawn Actor(args);
        if (word(t, i, "val") || word(t, i, "let")) &&
            matches!(at(t, i+1), Some(Tok::Ident(_))) &&
            at(t, i + 2) == Some(&Tok::Assign) &&
            word(t, i + 3, "await") && word(t, i + 4, "spawn")
        {
            let handle = match at(t, i+1) {Some(Tok::Ident(v)) => v.clone(), _ => unreachable!()};
            let actor = match at(t, i+5) {Some(Tok::Ident(v)) => v.clone(), _ => String::new()};
            if let Some(contract) = index.actors.get(&actor) {
                if returned {
                    return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                        "protocol authority cannot be created after an earlier return"));
                }
                if word(t, i, "let") || handle == "_" || ever_named.contains(&handle) ||
                    reply_names.contains(&handle) || pending.contains_key(&handle) {
                    return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                        "protocol handle must use a unique immutable val binding"));
                }
                if at(t, i+6) != Some(&Tok::LParen) {
                    return Err(err(t, i+6, "E_PROTOCOL_SYNTAX",
                        "protocol actor spawn requires a parenthesized constructor"));
                }
                let constructor_end = group_end(t, i+6)?;
                let arguments = check_payload(t, i+6, constructor_end, &ever_named)?;
                if i == 0 || !(matches!(at(t, i-1), Some(Tok::LBrace | Tok::Semi | Tok::ColonColon))
                    || word(t, i-1, "begin")) || at(t, constructor_end+1) != Some(&Tok::Semi) {
                    return Err(err(t, i, "E_PROTOCOL_CFG_UNSUPPORTED",
                        "protocol spawn must be a complete binding statement"));
                }
                let protocol = &index.protocols[contract];
                let initial = protocol.scoped_state(&protocol.initial)?;
                ever_named.insert(handle.clone());
                let site = SessionSite(index.session_steps.len());
                index.session_steps.push(SessionStep {
                    site,
                    pos: t[i + 4].pos,
                    arguments,
                    bindings: SessionBindings::Spawn { handle: handle.clone() },
                    operation: SessionOperation::Spawn { actor, initial: initial.clone() },
                });
                handles.insert(handle, Handle {
                    site,
                    protocol: contract.clone(),
                    states: vec![initial],
                });
                i = constructor_end + 1; continue;
            }
        }
        // val pending = handle.call(Message(args));
        if (word(t, i, "val") || word(t, i, "let")) &&
            matches!(at(t, i+1), Some(Tok::Ident(_))) &&
            at(t, i+2) == Some(&Tok::Assign) &&
            matches!(at(t, i+3), Some(Tok::Ident(_))) &&
            at(t, i+4) == Some(&Tok::Dot) && word(t, i+5, "call")
        {
            let ticket = match at(t, i+1) {Some(Tok::Ident(v)) => v.clone(), _ => unreachable!()};
            let handle_name = match at(t, i+3) {Some(Tok::Ident(v)) => v.clone(), _ => unreachable!()};
            if consumed.contains(&handle_name) {
                return Err(err(t, i+3, "E_PROTOCOL_AFFINE_HANDLE", "consumed protocol handle reused"));
            }
            if let Some(handle) = handles.remove(&handle_name) {
                if word(t, i, "let") || ticket == "_" || ever_named.contains(&ticket) ||
                    reply_names.contains(&ticket) || pending.contains_key(&ticket) {
                    return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                        "pending call must have a fresh immutable val binding"));
                }
                if at(t, i+6) != Some(&Tok::LParen) || !matches!(at(t, i+7), Some(Tok::Ident(_))) {
                    return Err(err(t, i, "E_PROTOCOL_SYNTAX", "call requires nominal message"));
                }
                let message = match at(t, i+7) {Some(Tok::Ident(v)) => v.clone(), _ => unreachable!()};
                let next = index.protocols[&handle.protocol].check_scoped_send(&handle.states, &message)
                    .map_err(|mut diagnostic| {
                        diagnostic.pos = t[i+7].pos;
                        diagnostic
                    })?;
                let Response::Unary(reply) = next.response else {
                    return Err(err(t, i+7, "E_PROTOCOL_REPLY_MISMATCH",
                        "stream transition requires an EOF-checked stream lease, not call()"));
                };
                if at(t, i+8) != Some(&Tok::LParen) {
                    return Err(err(t, i+8, "E_PROTOCOL_SYNTAX", "message must be constructed"));
                }
                let close_inner = group_end(t, i+8)?;
                let arguments = check_payload(t, i+8, close_inner, &ever_named)?;
                if at(t, close_inner+1) != Some(&Tok::RParen) {
                    return Err(err(t, close_inner+1, "E_PROTOCOL_SYNTAX",
                        "expected end of state-changing call"));
                }
                consumed.insert(handle_name.clone());
                ever_named.insert(ticket.clone());
                index.session_steps.push(SessionStep {
                    site: handle.site,
                    pos: t[i + 7].pos,
                    arguments,
                    bindings: SessionBindings::Call { handle: handle_name, ticket: ticket.clone() },
                    operation: SessionOperation::Call { message, states: handle.states },
                });
                pending.insert(ticket, Pending {
                    site: handle.site,
                    protocol: handle.protocol,
                    successor: next.next_states,
                    reply,
                });
                i = close_inner + 2; continue;
            }
        }
        // terminal_handle.complete_protocol();
        if let Some(Tok::Ident(h)) = at(t, i) {
            // A completed authority and a retired reply ticket can never be
            // mentioned again, including through return values, ordinary call
            // arguments, aliases, or lexical scopes after terminal completion.
            if settled_tickets.contains(h) {
                return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                    "settled protocol reply ticket reused"));
            }
            if consumed.contains(h) && at(t, i+1) != Some(&Tok::Dot) {
                return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE",
                    "consumed protocol authority reused"));
            }
            if at(t, i+1) == Some(&Tok::Dot) && word(t, i+2, "complete_protocol") {
                if consumed.contains(h) {
                    return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE", "consumed handle reused"));
                }
                if let Some(handle) = handles.remove(h) {
                    if handle.states.is_empty() || handle.states.iter().any(|s|
                        s.protocol != handle.protocol ||
                        !index.protocols[&handle.protocol].terminal.contains(&s.state)) {
                        return Err(err(t, i, "E_PROTOCOL_TERMINAL_INCOMPLETE",
                            "protocol completion requires a terminal state"));
                    }
                    if at(t, i+3) != Some(&Tok::LParen) || at(t, i+4) != Some(&Tok::RParen) {
                        return Err(err(t, i, "E_PROTOCOL_SYNTAX", "complete_protocol takes no arguments"));
                    }
                    consumed.insert(h.clone());
                    index.session_steps.push(SessionStep {
                        site: handle.site,
                        pos: t[i].pos,
                        arguments: Vec::new(),
                        bindings: SessionBindings::Complete { handle: h.clone() },
                        operation: SessionOperation::Complete { states: handle.states },
                    });
                    completed += 1;
                    i += 5; continue;
                }
            }
            if consumed.contains(h) && at(t, i+1) == Some(&Tok::Dot) {
                return Err(err(t, i, "E_PROTOCOL_AFFINE_HANDLE", "consumed protocol handle reused"));
            }
            if handles.contains_key(h) {
                return Err(err(t, i, "E_PROTOCOL_UNPROVEN_STATE",
                    "protocol handle used outside a checked affine call or completion"));
            }
            if pending.contains_key(h) {
                return Err(err(t, i, "E_PROTOCOL_REPLY_REQUIRED",
                    "pending protocol call used without authenticated await/result binding"));
            }
        }
        // An affine authority cannot be duplicated via a plain binding,
        // copy!, copy!!, share! or an unchecked take!/cast.
        if (word(t, i, "val") || word(t, i, "let")) &&
            at(t, i+2) == Some(&Tok::Assign) {
            // Check ownership operators in initializer position before the
            // generic linear-flow rejection, so a prohibited explicit
            // copy/share/take/borrow/ref receives its stable affine error.
            if ["copy", "share", "take", "borrow", "ref"]
                .iter().any(|op| word(t, i+3, op)) &&
                at(t, i+4) == Some(&Tok::Bang) {
                if let Some(Tok::Ident(v)) = at(t, i+5) {
                    if ever_named.contains(v) {
                        return Err(err(t, i+5, "E_PROTOCOL_AFFINE_HANDLE",
                            "protocol authority cannot be copied, shared, taken or borrowed"));
                    }
                }
            }
            if let Some(Tok::Ident(v)) = at(t, i+3) {
                if handles.contains_key(v) || consumed.contains(v) {
                    return Err(err(t, i+3, "E_PROTOCOL_AFFINE_HANDLE",
                        "protocol state authority cannot be aliased"));
                }
            }
        }
        if ["copy", "share", "take", "borrow", "ref"].iter().any(|v| word(t, i, v)) &&
            at(t, i+1) == Some(&Tok::Bang) {
            if let Some(Tok::Ident(v)) = at(t, i+2) {
                if handles.contains_key(v) || consumed.contains(v) {
                    return Err(err(t, i+2, "E_PROTOCOL_AFFINE_HANDLE",
                        "protocol handle cannot be copied, shared or forged"));
                }
            }
        }
        // The source proof has no effect inference for unknown operations
        // that can revoke a state (timers, supervisor changes, callbacks).
        // Do not let arbitrary effects sit between live affine transitions.
        if (!handles.is_empty() || !pending.is_empty()) && at(t, i) != Some(&Tok::Semi) {
            return Err(err(
                t,
                i,
                "E_PROTOCOL_CFG_UNSUPPORTED",
                "unverified operation while protocol authority/reply is live",
            ));
        }
        i += 1;
    }
    if index.session_steps.len() > MAX_STEPS {
        return Err(Diagnostic::new(t.last().map_or(Pos::default(), |x| x.pos),
            "E_PROTOCOL_BUDGET", "too many protocol proof steps"));
    }
    if !pending.is_empty() {
        return Err(Diagnostic::new(t.last().map_or(Pos::default(), |x| x.pos),
            "E_PROTOCOL_REPLY_REQUIRED", "unresolved protocol reply obligation"));
    }
    if !handles.is_empty() {
        return Err(Diagnostic::new(t.last().map_or(Pos::default(), |x| x.pos),
            "E_PROTOCOL_TERMINAL_INCOMPLETE", "live protocol handles require completion or explicit transfer"));
    }
    index.completed_handles = completed;
    Ok(())
}
/// Parse actual AttoLang tokens; validate state machines and the restricted
/// sequential call syntax. No runtime code is permitted through this gate.
pub fn inspect_tokens(t: &[Token]) -> R<Option<ProtocolIndex>> {
    // The authority type is compiler-minted only. A textual type name is
    // never evidence that a handle was authenticated, even if a protocol
    // declaration is present in the same compilation unit.
    if let Some((i, _)) = t.iter().enumerate().find(|(_, token)|
        matches!(&token.tok, Tok::Ident(name) if name == "ProtocolHandle")) {
        return Err(err(t, i, "E_PROTOCOL_UNPROVEN_STATE",
            "protocol handle cannot be constructed, cast, shared or forged in source"));
    }
    let mut index = ProtocolIndex::default();
    let mut i = 0;
    while i < t.len() {
        let protocol_header = (word(t, i, "define") &&
            (word(t, i+1, "protocol") ||
             (word(t, i+1, "pub") && word(t, i+2, "protocol")))) ||
            (word(t, i, "pub") && word(t, i+1, "define") &&
                word(t, i+2, "protocol"));
        if protocol_header {
            let (protocol, next) = parse_protocol(t, i)?;
            if index.protocols.insert(protocol.name.clone(), protocol).is_some() {
                return Err(err(t, i, "E_PROTOCOL_DUPLICATE", "duplicate protocol declaration"));
            }
            i = next;
        } else { i += 1; }
    }
    if index.protocols.is_empty() { return Ok(None); }
    bindings(t, &mut index)?;
    flow(t, &mut index)?;
    Ok(Some(index))
}
pub fn inspect_source(source: &str) -> R<Option<ProtocolIndex>> {
    inspect_tokens(&crate::lexer::lex(source)?)
}
