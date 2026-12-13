//! Source-derived unary operation metadata for a future lowering pass.
//! No payload typing, CFG/effect proof, runtime capabilities or guest emission.
use crate::actor_protocol_typestate::{inspect_source, Response, ScopedState, SessionBindings, SessionOperation, SessionSite};
use crate::diag::{Diagnostic, Pos};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub from: ScopedState,
    pub request: String,
    pub reply: String,
    pub to: ScopedState,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Obligation {
    Owner { site: usize, binding: String },
    Pending { site: usize, binding: String },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure { Error, Timeout, Cancel, SpawnDenied, CallNotStarted, CallRetired, CallPreparedFailure }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureEdge {
    pub outcome: Failure,
    // All outstanding authority at the await boundary, including its ticket.
    // These are obligations, not an instruction to refund physical resources.
    pub obligations: Vec<Obligation>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Spawn { actor: String, initial: ScopedState, handle: String },
    Call { edge: Edge, handle: String, ticket: String },
    Await { edge: Edge, ticket: String, reply: String, successor: String,
        failures: [FailureEdge; 3] },
    Complete { state: ScopedState, handle: String },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub site: usize,
    pub pos: Pos,
    pub operation: Operation,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan { steps: Vec<Step> }
impl Plan {
    pub fn steps(&self) -> &[Step] { &self.steps }
}
enum Live {
    Owner { binding: String, state: ScopedState },
    Pending { binding: String, edge: Edge },
}
fn unsupported(pos: Pos, why: &'static str) -> Diagnostic {
    Diagnostic::new(pos, "E_PROTOCOL_UNARY_PLAN_UNSUPPORTED", why)
}
/// Re-derive graph edges and affine identities from actual source, not a caller's
/// claimed plan. Restricted to zero-argument, single-state unary steps.
/// A successful result must never bypass the existing runtime denial.
pub fn inspect(source: &str) -> Result<Option<Plan>, Diagnostic> {
    let Some(index) = inspect_source(source)? else { return Ok(None); };
    let mut sites: Vec<SessionSite> = Vec::new();
    let mut live = BTreeMap::<usize, Live>::new();
    let mut steps = Vec::new();
    let mut completed = 0;
    for s in index.session_steps() {
        let bad = |why| unsupported(s.pos, why);
        if !s.arguments.is_empty() { return Err(bad("payload resolution required")); }
        let site = sites.iter().position(|v| *v == s.site);
        let (id, operation) = match (&s.operation, &s.bindings) {
            (SessionOperation::Spawn { actor, initial }, SessionBindings::Spawn { handle }) => {
                let protocol = index.protocols.get(initial.protocol()).ok_or_else(|| bad("unknown protocol"))?;
                if site.is_some() || index.actors.get(actor).map(String::as_str) != Some(initial.protocol())
                    || protocol.initial != initial.name() {
                    return Err(bad("spawn provenance mismatch"));
                }
                let id = sites.len();
                sites.push(s.site);
                live.insert(id, Live::Owner { binding: handle.clone(), state: initial.clone() });
                (id, Operation::Spawn { actor: actor.clone(), initial: initial.clone(), handle: handle.clone() })
            }
            (SessionOperation::Call { message, states }, SessionBindings::Call { handle, ticket }) => {
                let id = site.ok_or_else(|| bad("unknown site"))?;
                let Some(Live::Owner { binding, state }) = live.remove(&id) else {
                    return Err(bad("missing owner"));
                };
                if &binding != handle || states.as_slice() != std::slice::from_ref(&state) {
                    return Err(bad("owner binding or singleton state mismatch"));
                }
                let p = index.protocols.get(state.protocol()).ok_or_else(|| bad("unknown protocol"))?;
                let proof = p.check_scoped_send(std::slice::from_ref(&state), message)?;
                let Response::Unary(reply) = proof.response else { return Err(bad("stream lowering required")); };
                let [to] = proof.next_states.as_slice() else { return Err(bad("non-singleton successor")); };
                let edge = Edge { from: state, request: message.clone(), reply, to: to.clone() };
                live.insert(id, Live::Pending { binding: ticket.clone(), edge: edge.clone() });
                (id, Operation::Call { edge, handle: handle.clone(), ticket: ticket.clone() })
            }
            (SessionOperation::Await { reply, successors }, SessionBindings::Await { ticket, reply: binder, successor }) => {
                let id = site.ok_or_else(|| bad("unknown site"))?;
                let obligations: Vec<_> = live.iter().map(|(&site, value)| match value {
                    Live::Owner { binding, .. } => Obligation::Owner { site, binding: binding.clone() },
                    Live::Pending { binding, .. } => Obligation::Pending { site, binding: binding.clone() },
                }).collect();
                let Some(Live::Pending { binding, edge }) = live.remove(&id) else {
                    return Err(bad("missing pending ticket"));
                };
                if &binding != ticket || &edge.reply != reply || successors.as_slice() != std::slice::from_ref(&edge.to) {
                    return Err(bad("reply or successor mismatch"));
                }
                let failures = [Failure::Error, Failure::Timeout, Failure::Cancel].map(|outcome|
                    FailureEdge { outcome, obligations: obligations.clone() });
                // Only the checked success path has a successor owner. Failure
                // edges carry cleanup obligations, not a synthesized successor.
                live.insert(id, Live::Owner { binding: successor.clone(), state: edge.to.clone() });
                (id, Operation::Await { edge, ticket: ticket.clone(), reply: binder.clone(),
                    successor: successor.clone(), failures })
            }
            (SessionOperation::Complete { states }, SessionBindings::Complete { handle }) => {
                let id = site.ok_or_else(|| bad("unknown site"))?;
                let Some(Live::Owner { binding, state }) = live.remove(&id) else {
                    return Err(bad("missing terminal owner"));
                };
                let p = index.protocols.get(state.protocol()).ok_or_else(|| bad("unknown protocol"))?;
                if &binding != handle || states.as_slice() != std::slice::from_ref(&state)
                    || !p.terminal.contains(state.name()) { return Err(bad("nonterminal completion")); }
                completed += 1;
                (id, Operation::Complete { state, handle: handle.clone() })
            }
            _ => return Err(bad("operation binding mismatch")),
        };
        steps.push(Step { site: id, pos: s.pos, operation });
    }
    if !live.is_empty() || completed != index.completed_handles {
        return Err(unsupported(Pos::default(), "unsettled source obligations"));
    }
    Ok(Some(Plan { steps }))
}
