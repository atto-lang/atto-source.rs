#[path = "../src/protocol_session_ledger_v1.rs"]
mod protocol_session_ledger_v1;
use protocol_session_ledger_v1::{Cancellation, Handle, Ledger, Pending, Rule};
use std::collections::BTreeSet;
use std::sync::{Arc, Barrier};

fn ledger(limit: u64) -> Ledger {
    Ledger::new("Unopened", "Closed", 2, limit, vec![
        Rule {from:"Unopened".into(), request:"Open".into(), to:"Opened".into(), reply:"Opened".into()},
        Rule {from:"Opened".into(), request:"Close".into(), to:"Closed".into(), reply:"Closed".into()},
    ]).unwrap()
}
#[derive(Clone, Copy, Debug)]
enum Op { Open, Close, Admit, Commit, Reply, Wrong, Cancel, Complete, Restart }
type Event = (usize, Op);
type State = [u8; 3];
fn oracle(mut s: State, (i, op): Event) -> (State, bool) {
    if matches!(op, Op::Restart) {
        let ok = s[2] == 0;
        return ([9, 9, (s[2]+1).min(2)], ok);
    }
    let old = s[i];
    s[i] = match op {
        Op::Open if old == 0 => 1,
        Op::Close if old == 4 => 5,
        Op::Admit if old == 1 || old == 5 => old+1,
        Op::Commit if old == 2 || old == 6 => old+1,
        Op::Reply if old == 3 || old == 7 => old+1,
        Op::Cancel if (1..=3).contains(&old) || (5..=7).contains(&old) => 9,
        Op::Complete if old == 8 => 9,
        _ => old,
    };
    (s, s[i] != old)
}
struct Replay {
    ledger: Ledger,
    handles: [Arc<Handle>; 2],
    pending: [Option<Arc<Pending>>; 2],
    closing: [bool; 2],
}
impl Replay {
    fn new() -> Self {
        let ledger = ledger(2);
        let handles = [ledger.open().unwrap(), ledger.open().unwrap()];
        Self {ledger, handles, pending:[None,None], closing:[false,false]}
    }
    fn apply(&mut self, (i, op): Event) -> bool {
        match op {
            Op::Open | Op::Close => {
                let closing = matches!(op, Op::Close);
                let Some(p) = self.ledger.prepare(&self.handles[i], if closing {"Close"} else {"Open"}) else {return false;};
                self.pending[i] = Some(p); self.closing[i] = closing; true
            }
            Op::Complete => self.ledger.complete(&self.handles[i]),
            Op::Restart => self.ledger.restart(),
            _ => {
                let Some(p) = self.pending[i].as_ref() else {return false;};
                let expected = if self.closing[i] {"Closed"} else {"Opened"};
                match op {
                    Op::Admit => self.ledger.admit(p),
                    Op::Commit => self.ledger.commit(p),
                    Op::Cancel => self.ledger.cancel(p),
                    Op::Wrong => self.ledger.reply(p, if self.closing[i] {"Opened"} else {"Closed"}).is_some(),
                    Op::Reply => {
                        let Some(h) = self.ledger.reply(p, expected) else {return false;};
                        assert_eq!(h.state(), expected); self.handles[i] = h; true
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}
#[test]
fn bounded_replay_matches_independent_oracle() {
    let mut events = Vec::new();
    for i in 0..2 {
        for op in [Op::Open,Op::Close,Op::Admit,Op::Commit,Op::Reply,Op::Wrong,Op::Cancel,Op::Complete] {
            events.push((i,op));
        }
    }
    events.push((0,Op::Restart));
    let initial = [0,0,0];
    let mut seen = BTreeSet::from([initial]);
    let mut queue: Vec<(State,Vec<Event>)> = vec![(initial,vec![])];
    let (mut attempts, mut accepted) = (0,0);
    let mut cursor = 0;
    while cursor < queue.len() {
        let (state, trace) = queue[cursor].clone(); cursor += 1;
        for &event in &events {
            let mut r = Replay::new(); let mut s = initial;
            for &prev in &trace {
                let (next, ok) = oracle(s,prev); assert_eq!(r.apply(prev),ok); s=next;
            }
            assert_eq!(state,s);
            let (next, ok)=oracle(s,event);
            assert_eq!(r.apply(event),ok,"trace {trace:?}, event {event:?}");
            attempts+=1; if ok {accepted+=1;}
            if seen.insert(next) {let mut t=trace.clone(); t.push(event); queue.push((next,t));}
        }
    }
    assert_eq!((seen.len(),attempts,accepted),(102,1734,400));
}
#[test]
fn cancellation_exhaustion_and_foreign_authority() {
    let l=ledger(4); let other=ledger(4);
    let h=l.open().unwrap(); let foreign=other.open().unwrap();
    assert!(l.prepare(&foreign,"Open").is_none());
    let p=l.prepare(&h,"Open").unwrap();
    assert!(!other.admit(&p));
    assert_eq!(l.cancel_outcome(&p),Cancellation::NotAdmitted);
    assert_eq!(l.cancel_outcome(&p),Cancellation::Rejected);
    let p=l.prepare(&l.open().unwrap(),"Open").unwrap();
    assert!(l.admit(&p));
    assert_eq!(l.cancel_outcome(&p),Cancellation::OutcomeUnknown);
    let p=l.prepare(&l.open().unwrap(),"Open").unwrap();
    assert!(l.admit(&p)&&l.commit(&p));
    assert_eq!(l.cancel_outcome(&p),Cancellation::Committed);
    assert!(l.reply(&p,"Opened").is_none());
    let h=l.open().unwrap(); assert!(l.abort(&h)&&!l.abort(&h)); assert!(l.open().is_none());
    assert!(l.restart()); assert!(l.prepare(&h,"Open").is_none());
    let tiny=ledger(1); let h=tiny.open().unwrap(); let p=tiny.prepare(&h,"Open").unwrap();
    assert!(tiny.admit(&p)&&tiny.commit(&p));
    let h=tiny.reply(&p,"Opened").unwrap(); assert!(tiny.prepare(&h,"Close").is_none());
    assert!(!tiny.restart()); assert!(tiny.open().is_none());
}
#[test]
fn concurrent_settlement_commit_and_restart() {
    for _ in 0..200 {
        let l=ledger(2); let p=l.prepare(&l.open().unwrap(),"Open").unwrap();
        assert!(l.admit(&p)&&l.commit(&p));
        let gate=Barrier::new(2);
        let (reply,cancel)=std::thread::scope(|s| {
            let a=s.spawn(|| {gate.wait();l.reply(&p,"Opened").is_some()});
            let b=s.spawn(|| {gate.wait();l.cancel(&p)});
            (a.join().unwrap(),b.join().unwrap())
        });
        assert_ne!(reply,cancel); assert!(l.reply(&p,"Opened").is_none());
        let l=ledger(2); let p=l.prepare(&l.open().unwrap(),"Open").unwrap(); assert!(l.admit(&p));
        let gate=Barrier::new(2);
        let (commit,outcome)=std::thread::scope(|s| {
            let a=s.spawn(|| {gate.wait();l.commit(&p)});
            let b=s.spawn(|| {gate.wait();l.cancel_outcome(&p)});
            (a.join().unwrap(),b.join().unwrap())
        });
        assert_eq!(outcome,if commit {Cancellation::Committed} else {Cancellation::OutcomeUnknown});
        assert!(l.reply(&p,"Opened").is_none());
        let l=ledger(2); let p=l.prepare(&l.open().unwrap(),"Open").unwrap(); assert!(l.admit(&p)&&l.commit(&p));
        let gate=Barrier::new(2);
        let (reply,restart)=std::thread::scope(|s| {
            let a=s.spawn(|| {gate.wait();l.reply(&p,"Opened")});
            let b=s.spawn(|| {gate.wait();l.restart()});
            (a.join().unwrap(),b.join().unwrap())
        });
        assert!(restart); if let Some(h)=reply {assert!(l.prepare(&h,"Close").is_none());}
        let fresh=l.open().unwrap(); assert!(l.prepare(&fresh,"Open").is_some());
        assert!(l.reply(&p,"Opened").is_none());
    }
}
