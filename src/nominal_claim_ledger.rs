//! Bounded, single-threaded structural ledger; not proof of compiler-selected
//! handlers, actual recovery, source correspondence, or runtime ownership.
use crate::nominal_snapshot_reference::{Evidence, Key, Payload, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel { Throw, Raise, Err }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Fresh, Pending, Claimed, Discharged }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition { Recovered, ErrorResponse, Dismissed }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub channel: Channel,
    pub payload: Key,
    pub mode: Payload,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Claim {
    handler: Key,
    site: usize,
}
struct Slot {
    origin: Origin,
    converted: bool,
    state: State,
    claim: Option<Claim>,
    disposition: Option<Disposition>,
}
pub struct Ledger<'a> {
    snapshot: &'a Snapshot,
    path: String,
    slots: Vec<Slot>,
}
impl<'a> Ledger<'a> {
    pub fn new(snapshot: &'a Snapshot, path: &str, origins: Vec<Origin>) -> Result<Self, String> {
        if path.len() != 64 || !path.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || origins.len() > 4 {
            return Err("invalid ledger binding or budget".into());
        }
        let mut slots = Vec::with_capacity(origins.len());
        for origin in origins {
            if snapshot.key(origin.payload.ordinal).as_ref() != Some(&origin.payload) {
                return Err("foreign origin".into());
            }
            slots.push(Slot { origin, converted: false, state: State::Fresh, claim: None, disposition: None });
        }
        Ok(Self { snapshot, path: path.to_owned(), slots })
    }
    pub fn state(&self, slot: usize) -> Option<State> {
        self.slots.get(slot).map(|s| s.state)
    }
    pub fn disposition(&self, slot: usize) -> Option<Disposition> {
        self.slots.get(slot).and_then(|s| s.disposition)
    }
    pub fn origin(&self, slot: usize) -> Option<&Origin> {
        self.slots.get(slot).map(|s| &s.origin)
    }
    pub fn converted(&self, slot: usize) -> Option<bool> {
        self.slots.get(slot).map(|s| s.converted)
    }
    pub fn effective_channel(&self, slot: usize) -> Option<Channel> {
        self.slots.get(slot).map(|s| if s.converted { Channel::Err } else { s.origin.channel })
    }
    /// Conversion changes representation, never ownership or disposition.
    pub fn trap(&mut self, expected_path: &str, slot: usize) -> bool {
        if expected_path != self.path { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        if s.state != State::Pending || s.converted || s.origin.channel != Channel::Throw {
            return false;
        }
        s.converted = true;
        true
    }
    pub fn outstanding(&self) -> usize {
        self.slots.iter().filter(|s| matches!(s.state, State::Pending | State::Claimed)).count()
    }
    pub fn issue(&mut self, expected_path: &str, slot: usize) -> bool {
        if expected_path != self.path { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        if s.state != State::Fresh { return false; }
        s.state = State::Pending;
        true
    }
    pub fn claim(&mut self, expected_path: &str, slot: usize, channel: Channel, handler: &Key, site: usize) -> bool {
        if expected_path != self.path || site >= 4096 { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        let effective = if s.converted { Channel::Err } else { s.origin.channel };
        if s.state != State::Pending || channel != effective
            || self.snapshot.match_keys(self.snapshot.digest(), &s.origin.payload, s.origin.mode, handler) != Evidence::Yes {
            return false;
        }
        s.claim = Some(Claim { handler: handler.clone(), site });
        s.state = State::Claimed;
        true
    }
    /// A separate modeled disposition, never inferred from a successful claim.
    pub fn discharge(&mut self, expected_path: &str, slot: usize, handler: &Key, site: usize, disposition: Disposition) -> bool {
        if expected_path != self.path { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        if s.state != State::Claimed
            || !s.claim.as_ref().is_some_and(|c| &c.handler == handler && c.site == site) {
            return false;
        }
        s.disposition = Some(disposition);
        s.state = State::Discharged;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nominal_snapshot_reference::{validate, Type};

    #[test]
    fn java_reference_claim_cases() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let stale = "c".repeat(64);
        let mut counts = [0usize; 3];
        let modes = [Payload::Exact, Payload::UpperBoundOpen, Payload::UpperBoundClosed];
        let channels = [Channel::Throw, Channel::Raise, Channel::Err];
        for mask in 0..1024u32 {
            let mut bit = 0;
            let mut reach = [[false; 5]; 5];
            let mut types = Vec::new();
            for (i,row) in reach.iter_mut().enumerate() {
                row[i] = true;
                let mut parents = Vec::new();
                for (j,edge) in row.iter_mut().enumerate().take(i) {
                    if mask & (1 << bit) != 0 { parents.push(j); *edge = true; }
                    bit += 1;
                }
                types.push(Type { id: i, parents });
            }
            for k in 0..5 {
                let via = reach[k];
                for row in &mut reach {
                    if row[k] { for (cell, known) in row.iter_mut().zip(via) { *cell |= known; } }
                }
            }
            if !reach.iter().all(|row| row[0]) { continue; }
            let s = validate(&scope, &types, true).unwrap();
            let foreign = validate(&stale, &types, true).unwrap();
            let partial = validate(&scope, &types, false).unwrap();
            for p in 0..5 {
                for h in 0..5 {
                    for mode in modes {
                        for (ci, channel) in channels.iter().copied().enumerate() {
                            let compatible = reach.iter().enumerate()
                                .filter(|(t,row)| if mode == Payload::Exact { *t == p } else { row[p] })
                                .all(|(_,row)| row[h]);
                            let origin = Origin { channel, payload: s.key(p).unwrap(), mode };
                            let key = s.key(h).unwrap();
                            let mut l = Ledger::new(&s,&path,vec![origin.clone(),origin]).unwrap();
                            counts[0] += 1;
                            assert!(!l.claim(&path,0,channel,&key,4));
                            assert!(!l.issue(&stale,0));
                            assert!(l.issue(&path,0) && l.issue(&path,1));
                            assert!(!l.issue(&path,0));
                            assert!(!l.discharge(&path,0,&key,4,Disposition::Recovered));
                            assert!(!l.claim(&stale,0,channel,&key,4));
                            assert!(!l.claim(&path,0,channel,&foreign.key(h).unwrap(),4));
                            assert!(!l.claim(&path,0,channel,&key,4096));
                            assert!(!l.claim(&path,0,channels[(ci+1)%3],&key,4));
                            assert_eq!((l.outstanding(),l.state(0),l.state(1)),(2,Some(State::Pending),Some(State::Pending)));
                            assert_eq!(l.claim(&path,0,channel,&key,4),compatible);
                            assert_eq!((l.outstanding(),l.state(1),l.disposition(0)),(2,Some(State::Pending),None));
                            if compatible {
                                counts[1] += 1;
                                assert_eq!(l.state(0),Some(State::Claimed));
                                assert!(!l.claim(&path,0,channel,&key,4));
                                assert!(!l.discharge(&stale,0,&key,4,Disposition::Recovered));
                                assert!(!l.discharge(&path,0,&key,5,Disposition::Recovered));
                                assert!(!l.discharge(&path,0,&s.key((h+1)%5).unwrap(),4,Disposition::Recovered));
                                assert!(!l.discharge(&path,1,&key,4,Disposition::Recovered));
                                assert!(!l.discharge(&path,0,&foreign.key(h).unwrap(),4,Disposition::Recovered));
                                assert!(l.discharge(&path,0,&key,4,Disposition::Recovered));
                                assert!(!l.discharge(&path,0,&key,4,Disposition::Recovered));
                                assert!(!l.issue(&path,0));
                                assert_eq!((l.state(0),l.disposition(0),l.outstanding()),(Some(State::Discharged),Some(Disposition::Recovered),1));
                            } else {
                                counts[2] += 1;
                                assert_eq!((l.state(0),l.outstanding()),(Some(State::Pending),2));
                            }
                            let mut incomplete = Ledger::new(&partial,&path,vec![Origin {channel,payload:partial.key(p).unwrap(),mode}]).unwrap();
                            assert!(incomplete.issue(&path,0));
                            assert!(!incomplete.claim(&path,0,channel,&partial.key(h).unwrap(),4));
                            assert_eq!((incomplete.state(0),incomplete.outstanding()),(Some(State::Pending),1));
                        }
                    }
                }
            }
        }
        assert_eq!(counts,[70875,37017,33858]);
    }

    #[test]
    fn invalid_origins_slots_and_explicit_dispositions() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let s = validate(&scope,&[Type{id:0,parents:vec![]}],true).unwrap();
        let key = s.key(0).unwrap();
        let origin = Origin {channel:Channel::Throw,payload:key.clone(),mode:Payload::Exact};
        let bad = Origin {payload:Key{snapshot:scope,ordinal:0},..origin.clone()};
        assert!(Ledger::new(&s,&path,vec![bad]).is_err());
        assert!(Ledger::new(&s,&path,vec![origin.clone();5]).is_err());
        assert!(Ledger::new(&s,"bad",vec![]).is_err());
        let mut l = Ledger::new(&s,&path,vec![origin;3]).unwrap();
        assert!(!l.issue(&path,usize::MAX));
        assert!(!l.claim(&path,3,Channel::Throw,&key,0));
        assert!(!l.discharge(&path,3,&key,0,Disposition::Recovered));
        for (slot,d) in [Disposition::Recovered,Disposition::ErrorResponse,Disposition::Dismissed].into_iter().enumerate() {
            assert!(l.issue(&path,slot));
            assert!(l.claim(&path,slot,Channel::Throw,&key,0));
            assert_eq!(l.outstanding(),1);
            assert!(l.discharge(&path,slot,&key,0,d));
            assert_eq!(l.disposition(slot),Some(d));
            assert_eq!(l.outstanding(),0);
        }
    }

    #[test]
    fn trap_preserves_origin_and_responsibility() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let stale = "c".repeat(64);
        let s = validate(&scope, &[Type{id:0,parents:vec![]}], true).unwrap();
        let key = s.key(0).unwrap();
        for channel in [Channel::Throw, Channel::Raise, Channel::Err] {
            let origin = Origin { channel, payload:key.clone(), mode:Payload::Exact };
            let mut l = Ledger::new(&s,&path,vec![origin.clone(),origin.clone()]).unwrap();
            assert!(!l.trap(&path,0));
            assert!(l.issue(&path,0) && l.issue(&path,1));
            assert!(!l.trap(&stale,0));
            assert!(!l.trap(&path,usize::MAX));
            assert_eq!(l.trap(&path,0),channel == Channel::Throw);
            let effective = if channel == Channel::Throw { Channel::Err } else { channel };
            assert_eq!(l.origin(0),Some(&origin));
            assert_eq!(l.effective_channel(0),Some(effective));
            assert_eq!(l.effective_channel(1),Some(channel));
            assert_eq!(l.converted(0),Some(channel == Channel::Throw));
            assert_eq!(l.converted(1),Some(false));
            assert_eq!(l.outstanding(),2);
            assert!(!l.trap(&path,0));
            assert!(!l.discharge(&path,0,&key,1,Disposition::Recovered));
            if channel == Channel::Throw {
                assert!(!l.claim(&path,0,Channel::Throw,&key,1));
            }
            assert!(l.claim(&path,0,effective,&key,1));
            assert!(!l.trap(&path,0));
            assert_eq!(l.outstanding(),2);
            assert!(l.discharge(&path,0,&key,1,Disposition::Recovered));
            assert!(!l.trap(&path,0));
            assert_eq!(l.origin(0),Some(&origin));
            assert_eq!(l.converted(0),Some(channel == Channel::Throw));
            assert_eq!(l.outstanding(),1);
            assert_eq!(l.state(1),Some(State::Pending));
        }
    }
}

// Local atomic handoff reference. Opaque receipt identity is local to this
// instance; it is not a network credential or a durable runtime authority.
#[derive(Clone, Debug)]
pub struct TransferReceipt {
    instance: std::rc::Rc<()>,
    slot: usize,
    sequence: u64,
    sender: usize,
    receiver: usize,
}
struct HandoffSlot {
    owner: usize,
    sequence: u64,
    offer: Option<u64>,
}
pub struct HandoffLedger<'a> {
    ledger: Ledger<'a>,
    instance: std::rc::Rc<()>,
    open: [bool; 2],
    handoff: Vec<HandoffSlot>,
}
impl<'a> HandoffLedger<'a> {
    pub fn new(snapshot: &'a Snapshot, path: &str, origins: Vec<Origin>, owners: &[usize]) -> Result<Self, String> {
        if owners.len() != origins.len() || owners.iter().any(|&o| o >= 2) {
            return Err("invalid handoff owner inventory".into());
        }
        let ledger = Ledger::new(snapshot, path, origins)?;
        Ok(Self {
            ledger, instance: std::rc::Rc::new(()), open: [true; 2],
            handoff: owners.iter().map(|&owner| HandoffSlot { owner, sequence: 0, offer: None }).collect(),
        })
    }
    pub fn owner(&self, slot: usize) -> Option<usize> { self.handoff.get(slot).map(|h| h.owner) }
    pub fn state(&self, slot: usize) -> Option<State> { self.ledger.state(slot) }
    pub fn origin(&self, slot: usize) -> Option<&Origin> { self.ledger.origin(slot) }
    pub fn converted(&self, slot: usize) -> Option<bool> { self.ledger.converted(slot) }
    pub fn outstanding(&self) -> usize { self.ledger.outstanding() }
    pub fn is_open(&self, actor: usize) -> bool { self.open.get(actor).copied().unwrap_or(false) }
    fn available(&self, path: &str, actor: usize, slot: usize) -> bool {
        path == self.ledger.path && self.is_open(actor) &&
            self.handoff.get(slot).is_some_and(|h| h.owner == actor && h.offer.is_none())
    }
    pub fn issue(&mut self, path: &str, actor: usize, slot: usize) -> bool {
        self.available(path, actor, slot) && self.ledger.issue(path, slot)
    }
    pub fn trap(&mut self, path: &str, actor: usize, slot: usize) -> bool {
        self.available(path, actor, slot) && self.ledger.trap(path, slot)
    }
    pub fn claim(&mut self, path: &str, actor: usize, slot: usize, channel: Channel, handler: &Key, site: usize) -> bool {
        self.available(path, actor, slot) && self.ledger.claim(path, slot, channel, handler, site)
    }
    pub fn discharge(&mut self, path: &str, actor: usize, slot: usize, handler: &Key, site: usize, disposition: Disposition) -> bool {
        self.available(path, actor, slot) && self.ledger.discharge(path, slot, handler, site, disposition)
    }
    pub fn offer(&mut self, path: &str, sender: usize, receiver: usize, slot: usize) -> Option<TransferReceipt> {
        if !self.available(path, sender, slot) || sender == receiver || !self.is_open(receiver)
            || self.ledger.state(slot) != Some(State::Pending) { return None; }
        let h = self.handoff.get_mut(slot)?;
        let next = h.sequence.checked_add(1)?;
        h.sequence = next;
        h.offer = Some(next);
        Some(TransferReceipt { instance: self.instance.clone(), slot, sequence: next, sender, receiver })
    }
    fn live_receipt(&self, path: &str, receipt: &TransferReceipt) -> bool {
        path == self.ledger.path && std::rc::Rc::ptr_eq(&self.instance, &receipt.instance)
            && self.ledger.state(receipt.slot) == Some(State::Pending)
            && self.handoff.get(receipt.slot).is_some_and(|h| h.owner == receipt.sender && h.offer == Some(receipt.sequence))
    }
    pub fn accept(&mut self, path: &str, receiver: usize, receipt: &TransferReceipt) -> bool {
        if receiver != receipt.receiver || !self.is_open(receiver) || !self.live_receipt(path, receipt) { return false; }
        let h = &mut self.handoff[receipt.slot];
        h.owner = receiver;
        h.offer = None;
        true
    }
    pub fn cancel(&mut self, path: &str, sender: usize, receipt: &TransferReceipt) -> bool {
        if sender != receipt.sender || !self.is_open(sender) || !self.live_receipt(path, receipt) { return false; }
        self.handoff[receipt.slot].offer = None;
        true
    }
    pub fn close(&mut self, path: &str, actor: usize) -> bool {
        if path != self.ledger.path || !self.is_open(actor) || self.handoff.iter().enumerate().any(|(slot,h)|
            h.owner == actor && matches!(self.ledger.state(slot), Some(State::Pending | State::Claimed))) { return false; }
        self.open[actor] = false;
        true
    }
}

#[cfg(test)]
mod handoff_tests {
    use super::*;
    use crate::nominal_snapshot_reference::{validate, Type};

