//! Bounded host reference for nominal occurrences and cleanup causality.
//! Not production runtime memory ownership, async transfer, or proof authority.
use crate::nominal_claim_ledger::{Channel, Disposition, Ledger, Origin, State};
use crate::nominal_snapshot_reference::{Key, Snapshot};
use std::rc::Rc;

#[derive(Clone, Debug)]
pub struct Token { owner: Rc<()>, slot: usize, sequence: u64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason { WrongPath, InvalidOrigin, InvalidParent, Capacity, SequenceExhausted }

#[derive(Debug)]
pub struct Refused { pub reason: RefusalReason, pub origin: Origin }

struct Entry<'a> {
    sequence: u64,
    parent: Option<(usize, u64)>,
    ledger: Ledger<'a>,
}

pub struct Occurrences<'a> {
    snapshot: &'a Snapshot,
    path: String,
    owner: Rc<()>,
    entries: [Option<Entry<'a>>; 4],
    last: u64,
    limit: u64,
}

impl<'a> Occurrences<'a> {
    pub fn new(snapshot: &'a Snapshot, path: &str, limit: u64) -> Result<Self, String> {
        let _ = Ledger::new(snapshot, path, vec![])?;
        Ok(Self { snapshot, path: path.to_owned(), owner: Rc::new(()),
            entries: std::array::from_fn(|_| None), last: 0, limit })
    }
    fn index(&self, path: &str, token: &Token) -> Option<usize> {
        if path != self.path || !Rc::ptr_eq(&self.owner, &token.owner) { return None; }
        let entry = self.entries.get(token.slot)?.as_ref()?;
        (entry.sequence == token.sequence).then_some(token.slot)
    }
    pub fn issue(&mut self, path: &str, origin: Origin) -> Result<Token, Refused> {
        self.admit(path, origin, None)
    }
    pub fn issue_cleanup(&mut self, path: &str, primary: &Token, origin: Origin) -> Result<Token, Refused> {
        if path != self.path { return Err(Refused { reason: RefusalReason::WrongPath, origin }); }
        let Some(index) = self.index(path, primary) else {
            return Err(Refused { reason: RefusalReason::InvalidParent, origin });
        };
        if !matches!(self.entries[index].as_ref().unwrap().ledger.state(0),
            Some(State::Pending | State::Claimed)) {
            return Err(Refused { reason: RefusalReason::InvalidParent, origin });
        }
        self.admit(path, origin, Some((index, primary.sequence)))
    }
    fn admit(&mut self, path: &str, origin: Origin, parent: Option<(usize, u64)>) -> Result<Token, Refused> {
        if path != self.path { return Err(Refused { reason: RefusalReason::WrongPath, origin }); }
        if self.snapshot.key(origin.payload.ordinal).as_ref() != Some(&origin.payload) {
            return Err(Refused { reason: RefusalReason::InvalidOrigin, origin });
        }
        let Some(slot) = self.entries.iter().position(Option::is_none) else {
            return Err(Refused { reason: RefusalReason::Capacity, origin });
        };
        let Some(sequence) = self.last.checked_add(1).filter(|&n| n <= self.limit) else {
            return Err(Refused { reason: RefusalReason::SequenceExhausted, origin });
        };
        let Ok(mut ledger) = Ledger::new(self.snapshot, path, vec![origin.clone()]) else {
            return Err(Refused { reason: RefusalReason::InvalidOrigin, origin });
        };
        if !ledger.issue(path, 0) { return Err(Refused { reason: RefusalReason::InvalidOrigin, origin }); }
        let token = Token { owner: self.owner.clone(), slot, sequence };
        self.entries[slot] = Some(Entry { sequence, parent, ledger });
        self.last = sequence;
        Ok(token)
    }
    pub fn state(&self, path: &str, token: &Token) -> Option<State> {
        self.entries[self.index(path, token)?].as_ref()?.ledger.state(0)
    }
    pub fn outstanding(&self) -> usize {
        self.entries.iter().flatten().map(|e| e.ledger.outstanding()).sum()
    }
    pub fn origin(&self, path: &str, token: &Token) -> Option<&Origin> {
        self.entries[self.index(path, token)?].as_ref()?.ledger.origin(0)
    }
    pub fn converted(&self, path: &str, token: &Token) -> Option<bool> {
        self.entries[self.index(path, token)?].as_ref()?.ledger.converted(0)
    }
    pub fn trap(&mut self, path: &str, token: &Token) -> bool {
        let Some(i) = self.index(path, token) else { return false; };
        self.entries[i].as_mut().unwrap().ledger.trap(path, 0)
    }
    pub fn claim(&mut self, path: &str, token: &Token, channel: Channel, handler: &Key, site: usize) -> bool {
        let Some(i) = self.index(path, token) else { return false; };
        self.entries[i].as_mut().unwrap().ledger.claim(path, 0, channel, handler, site)
    }
    pub fn discharge(&mut self, path: &str, token: &Token, handler: &Key, site: usize, disposition: Disposition) -> bool {
        let Some(i) = self.index(path, token) else { return false; };
        self.entries[i].as_mut().unwrap().ledger.discharge(path, 0, handler, site, disposition)
    }
    /// Retire only a discharged occurrence with no remaining direct child.
    /// By induction, any surviving descendant pins its parent chain.
    pub fn retire(&mut self, path: &str, token: &Token) -> bool {
        let Some(i) = self.index(path, token) else { return false; };
        if self.entries[i].as_ref().unwrap().ledger.state(0) != Some(State::Discharged)
            || self.entries.iter().flatten().any(|e| e.parent == Some((i, token.sequence))) {
            return false;
        }
        self.entries[i] = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nominal_snapshot_reference::{validate, Payload, Type};
    #[test]
    fn bounded_reuse_and_foreign_tokens() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let s = validate(&scope, &[Type{id:0,parents:vec![]}], true).unwrap();
        let key = s.key(0).unwrap();
        let origin = Origin { channel: Channel::Throw, payload:key.clone(), mode:Payload::Exact };
        let mut l = Occurrences::new(&s,&path,10000).unwrap();
        let mut other = Occurrences::new(&s,&path,10000).unwrap();
        let foreign = other.issue(&path,origin.clone()).unwrap();
        let mut old = None;
        for _ in 0..10000 {
            let t = l.issue(&path,origin.clone()).unwrap();
            assert!(!l.trap(&path,&foreign));
            if let Some(old) = &old { assert!(!l.trap(&path,old)); }
            assert!(l.trap(&path,&t));
            assert!(!l.retire(&path,&t));
            assert!(l.claim(&path,&t,Channel::Err,&key,1));
            assert_eq!(l.outstanding(),1);
            assert!(l.discharge(&path,&t,&key,1,Disposition::Recovered));
            assert!(l.retire(&path,&t));
            old = Some(t);
        }
        assert_eq!(l.outstanding(),0);
        let refused = l.issue(&path,origin.clone()).unwrap_err();
        assert_eq!(refused.reason,RefusalReason::SequenceExhausted);
        assert_eq!(refused.origin,origin);
    }

