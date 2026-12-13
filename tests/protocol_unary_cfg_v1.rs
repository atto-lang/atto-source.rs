use atto_compiler::protocol_unary_plan_v1::{inspect, Failure, Obligation, Plan};
use atto_compiler::protocol_unary_cfg_v1::{lower, verify, Block, Cfg};
const SOURCE: &str = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");

fn pair() -> Plan {
    let declarations = SOURCE.split_once("pub fnc main").unwrap().0;
    inspect(&format!("{declarations}{}", r#"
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
    "#)).unwrap().unwrap()
}
fn exits(cfg: &Cfg, i: usize) -> (usize, usize, usize, usize) {
    match cfg.blocks[i] {
        Block::Await { success, error, timeout, cancel, .. } => (success, error, timeout, cancel),
        _ => panic!("expected await"),
    }
}
#[test]
fn materializes_all_await_outcomes_and_peer_obligations() {
    let p = inspect(SOURCE).unwrap().unwrap();
    let g = lower(&p).unwrap();
    assert_eq!(g.blocks.len(), 36); // 10 operations + success + 25 failure exits
    assert_eq!(verify(&p, &g), Ok(()));
    let p = pair();
    let g = lower(&p).unwrap();
    assert_eq!(g.blocks.len(), 39);
    let (_, e, t, c) = exits(&g, 4);
    for (id, outcome) in [(e, Failure::Error), (t, Failure::Timeout), (c, Failure::Cancel)] {
        assert_eq!(g.blocks[id], Block::Failure { source: 4, outcome, obligations: vec![
            Obligation::Pending { site: 0, binding: "l".into() },
            Obligation::Pending { site: 1, binding: "r".into() }] });
    }
    let (_, e, _, _) = exits(&g, 5);
    assert_eq!(g.blocks[e], Block::Failure { source: 5, outcome: Failure::Error,
        obligations: vec![Obligation::Pending { site: 0, binding: "l".into() },
            Obligation::Owner { site: 1, binding: "ro".into() }] });
}
#[test]
fn independent_verifier_accepts_renumbered_blocks() {
    let p = pair();
    let mut g = lower(&p).unwrap();
    let n = g.blocks.len();
    let flip = |i: usize| n - 1 - i;
    for block in &mut g.blocks {
        match block {
            Block::Step { next, .. } => *next = flip(*next),
            Block::Spawn { success, denied, .. } => { *success = flip(*success); *denied = flip(*denied); }
            Block::Call { success, not_started, retired, prepared_failed, .. } => {
                *success = flip(*success); *not_started = flip(*not_started); *retired = flip(*retired); *prepared_failed = flip(*prepared_failed);
            }
            Block::Await { success, error, timeout, cancel, .. } => {
                *success = flip(*success); *error = flip(*error);
                *timeout = flip(*timeout); *cancel = flip(*cancel);
            }
            _ => {}
        }
    }
    g.blocks.reverse();
    g.entry = flip(g.entry);
    assert_eq!(verify(&p, &g), Ok(()));
}
#[test]
fn rejects_mutated_control_flow_and_failure_obligations() {
    let p = pair();
    let g = lower(&p).unwrap();
    let (success, error, timeout, cancel) = exits(&g, 4);
    let mut cases = Vec::new();
    let mut m = g.clone(); m.entry = 1; cases.push(m);
    let mut m = g.clone(); m.blocks[0] = Block::Step { source: 0, next: 0 }; cases.push(m);
    let mut m = g.clone(); m.blocks[0] = Block::Step { source: 0, next: 2 }; cases.push(m);
    let mut m = g.clone(); m.blocks[4] = Block::Await { source: 4, success, error, timeout: error, cancel }; cases.push(m);
    let mut m = g.clone(); m.blocks[4] = Block::Await { source: 4, success, error: timeout, timeout: error, cancel }; cases.push(m);
    let mut m = g.clone(); m.blocks[4] = Block::Await { source: 4, success: error, error, timeout, cancel }; cases.push(m);
    let mut m = g.clone(); m.blocks[error] = Block::Success; cases.push(m);
    let mut m = g.clone(); if let Block::Failure { obligations, .. } = &mut m.blocks[error] { obligations.pop(); } cases.push(m);
    let mut m = g.clone(); if let Block::Failure { obligations, .. } = &mut m.blocks[error] { obligations.push(obligations[0].clone()); } cases.push(m);
    let mut m = g.clone(); if let Block::Failure { obligations, .. } = &mut m.blocks[error] { obligations[0] = Obligation::Owner { site: 0, binding: "l".into() }; } cases.push(m);
    let mut m = g.clone(); if let Block::Failure { obligations, .. } = &mut m.blocks[error] { obligations[0] = Obligation::Pending { site: 1, binding: "l".into() }; } cases.push(m);
    let mut m = g.clone(); if let Block::Failure { source, .. } = &mut m.blocks[error] { *source = 5; } cases.push(m);
    let mut m = g.clone(); m.blocks.push(Block::Success); cases.push(m);
    let mut m = g.clone(); m.blocks[0] = Block::Step { source: 0, next: usize::MAX }; cases.push(m);
    assert_eq!(cases.len(), 14);
    for (i, m) in cases.iter().enumerate() { assert!(verify(&p, m).is_err(), "mutant {i} survived"); }
}

#[test]
fn admission_failures_preserve_exact_pre_or_post_authority() {
    let p = pair();
    let g = lower(&p).unwrap();
    let Block::Spawn { denied, .. } = g.blocks[1] else { panic!("spawn"); };
    assert_eq!(g.blocks[denied], Block::Failure { source: 1, outcome: Failure::SpawnDenied,
        obligations: vec![Obligation::Owner { site: 0, binding: "left".into() }] });
    let Block::Call { success, not_started, retired, prepared_failed, .. } = g.blocks[3] else { panic!("call"); };
    let peer = Obligation::Pending { site: 0, binding: "l".into() };
    for (id, outcome, obligations) in [
        (not_started, Failure::CallNotStarted, vec![peer.clone(), Obligation::Owner { site: 1, binding: "right".into() }]),
        (retired, Failure::CallRetired, vec![peer.clone()]),
        (prepared_failed, Failure::CallPreparedFailure, vec![peer.clone(), Obligation::Pending { site: 1, binding: "r".into() }]),
    ] {
        assert_eq!(g.blocks[id], Block::Failure { source: 3, outcome, obligations });
    }
    let mut bad = g.clone();
    bad.blocks[3] = Block::Call { source: 3, success, not_started: retired, retired: not_started, prepared_failed };
    assert!(verify(&p, &bad).is_err());
    let mut bad = g.clone();
    if let Block::Failure { obligations, .. } = &mut bad.blocks[retired] {
        obligations.push(Obligation::Owner { site: 1, binding: "right".into() });
    }
    assert!(verify(&p, &bad).is_err());
    let mut bad = g.clone();
    if let Block::Failure { obligations, .. } = &mut bad.blocks[denied] {
        obligations.push(Obligation::Owner { site: 1, binding: "right".into() });
    }
    assert!(verify(&p, &bad).is_err());
}