    #[test]
    fn transfer_preserves_responsibility_and_fences_stale_receipts() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let stale = "c".repeat(64);
        let s = validate(&scope, &[Type { id: 0, parents: vec![] }], true).unwrap();
        let k = s.key(0).unwrap();
        let origin = Origin { channel: Channel::Throw, payload: k.clone(), mode: Payload::Exact };
        let mut l = HandoffLedger::new(&s, &path, vec![origin.clone(), origin.clone()], &[0,1]).unwrap();
        let mut foreign = HandoffLedger::new(&s, &path, vec![origin.clone()], &[0]).unwrap();
        assert!(l.issue(&path,0,0) && l.issue(&path,1,1) && foreign.issue(&path,0,0));
        assert!(l.trap(&path,0,0));
        let old = l.offer(&path,0,1,0).unwrap();
        assert_eq!((l.owner(0),l.outstanding()),(Some(0),2));
        assert!(!l.close(&path,0));
        assert!(!l.claim(&path,0,0,Channel::Err,&k,0));
        assert!(!l.accept(&stale,1,&old));
        assert!(!l.accept(&path,0,&old));
        assert!(!foreign.accept(&path,1,&old));
        assert!(l.cancel(&path,0,&old));
        let new = l.offer(&path,0,1,0).unwrap();
        assert!(!l.accept(&path,1,&old));
        assert!(!l.cancel(&path,0,&old));
        assert!(l.accept(&path,1,&new));
        assert!(!l.accept(&path,1,&new));
        assert_eq!((l.owner(0),l.outstanding(),l.origin(0),l.converted(0)),(Some(1),2,Some(&origin),Some(true)));
        assert!(l.close(&path,0));
        assert!(!l.claim(&path,0,0,Channel::Err,&k,0));
        assert!(l.claim(&path,1,0,Channel::Err,&k,0));
        assert!(!l.close(&path,1));
        assert!(!l.discharge(&path,1,0,&k,1,Disposition::Recovered));
        assert!(l.discharge(&path,1,0,&k,0,Disposition::Recovered));
        assert_eq!((l.outstanding(),l.state(1)),(1,Some(State::Pending)));
        assert!(l.claim(&path,1,1,Channel::Throw,&k,0));
        assert!(l.discharge(&path,1,1,&k,0,Disposition::Recovered));
        assert!(l.close(&path,1));
        assert_eq!(l.outstanding(),0);
    }

    #[test]
    fn closed_receiver_and_sequence_exhaustion_are_failure_atomic() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let s = validate(&scope, &[Type { id: 0, parents: vec![] }], true).unwrap();
        let k = s.key(0).unwrap();
        let origin = Origin { channel: Channel::Throw, payload: k, mode: Payload::Exact };
        let mut l = HandoffLedger::new(&s, &path, vec![origin.clone()], &[0]).unwrap();
        assert!(l.issue(&path,0,0));
        let t = l.offer(&path,0,1,0).unwrap();
        assert!(l.close(&path,1));
        assert!(!l.accept(&path,1,&t));
        assert!(l.cancel(&path,0,&t));
        assert_eq!((l.owner(0),l.outstanding()),(Some(0),1));
        assert!(l.offer(&path,0,1,0).is_none());
        let mut fresh = HandoffLedger::new(&s,&path,vec![origin],&[0]).unwrap();
        assert!(fresh.issue(&path,0,0));
        fresh.handoff[0].sequence = u64::MAX;
        assert!(fresh.offer(&path,0,1,0).is_none());
        assert_eq!((fresh.handoff[0].sequence,fresh.handoff[0].offer,fresh.owner(0),fresh.outstanding()),(u64::MAX,None,Some(0),1));
    }
}