    #[test]
    fn cleanup_keeps_causal_chain_and_refused_origin() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let s = validate(&scope, &[Type{id:0,parents:vec![]}], true).unwrap();
        let key = s.key(0).unwrap();
        let origin = Origin { channel:Channel::Throw,payload:key.clone(),mode:Payload::Exact };
        let mut l = Occurrences::new(&s,&path,8).unwrap();
        let a = l.issue(&path,origin.clone()).unwrap();
        let b = l.issue_cleanup(&path,&a,origin.clone()).unwrap();
        let c = l.issue_cleanup(&path,&b,origin.clone()).unwrap();
        let d = l.issue(&path,origin.clone()).unwrap();
        let refused = l.issue_cleanup(&path,&a,origin.clone()).unwrap_err();
        assert_eq!(refused.reason,RefusalReason::Capacity);
        assert_eq!(refused.origin,origin);
        assert_eq!(l.outstanding(),4);
        assert!(l.trap(&path,&a));
        assert_eq!(l.origin(&path,&a),Some(&origin));
        assert_eq!(l.converted(&path,&b),Some(false));
        for (t,channel) in [(&a,Channel::Err),(&b,Channel::Throw),(&c,Channel::Throw),(&d,Channel::Throw)] {
            assert!(l.claim(&path,t,channel,&key,1));
            assert!(l.discharge(&path,t,&key,1,Disposition::Recovered));
        }
        assert!(!l.retire(&path,&a));
        assert!(!l.retire(&path,&b));
        assert_eq!(l.issue_cleanup(&path,&a,origin.clone()).unwrap_err().reason,RefusalReason::InvalidParent);
        assert!(l.retire(&path,&c));
        assert!(l.retire(&path,&b));
        assert!(l.retire(&path,&a));
        assert!(l.retire(&path,&d));
        assert_eq!(l.outstanding(),0);
        assert_eq!(l.state(&path,&a),None);
        assert_eq!(l.issue("bad",origin.clone()).unwrap_err().origin,origin);
    }
}
