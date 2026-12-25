//! Bridge the actual source preflight plan to the actual host ledger.
//! Test-only, no payload lowering, scheduler, guest execution or authority API.
// Shared production source; this test exercises only part of its API.
#[allow(dead_code)]
#[path = "../src/protocol_session_ledger_v1.rs"]
mod protocol_session_ledger_v1;
use atto_compiler::actor_protocol_typestate::{inspect_source, Response, SessionBindings, SessionOperation};
use protocol_session_ledger_v1::{Ledger, Rule, Handle, Pending, Cancellation};
use std::collections::BTreeMap;
use std::sync::Arc;

const SOURCE: &str = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
type Owner = (String, Arc<Handle>);
type Ticket = (String, Arc<Pending>);
fn replay(source: &str) -> Result<usize, &'static str> {
    use SessionBindings as B;
    use SessionOperation as O;
    let index = inspect_source(source).map_err(|_| "preflight")?.ok_or("no plan")?;
    // The fixture is deliberately payload-free, unary and single-terminal.
    // Unresolved payloads must not be replaced with invented values.
    let mut ledgers = BTreeMap::new();
    for (name, p) in &index.protocols {
        if p.terminal.len() != 1 { return Err("multiple terminals"); }
        let graph = p.transitions.iter().map(|t| {
            let Response::Unary(reply) = &t.response else { return Err("stream"); };
            Ok(Rule { from: t.from.clone(), request: t.message.clone(), to: t.to.clone(), reply: reply.clone() })
        }).collect::<Result<Vec<_>, _>>()?;
        ledgers.insert(name.clone(), Ledger::new(&p.initial, p.terminal.iter().next().ok_or("terminal")?,
            16, 512, graph)?);
    }
    let mut owners: BTreeMap<usize, Owner> = BTreeMap::new();
    let mut pending: BTreeMap<usize, Ticket> = BTreeMap::new();
    // Site is opaque; resolve it to its spawn step by equality, never by names alone.
    let mut sites = Vec::new();
    let mut site_protocols = Vec::new();
    let mut completed = 0;
    for step in index.session_steps() {
        if !step.arguments.is_empty() { return Err("unresolved payload"); }
        let site = sites.iter().position(|s| *s == step.site);
        match (&step.operation, &step.bindings) {
            (O::Spawn { actor, initial }, B::Spawn { handle }) => {
                if site.is_some() || index.actors.get(actor).map(String::as_str) != Some(initial.protocol()) {
                    return Err("spawn identity");
                }
                let l = ledgers.get(initial.protocol()).ok_or("unknown protocol")?;
                let h = l.open().ok_or("open")?;
                if h.state() != initial.name() { return Err("initial state"); }
                let id = sites.len();
                sites.push(step.site);
                site_protocols.push(initial.protocol().to_owned());
                owners.insert(id, (handle.clone(), h));
            }
            (O::Call { message, states }, B::Call { handle, ticket }) => {
                let id = site.ok_or("unknown site")?;
                let protocol = &site_protocols[id];
                let l = &ledgers[protocol];
                let (binding, h) = owners.remove(&id).ok_or("no owner")?;
                if &binding != handle || states.len() != 1 || states[0].protocol() != protocol
                    || states[0].name() != h.state() || pending.contains_key(&id) { return Err("call binding"); }
                let p = l.prepare(&h, message).ok_or("prepare")?;
                // Trusted test-only admission/commit, not actual actor dispatch.
                if !l.admit(&p) || !l.commit(&p) || l.abort(&h) { return Err("call authority"); }
                pending.insert(id, (ticket.clone(), p));
            }
            (O::Await { reply, successors }, B::Await { ticket, successor, .. }) => {
                let id = site.ok_or("unknown site")?;
                let protocol = &site_protocols[id];
                let l = &ledgers[protocol];
                let (binding, p) = pending.remove(&id).ok_or("no pending")?;
                if &binding != ticket || successors.len() != 1 || successors[0].protocol() != protocol {
                    return Err("await binding");
                }
                if l.reply(&p, "").is_some() { return Err("invalid reply admitted"); }
                let h = l.reply(&p, reply).ok_or("reply")?;
                if h.state() != successors[0].name() || l.reply(&p, reply).is_some()
                    || l.cancel_outcome(&p) != Cancellation::Rejected || owners.contains_key(&id) {
                    return Err("reply authority");
                }
                owners.insert(id, (successor.clone(), h));
            }
            (O::Complete { states }, B::Complete { handle }) => {
                let id = site.ok_or("unknown site")?;
                let protocol = &site_protocols[id];
                let l = &ledgers[protocol];
                let (binding, h) = owners.remove(&id).ok_or("no owner")?;
                if &binding != handle || states.len() != 1 || states[0].protocol() != protocol
                    || h.state() != states[0].name() || !l.complete(&h) || l.complete(&h) {
                    return Err("terminal authority");
                }
                completed += 1;
            }
            _ => return Err("operation binding mismatch"),
        }
    }
    if !owners.is_empty() || !pending.is_empty() || completed != index.completed_handles {
        return Err("outstanding source authority");
    }
    // Prove all logical capacity is returned in this host replay.
    for l in ledgers.values() {
        let hs = (0..16).map(|_| l.open().ok_or("capacity leak")).collect::<Result<Vec<_>, _>>()?;
        if l.open().is_some() || !hs.iter().all(|h| l.abort(h)) { return Err("capacity accounting"); }
    }
    Ok(completed)
}
#[test]
fn actual_source_plan_replays_on_host_ledger() {
    assert_eq!(replay(SOURCE), Ok(1));
    let legacy = include_str!("fixtures/actor-protocol-typestate-v1/file-session-legacy-equivalent.atto");
    assert_eq!(replay(legacy), Ok(1));
}
#[test]
fn interleaved_spawns_keep_distinct_authority() {
    let declarations = SOURCE.split_once("pub fnc main").unwrap().0;
    let src = format!("{declarations}{}", r#"
        pub fnc main(): int {
            val left = await spawn FileServer();
            val right = await spawn FileServer();
            val l = left.call(OpenFile());
            val r = right.call(OpenFile());
            val (_, ro) = await r?;
            val (_, lo) = await l?;
            val lc = lo.call(CloseFile());
            val rc = ro.call(CloseFile());
            val (_, rf) = await rc?;
            val (_, lf) = await lc?;
            lf.complete_protocol();
            rf.complete_protocol();
            return 0;
        }
    "#);
    assert_eq!(replay(&src), Ok(2));
}
#[test]
fn unsupported_inputs_are_not_fabricated() {
    assert_eq!(replay(&SOURCE.replace("OpenFile());", "OpenFile(42));")), Err("unresolved payload"));
    let bad = include_str!("fixtures/actor-protocol-typestate-v1/file-session-read-before-open.atto");
    assert_eq!(replay(bad), Err("preflight"));
    let bad = include_str!("fixtures/actor-protocol-typestate-v1/file-session-consumed-handle.atto");
    assert_eq!(replay(bad), Err("preflight"));
}
