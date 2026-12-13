use atto_compiler::protocol_unary_plan_v1::{inspect, Failure, Obligation, Operation};
const SOURCE: &str = include_str!("fixtures/actor-protocol-typestate-v1/file-session-static-valid.atto");

#[test]
fn checked_file_session_edges_and_failure_obligations() {
    let p = inspect(SOURCE).unwrap().unwrap();
    let steps = p.steps();
    assert_eq!(steps.len(), 10);
    assert!(steps.iter().all(|s| s.site == 0));
    for pair in steps[1..9].chunks_exact(2) {
        let Operation::Call { edge: call, ticket, .. } = &pair[0].operation else { panic!("call"); };
        let Operation::Await { edge: wait, failures, .. } = &pair[1].operation else { panic!("await"); };
        assert_eq!(call, wait);
        assert_eq!(failures.each_ref().map(|f| f.outcome), [Failure::Error, Failure::Timeout, Failure::Cancel]);
        for f in failures {
            assert_eq!(f.obligations, vec![Obligation::Pending { site: 0, binding: ticket.clone() }]);
        }
    }
    assert!(matches!(&steps[9].operation, Operation::Complete { state, .. } if state.name() == "Closed"));
    let legacy = include_str!("fixtures/actor-protocol-typestate-v1/file-session-legacy-equivalent.atto");
    let q = inspect(legacy).unwrap().unwrap();
    assert_eq!(steps.iter().map(|s| &s.operation).collect::<Vec<_>>(),
        q.steps().iter().map(|s| &s.operation).collect::<Vec<_>>());
}

#[test]
fn interleaved_awaits_retain_peer_obligations() {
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
            val (_, lf) = await lc?;
            lf.complete_protocol();
            val rc = ro.call(CloseFile());
            val (_, rf) = await rc?;
            rf.complete_protocol();
            return 0;
        }
    "#);
    let p = inspect(&src).unwrap().unwrap();
    let steps = p.steps();
    let Operation::Await { failures, .. } = &steps[4].operation else { panic!("await"); };
    assert_eq!(steps[4].site, 1);
    for f in failures {
        assert_eq!(f.obligations, vec![
            Obligation::Pending { site: 0, binding: "l".into() },
            Obligation::Pending { site: 1, binding: "r".into() }]);
    }
    let Operation::Await { failures, .. } = &steps[5].operation else { panic!("await"); };
    for f in failures {
        assert_eq!(f.obligations, vec![
            Obligation::Pending { site: 0, binding: "l".into() },
            Obligation::Owner { site: 1, binding: "ro".into() }]);
    }
    let Operation::Await { failures, .. } = &steps[10].operation else { panic!("await"); };
    for f in failures {
        assert_eq!(f.obligations, vec![Obligation::Pending { site: 1, binding: "rc".into() }]);
    }
}

#[test]
fn metadata_does_not_admit_unresolved_payloads_or_illegal_source() {
    assert_eq!(inspect(&SOURCE.replace("OpenFile());", "OpenFile(42));")).unwrap_err().code,
        "E_PROTOCOL_UNARY_PLAN_UNSUPPORTED");
    assert!(inspect(include_str!("fixtures/actor-protocol-typestate-v1/file-session-read-before-open.atto")).is_err());
    assert!(inspect(include_str!("fixtures/actor-protocol-typestate-v1/file-session-consumed-handle.atto")).is_err());
    assert!(inspect("pub fnc main(): int { return 42; }").unwrap().is_none());
}
