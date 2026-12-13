use atto_compiler::protocol_unary_plan_v1::{inspect, Failure};
use atto_compiler::protocol_unary_cfg_v1 as cfg;
use atto_compiler::protocol_settlement_ir_v1::{lower, verify, Instruction};
const SOURCE: &str = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");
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
#[test]
fn typed_settlement_covers_every_exit_and_accepts_independent_reordering() {
    let p = inspect(&pair()).unwrap().unwrap();
    let g = cfg::lower(&p).unwrap();
    let mut s = lower(&p, &g).unwrap();
    assert_eq!(s.exits.len(), 26);
    let exit = s.exits.iter().find(|e| e.source == 5 && e.outcome == Failure::Error).unwrap();
    assert_eq!(exit.instructions, vec![
        Instruction::CancelPending { site: 0, binding: "l".into() },
        Instruction::AbortOwner { site: 1, binding: "ro".into() },
    ]);
    assert_eq!(s.exits.iter().map(|e| e.instructions.len()).sum::<usize>(), 39);
    for exit in &mut s.exits { exit.instructions.reverse(); }
    s.exits.reverse();
    assert_eq!(verify(&p, &g, &s), Ok(()));
}
#[test]
fn rejects_missing_duplicate_wrong_and_foreign_settlement() {
    let p = inspect(&pair()).unwrap().unwrap();
    let g = cfg::lower(&p).unwrap();
    let s = lower(&p, &g).unwrap();
    let i = s.exits.iter().position(|e| e.source == 5 && e.outcome == Failure::Error).unwrap();
    let mut cases = Vec::new();
    let mut m = s.clone(); m.exits.pop(); cases.push(m);
    let mut m = s.clone(); m.exits[0] = m.exits[1].clone(); cases.push(m);
    let mut m = s.clone(); m.exits[i].block = 0; cases.push(m);
    let mut m = s.clone(); m.exits[i].block = usize::MAX; cases.push(m);
    let mut m = s.clone(); m.exits[i].source = 4; cases.push(m);
    let mut m = s.clone(); m.exits[i].outcome = Failure::Cancel; cases.push(m);
    let mut m = s.clone(); m.exits[i].instructions.pop(); cases.push(m);
    let mut m = s.clone(); m.exits[i].instructions[1] = m.exits[i].instructions[0].clone(); cases.push(m);
    let mut m = s.clone(); m.exits[i].instructions[0] = Instruction::AbortOwner { site: 0, binding: "l".into() }; cases.push(m);
    let mut m = s.clone(); m.exits[i].instructions[1] = Instruction::CancelPending { site: 1, binding: "ro".into() }; cases.push(m);
    let mut m = s.clone(); m.exits[i].instructions[0] = Instruction::CancelPending { site: 0, binding: "r".into() }; cases.push(m);
    let mut m = s.clone(); m.exits[i].instructions[0] = Instruction::CancelPending { site: 2, binding: "l".into() }; cases.push(m);
    assert_eq!(cases.len(), 12);
    for (i, m) in cases.iter().enumerate() { assert!(verify(&p, &g, m).is_err(), "mutant {i}"); }
    let mut bad = g.clone(); bad.entry = 1;
    assert!(lower(&p, &bad).is_err());
    assert!(verify(&p, &bad, &s).is_err());
}
