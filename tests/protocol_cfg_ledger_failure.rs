//! Replay verified projected CFG exits against the actual logical host ledger.
//! No runtime scheduler, physical refund, or compiled guest claims.
// Shared production source; this test exercises only part of its API.
#[allow(dead_code)]
#[path = "../src/protocol_session_ledger_v1.rs"]
mod protocol_session_ledger_v1;
use atto_compiler::actor_protocol_typestate::{inspect_source, Response};
use atto_compiler::protocol_unary_plan_v1::{inspect, Failure, Obligation, Operation};
use atto_compiler::protocol_unary_cfg_v1::{lower, verify, Block};
use atto_compiler::protocol_settlement_ir_v1::{self as settlement, Instruction};
use protocol_session_ledger_v1::{AwaitSettlement, Cancellation, ClaimReply, Handle, Ledger, Pending, Preparation, Rule, StageReply};
use std::{collections::BTreeMap, sync::Arc};
const SOURCE: &str = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
enum Live {
    Owner(String, Arc<Handle>),
    Pending(String, Arc<Pending>, String),
}
fn pair() -> String {
    format!("{}{}", SOURCE.split_once("pub fnc main").unwrap().0, r#"
        pub fnc main(): int {
            val left = await spawn FileServer();
            val right = await spawn FileServer();
            val l = left.call(OpenFile());
            val r = right.call(OpenFile());
            val (_, ro) = await r?;
            val (_, lo) = await l?;
            val lc = lo.call(CloseFile());
            val (_, lf) = await lc?;
            lf.complete_protocol();
            val rc = ro.call(CloseFile());
            val (_, rf) = await rc?;
            rf.complete_protocol();
            return 0;
        }
    "#)
}
fn replay(source: &str, target: usize, outcome: Failure, phases: &[usize], reverse: bool, race: bool, arbiter: bool) {
    let index = inspect_source(source).unwrap().unwrap();
    let p = inspect(source).unwrap().unwrap();
    let cfg = lower(&p).unwrap();
    verify(&p, &cfg).unwrap();
    let protocol = &index.protocols["FileSession"];
    let graph = protocol.transitions.iter().map(|t| {
        let Response::Unary(reply) = &t.response else { panic!("not unary"); };
        Rule { from: t.from.clone(), request: t.message.clone(), to: t.to.clone(), reply: reply.clone() }
    }).collect();
    let limit = if outcome == Failure::CallRetired { 3 } else { 512 };
    let ledger = Ledger::new(&protocol.initial, "Closed", 3, limit, graph).unwrap();
    // Unrelated host authority, not part of the source plan's cleanup set.
    let sentinel = ledger.open().unwrap();
    let mut live = BTreeMap::new();
    let mut pc = cfg.entry;
    let mut guards = Vec::new();
    loop {
        match &cfg.blocks[pc] {
            Block::Step { source, next } | Block::Spawn { source, success: next, .. } | Block::Call { source, success: next, .. } => {
                let s = &p.steps()[*source];
                // A pre-prepare refusal is injected at the host boundary:
                // no ledger operation has taken ownership. Retirement and
                // capacity refusal below are actual ledger transitions.
                if *source == target {
                    match (&cfg.blocks[pc], &s.operation, outcome) {
                        (Block::Spawn { denied, .. }, Operation::Spawn { .. }, Failure::SpawnDenied) => {
                            while let Some(h) = ledger.open() { guards.push(h); }
                            assert!(ledger.open().is_none());
                            pc = *denied;
                            break;
                        }
                        (Block::Call { not_started, .. }, Operation::Call { .. }, Failure::CallNotStarted) => {
                            pc = *not_started;
                            break;
                        }
                        (Block::Call { retired, .. }, Operation::Call { edge, handle, .. }, Failure::CallRetired) => {
                            let Live::Owner(binding, h) = live.remove(&s.site).unwrap() else { panic!("owner"); };
                            assert_eq!(&binding, handle);
                            assert_eq!(h.state(), edge.from.name());
                            assert!(matches!(ledger.prepare_outcome(&h, &edge.request), Preparation::RetiredOrdinal));
                            assert!(!ledger.abort(&h));
                            pc = *retired;
                            break;
                        }
                        _ => {}
                    }
                }
                match &s.operation {
                    Operation::Spawn { handle, initial, .. } => {
                        let h = ledger.open().unwrap();
                        assert_eq!(h.state(), initial.name());
                        assert!(live.insert(s.site, Live::Owner(handle.clone(), h)).is_none());
                    }
                    Operation::Call { edge, handle, ticket } => {
                        let Live::Owner(binding, h) = live.remove(&s.site).unwrap() else { panic!("owner"); };
                        assert_eq!(&binding, handle);
                        assert_eq!(h.state(), edge.from.name());
                        let prepared = if arbiter { ledger.prepare_arbitrated(&h, &edge.request) }
                            else { ledger.prepare_outcome(&h, &edge.request) };
                        let Preparation::Prepared(t) = prepared else { panic!("prepare"); };
                        assert!(!ledger.abort(&h));
                        assert!(live.insert(s.site, Live::Pending(ticket.clone(), t, edge.reply.clone())).is_none());
                        if *source == target && outcome == Failure::CallPreparedFailure {
                            let Block::Call { prepared_failed, .. } = cfg.blocks[pc] else { panic!("call"); };
                            pc = prepared_failed;
                            break;
                        }
                    }
                    Operation::Complete { handle, state } => {
                        let Live::Owner(binding, h) = live.remove(&s.site).unwrap() else { panic!("owner"); };
                        assert_eq!(&binding, handle);
                        assert_eq!(h.state(), state.name());
                        assert!(ledger.complete(&h));
                        assert!(!ledger.complete(&h));
                    }
                    _ => panic!("not ordinary step"),
                }
                pc = *next;
            }
            Block::Await { source, success, error, timeout, cancel } => {
                if *source == target {
                    pc = match outcome { Failure::Error => *error, Failure::Timeout => *timeout, Failure::Cancel => *cancel, _ => panic!("not await outcome") };
                    break;
                }
                let s = &p.steps()[*source];
                let Operation::Await { edge, ticket, successor, .. } = &s.operation else { panic!("await"); };
                let Live::Pending(binding, t, reply) = live.remove(&s.site).unwrap() else { panic!("ticket"); };
                assert_eq!(&binding, ticket);
                assert_eq!(reply, edge.reply);
                assert!(ledger.admit(&t) && ledger.commit(&t));
                let h = if arbiter {
                    assert_eq!(ledger.stage_reply(&t, &reply), StageReply::Staged);
                    let ClaimReply::Claimed(h) = ledger.claim_reply(&t) else { panic!("claim"); };
                    h
                } else { ledger.reply(&t, &reply).unwrap() };
                assert_eq!(h.state(), edge.to.name());
                assert!(ledger.reply(&t, &reply).is_none());
                assert!(live.insert(s.site, Live::Owner(successor.clone(), h)).is_none());
                pc = *success;
            }
            _ => panic!("target not reached"),
        }
    }
    let Block::Failure { source: origin, outcome: kind, obligations } = &cfg.blocks[pc] else { panic!("failure exit"); };
    assert_eq!((*origin, *kind), (target, outcome));
    assert_eq!(obligations.len(), live.len());
    let mut selected = BTreeMap::new();
    let mut phase_iter = phases.iter();
    for (&site, entry) in &live {
        if let Live::Pending(_, t, _) = entry {
            let phase = *phase_iter.next().unwrap();
            if phase >= 1 { assert!(ledger.admit(t)); }
            if phase == 2 { assert!(ledger.commit(t)); }
            selected.insert(site, [Cancellation::NotAdmitted, Cancellation::OutcomeUnknown, Cancellation::Committed][phase]);
        }
    }
    assert!(phase_iter.next().is_none());
    let mut program = settlement::lower(&p, &cfg).unwrap();
    if reverse { for exit in &mut program.exits { exit.instructions.reverse(); } }
    settlement::verify(&p, &cfg, &program).unwrap();
    let exit = program.exits.into_iter().find(|exit| exit.block == pc).unwrap();
    for instruction in exit.instructions {
        match instruction {
            Instruction::AbortOwner { site, binding } => {
                let Live::Owner(name, h) = live.remove(&site).unwrap() else { panic!("owner obligation"); };
                assert_eq!(name, binding);
                assert!(ledger.abort(&h));
                assert!(!ledger.abort(&h) && !ledger.complete(&h));
            }
            Instruction::CancelPending { site, binding } => {
                let Live::Pending(name, t, reply) = live.remove(&site).unwrap() else { panic!("pending obligation"); };
                assert_eq!(name, binding);
                let expected = selected.remove(&site).unwrap();
                if arbiter {
                    let expected = match expected {
                        Cancellation::NotAdmitted => AwaitSettlement::NotAdmitted,
                        Cancellation::OutcomeUnknown => AwaitSettlement::OutcomeUnknown,
                        Cancellation::Committed => AwaitSettlement::Committed,
                        Cancellation::Rejected => panic!("not a live phase"),
                    };
                    if site == p.steps()[target].site {
                        let gate = std::sync::Barrier::new(2);
                        let (staged, settled) = std::thread::scope(|scope| {
                            let a = scope.spawn(|| { gate.wait(); ledger.stage_reply(&t, &reply) });
                            let b = scope.spawn(|| { gate.wait(); ledger.settle_await(&t) });
                            (a.join().unwrap(), b.join().unwrap())
                        });
                        if staged == StageReply::Staged {
                            assert_eq!(expected, AwaitSettlement::Committed);
                            assert_eq!(settled, AwaitSettlement::DiscardedReply);
                        } else {
                            assert!(staged == StageReply::InvalidAuthority ||
                                (staged == StageReply::NotCommitted && expected != AwaitSettlement::Committed));
                            assert_eq!(settled, expected);
                        }
                    } else { assert_eq!(ledger.settle_await(&t), expected); }
                    assert!(matches!(ledger.claim_reply(&t), ClaimReply::InvalidAuthority));
                    assert_eq!(ledger.settle_await(&t), AwaitSettlement::InvalidAuthority);
                } else if race && site == p.steps()[target].site {
                    let gate = std::sync::Barrier::new(2);
                    let (delivered, canceled) = std::thread::scope(|scope| {
                        let a = scope.spawn(|| { gate.wait(); ledger.reply(&t, &reply) });
                        let b = scope.spawn(|| { gate.wait(); ledger.cancel_outcome(&t) });
                        (a.join().unwrap(), b.join().unwrap())
                    });
                    if let Some(h) = delivered {
                        // Test coordinator owns the actual returned successor.
                        // A rejected cancellation alone is never a receipt.
                        assert_eq!(expected, Cancellation::Committed);
                        assert_eq!(canceled, Cancellation::Rejected);
                        let Operation::Await { edge, .. } = &p.steps()[target].operation else { panic!("await"); };
                        assert_eq!(h.state(), edge.to.name());
                        assert!(ledger.abort(&h) && !ledger.abort(&h));
                    } else {
                        assert_eq!(canceled, expected);
                    }
                } else {
                    assert_eq!(ledger.cancel_outcome(&t), expected);
                }
                assert_eq!(ledger.cancel_outcome(&t), Cancellation::Rejected);
                assert!(!ledger.admit(&t) && !ledger.commit(&t));
                assert!(ledger.reply(&t, &reply).is_none());
            }
        }
    }
    assert!(live.is_empty() && selected.is_empty());
    for h in guards { assert!(ledger.abort(&h)); assert!(!ledger.abort(&h)); }
    if outcome == Failure::CallRetired {
        // The source session used its third ordinal; issuance is separate.
        let h = ledger.open().unwrap();
        assert!(ledger.open().is_none()); // ID limit, not capacity
        assert!(ledger.abort(&sentinel) && ledger.abort(&h));
        return;
    }
    // Exactly two free slots, and the unrelated sentinel remains valid.
    let a = ledger.open().unwrap();
    let b = ledger.open().unwrap();
    assert!(ledger.open().is_none());
    assert!(ledger.abort(&sentinel));
    assert!(!ledger.abort(&sentinel));
    let c = ledger.open().unwrap();
    assert!(ledger.open().is_none());
    assert!(ledger.abort(&a) && ledger.abort(&b) && ledger.abort(&c));
}

fn exercise(source: &str, race: bool, arbiter: bool) -> usize {
    let p = inspect(source).unwrap().unwrap();
    let cfg = lower(&p).unwrap();
    let mut count = 0;
    for block in &cfg.blocks {
        let Block::Failure { source: target, outcome, obligations } = block else { continue; };
        if !matches!(outcome, Failure::Error | Failure::Timeout | Failure::Cancel) { continue; }
        let pending = obligations.iter().filter(|o| matches!(o, Obligation::Pending { .. })).count();
        assert!((1..=2).contains(&pending));
        for i in 0..3usize.pow(pending as u32) {
            let phases: Vec<_> = (0..pending).map(|j| i / 3usize.pow(j as u32) % 3).collect();
            for &reverse in if obligations.len() > 1 { &[false, true][..] } else { &[false][..] } {
                replay(source, *target, *outcome, &phases, reverse, race, arbiter);
                count += 1;
            }
        }
    }
    count
}
#[test]
fn every_single_session_failure_exit_and_phase() {
    assert_eq!(exercise(SOURCE, false, false), 36);
}
#[test]
fn every_interleaved_failure_exit_phase_and_cleanup_order() {
    assert_eq!(exercise(&pair(), false, false), 99);
    println!("PASS protocol CFG failure replay cases=135 HOST_ONLY");
}

fn exercise_admission(source: &str, allow_retirement: bool) -> usize {
    let p = inspect(source).unwrap().unwrap();
    let cfg = lower(&p).unwrap();
    let mut count = 0;
    for block in &cfg.blocks {
        let Block::Failure { source: target, outcome, obligations } = block else { continue; };
        match outcome {
            Failure::SpawnDenied | Failure::CallNotStarted | Failure::CallPreparedFailure => {}
            // Only the fourth call of this fixture reaches the ordinal limit
            // of three. Other projected retirement exits are conservative
            // metadata, not feasible at these fresh-session prefixes.
            Failure::CallRetired if allow_retirement && *target == 7 => {}
            _ => continue,
        }
        let pending = obligations.iter().filter(|o| matches!(o, Obligation::Pending { .. })).count();
        for i in 0..3usize.pow(pending as u32) {
            let phases: Vec<_> = (0..pending).map(|j| i / 3usize.pow(j as u32) % 3).collect();
            for &reverse in if obligations.len() > 1 { &[false, true][..] } else { &[false][..] } {
                replay(source, *target, *outcome, &phases, reverse, false, false);
                count += 1;
            }
        }
    }
    count
}
#[test]
fn admission_failures_replay_actual_ledger_and_injected_pre_prepare_refusal() {
    assert_eq!(exercise_admission(SOURCE, true), 18);
    assert_eq!(exercise_admission(&pair(), false), 46);
    println!("PASS protocol admission replay cases=64 HOST_ONLY");
}

#[test]
fn every_await_failure_races_actual_reply_with_cleanup() {
    assert_eq!(exercise(SOURCE, true, false), 36);
    assert_eq!(exercise(&pair(), true, false), 99);
    println!("PASS protocol reply versus cleanup cases=135 HOST_ONLY");
}

#[test]
fn verified_cleanup_uses_await_arbiter_without_successor_handoff() {
    assert_eq!(exercise(SOURCE, false, true), 36);
    assert_eq!(exercise(&pair(), false, true), 99);
    println!("PASS protocol await arbiter replay cases=135 HOST_ONLY");
}
