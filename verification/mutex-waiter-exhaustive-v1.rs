// Appended to the exact standalone host-reference source by CI.
// Exhaustive bounded serialized transitions, not a scheduler or memory-order proof.
#[cfg(test)]
mod exhaustive_waiter_v1 {
    use super::*;
    use std::collections::{HashSet, VecDeque};
    #[derive(Clone, Copy, Debug)]
    enum Op { Acquire(u64), Claim(usize), Cancel(usize), Release(usize), Wake, Stop }
    #[derive(Clone, Debug, Default)]
    struct Oracle {
        tickets: Vec<u64>, owner: Option<usize>, active: bool, cancelled: bool,
        queued: Vec<usize>, wake: Option<usize>, closed: bool,
    }
    impl Oracle {
        fn handoff(&mut self) {
            self.owner = if self.queued.is_empty() { None } else { Some(self.queued.remove(0)) };
            self.active = false;
            self.cancelled = false;
            self.wake = self.owner;
        }
        fn apply(&mut self, op: Op) -> String {
            match op {
                Op::Acquire(id) => {
                    if self.closed { return "Closed".into(); }
                    if self.owner.into_iter().chain(self.queued.iter().copied()).any(|i| self.tickets[i] == id) {
                        return "Reentrant".into();
                    }
                    if self.queued.len() == 2 { return "QueueFull".into(); }
                    let i = self.tickets.len();
                    self.tickets.push(id);
                    if self.owner.is_none() { self.owner = Some(i); "Granted".into() }
                    else { self.queued.push(i); "Waiting".into() }
                }
                Op::Claim(i) => {
                    if self.closed { return "Closed".into(); }
                    if self.owner != Some(i) { return "StaleTicket".into(); }
                    if self.cancelled { return "CancellationPending".into(); }
                    if self.active { return "AlreadyClaimed".into(); }
                    self.active = true;
                    self.wake = None;
                    "Ok".into()
                }
                Op::Cancel(i) => {
                    if self.closed && !(self.owner == Some(i) && self.active) { return "Closed".into(); }
                    if let Some(j) = self.queued.iter().position(|x| *x == i) {
                        self.queued.remove(j); return "Queued".into();
                    }
                    if self.owner != Some(i) { return "StaleTicket".into(); }
                    if self.active { self.cancelled = true; "ActiveDeferred".into() }
                    else { self.handoff(); "GrantedAndRevoked".into() }
                }
                Op::Release(i) => {
                    if self.owner != Some(i) { return "StaleTicket".into(); }
                    if !self.active { return "UnclaimedGrant".into(); }
                    self.handoff(); "Ok".into()
                }
                Op::Wake => format!("{:?}", self.wake.take()),
                Op::Stop => {
                    self.closed = true;
                    self.wake = None;
                    let n = self.queued.len();
                    self.queued.clear();
                    if self.active { self.cancelled = true; }
                    else { self.owner = None; self.cancelled = false; }
                    n.to_string()
                }
            }
        }
    }
    fn replay(trace: &[Op]) -> Oracle {
        let domain = Domain { tenant: 1, actor: 2, incarnation: 3 };
        let mut q = WaitQueue::new(domain, 7, 2).unwrap();
        let mut o = Oracle::default();
        let mut ts: Vec<Ticket> = vec![];
        for &op in trace {
            let expected = o.apply(op);
            let actual = match op {
                Op::Acquire(id) => match q.acquire(Continuation { domain, logical_task: id, segment: 1 }) {
                    Ok(Admission::Granted(t)) => { ts.push(t); "Granted".into() },
                    Ok(Admission::Waiting(t)) => { ts.push(t); "Waiting".into() },
                    Err(e) => format!("{:?}", e),
                },
                Op::Claim(i) => q.claim(ts[i]).map(|_| "Ok".into()).unwrap_or_else(|e| format!("{:?}", e)),
                Op::Cancel(i) => q.cancel(ts[i]).map(|v| format!("{:?}", v)).unwrap_or_else(|e| format!("{:?}", e)),
                Op::Release(i) => q.release(ts[i]).map(|_| "Ok".into()).unwrap_or_else(|e| format!("{:?}", e)),
                Op::Wake => format!("{:?}", q.take_wakeup().map(|t| ts.iter().position(|x| *x == t).unwrap())),
                Op::Stop => q.shutdown().to_string(),
            };
            assert_eq!(actual, expected, "trace {:?}", trace);
            let ix = |t: Ticket| ts.iter().position(|x| *x == t).unwrap();
            assert_eq!(q.owner.map(ix), o.owner, "owner {:?}", trace);
            assert_eq!(q.waiting.iter().copied().map(ix).collect::<Vec<_>>(), o.queued, "FIFO {:?}", trace);
            assert_eq!(q.wakeup.map(ix), o.wake, "wake {:?}", trace);
            assert_eq!((q.active,q.cancel_requested,q.closed),(o.active,o.cancelled,o.closed), "flags {:?}", trace);
            assert_eq!(q.next_sequence, ts.len() as u64 + 1);
            assert_eq!(ts.len(), o.tickets.len());
            for (i,t) in ts.iter().enumerate() {
                assert_eq!(t.sequence,i as u64+1);
                assert_eq!(t.generation,7);
                assert_eq!(t.continuation.logical_task,o.tickets[i]);
            }
            assert!(!q.active || q.owner.is_some());
            assert!(!q.closed || (q.waiting.is_empty() && q.wakeup.is_none()));
        }
        o
    }
    #[test]
    fn actual_waiter_bounded_refinement() {
        let mut work = VecDeque::from([Vec::<Op>::new()]);
        let mut seen = HashSet::new();
        seen.insert(format!("{:?}", Oracle::default()));
        let mut edges=0usize;
        let mut coverage=HashSet::new();
        while let Some(trace)=work.pop_front() {
            let s=replay(&trace);
            let mut ops=vec![Op::Stop,Op::Wake];
            if s.tickets.len()<4 {
                ops.extend((1..=4).map(Op::Acquire));
            }
            for i in 0..s.tickets.len() {
                ops.extend([Op::Claim(i),Op::Cancel(i),Op::Release(i)]);
            }
            for op in ops {
                let mut expected=s.clone();
                let outcome=expected.apply(op);
                coverage.insert(outcome);
                let mut next=trace.clone(); next.push(op);
                let actual=replay(&next);
                edges+=1;
                let key=format!("{:?}",actual);
                if seen.insert(key) { work.push_back(next); }
            }
        }
        for required in ["Granted","Waiting","Reentrant","QueueFull","StaleTicket","UnclaimedGrant","AlreadyClaimed","CancellationPending","ActiveDeferred","GrantedAndRevoked","Queued","Closed"] {
            assert!(coverage.contains(required), "missing witness {}",required);
        }
        assert!(seen.len()>1000 && edges>10000);
        println!("ACTUAL_WAITER_REFINEMENT_PASS states={} transitions={} outcomes={}",seen.len(),edges,coverage.len());
    }
}
