// Owner-lane host stdio only: no guest, physical sink or scheduler liveness claim.
// Shared production source; this test exercises only part of its API.
#[allow(dead_code)]
#[path = "../src/buffered_stdio.rs"]
mod buffered_stdio;
use buffered_stdio::{Admission, BufferedStdio, Error, Owner};

#[test]
fn terminal_drain_rank_and_receipt_conservation() {
    let owner=Owner{execution:1,generation:1};
    let mut histories=0;
    let mut transitions=0;
    for cap in 1..=8 { for in_flight in [false,true] { for pending in 0..=3 {
      for abort in [false,true] { for payload in ["","é","abc"] {
        let mut q=BufferedStdio::new(cap,cap*4,4,16).unwrap();
        for _ in 0..cap {assert_eq!(q.try_admit_immediate(owner,payload),Ok(true));}
        let mut active=if in_flight {Some(q.take_sink().unwrap())} else {None};
        let mut tickets=Vec::new();
        for _ in 0..pending {
            let Admission::Pending(t)=q.admit(owner,"x").unwrap() else {panic!("expected pending")};
            tickets.push(t);
        }
        let before=q.accounting();
        assert_eq!(before.accepted_records,cap);
        assert_eq!(before.accepted_bytes,cap*payload.len());
        assert_eq!(before.pending_records,pending);
        if abort {q.abort();} else {q.seal();}
        let terminal=if abort {Error::SinkFailed} else {Error::Closed};
        let state=q.accounting();
        assert_eq!(state.pending_records,0);
        assert_eq!(state.pending_bytes,0);
        assert_eq!(state.retained_receipts,pending);
        assert_eq!(state.accepted_records,if abort {usize::from(in_flight)} else {cap});
        assert_eq!(state.accepted_bytes,state.accepted_records*payload.len());
        assert_eq!(q.try_admit_immediate(owner,""),Err(terminal));
        for t in tickets {
            assert_eq!(q.take_ready(owner,t),Ok(Some(Err(terminal))));
            assert_eq!(q.take_ready(owner,t),Err(Error::Stale));
            assert!(!q.cancel(owner,t));
        }
        // Active sink record is already included in accepted_records.
        let rank=|q:&BufferedStdio,active:bool| 2*q.accounting().accepted_records-usize::from(active);
        let initial_rank=rank(&q,active.is_some());
        let mut productive=0;
        while !q.drained() {
            let old=rank(&q,active.is_some());
            if let Some((id,value))=active.take(){
                assert_eq!(value,payload);
                assert_eq!(q.finish_sink(id,true),if abort {Err(Error::SinkFailed)} else {Ok(())});
                assert_eq!(q.finish_sink(id,true),Err(Error::Stale));
            }else{
                let (id,value)=q.take_sink().expect("sealed queue must drain");
                assert_eq!(value,payload);
                assert!(q.take_sink().is_none());
                active=Some((id,value));
            }
            assert_eq!(rank(&q,active.is_some())+1,old);
            productive+=1;
            assert!(productive<=initial_rank);
        }
        assert_eq!(productive,initial_rank);
        assert_eq!(q.accounting().accepted_records,0);
        assert_eq!(q.accounting().accepted_bytes,0);
        assert_eq!(q.accounting().retained_receipts,0);
        assert!(q.take_sink().is_none());
        transitions+=productive;
        histories+=1;
      }}}
    }}
    assert_eq!(histories,384);
    assert_eq!(transitions,1728);
    println!("RUST_STDIO_DRAIN_RANK_PASS histories={histories} productive_transitions={transitions}");
}

#[test]
fn shutdown_status_distinguishes_empty_failure_and_physical_retirement() {
    let owner=Owner{execution:1,generation:1};
    for payload in ["", "é", "abc"] {
        for abort in [false,true] {
            let mut q=BufferedStdio::new(1,4,1,4).unwrap();
            assert!(q.drained());
            assert_eq!(q.shutdown_drain_status(),None);
            assert_eq!(q.admit(owner,payload),Ok(Admission::Accepted));
            let (ticket,_)=q.take_sink().unwrap();
            q.seal();
            assert_eq!(q.shutdown_drain_status(),None);
            if abort {q.abort();assert_eq!(q.shutdown_drain_status(),Some(Err(Error::SinkFailed)));}
            assert!(!q.drained());
            assert_eq!(q.finish_sink(ticket,true),if abort {Err(Error::SinkFailed)} else {Ok(())});
            assert!(q.drained());
            assert_eq!(q.shutdown_drain_status(),Some(if abort {Err(Error::SinkFailed)} else {Ok(())}));
            assert_eq!(q.finish_sink(ticket,true),Err(Error::Stale));
        }
    }
    let mut q=BufferedStdio::new(1,4,1,4).unwrap();q.seal();
    assert_eq!(q.shutdown_drain_status(),Some(Ok(())));
}
