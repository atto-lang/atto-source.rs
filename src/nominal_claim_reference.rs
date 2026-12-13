//! Structural, one-occurrence-per-slot claim/discharge reference.
//! Not compiler or runtime proof authority. No concurrent or recurring slots.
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
enum Status {
    Fresh,
    Pending,
    Claimed { handler: Key, site: usize },
    Discharged { disposition: Disposition },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Slot {
    origin: Origin,
    status: Status,
}

pub struct Ledger<'a> {
    snapshot: &'a Snapshot,
    path: String,
    slots: Vec<Slot>,
}

impl<'a> Ledger<'a> {
    /// The digest and origins are supplied structural inputs, not authenticated
    /// source correspondence. Invalid identities fail before any slot is issued.
    pub fn new(snapshot: &'a Snapshot, path: &str, origins: &[Origin]) -> Result<Self, String> {
        if path.len() != 64 || !path.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || origins.len() > 4 {
            return Err("invalid ledger binding or budget".into());
        }
        let mut slots = Vec::with_capacity(origins.len());
        for origin in origins {
            if snapshot.key(origin.payload.ordinal).as_ref() != Some(&origin.payload) {
                return Err("foreign origin".into());
            }
            slots.push(Slot { origin: origin.clone(), status: Status::Fresh });
        }
        Ok(Self { snapshot, path: path.into(), slots })
    }
    pub fn state(&self, slot: usize) -> Option<State> {
        self.slots.get(slot).map(|s| match &s.status {
            Status::Fresh => State::Fresh,
            Status::Pending => State::Pending,
            Status::Claimed { .. } => State::Claimed,
            Status::Discharged { .. } => State::Discharged,
        })
    }
    pub fn disposition(&self, slot: usize) -> Option<Disposition> {
        match &self.slots.get(slot)?.status {
            Status::Discharged { disposition } => Some(*disposition),
            _ => None,
        }
    }
    pub fn outstanding(&self) -> usize {
        self.slots.iter().filter(|s| matches!(&s.status, Status::Pending | Status::Claimed { .. })).count()
    }
    pub fn issue(&mut self, expected_path: &str, slot: usize) -> bool {
        if expected_path != self.path { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        if s.status != Status::Fresh { return false; }
        s.status = Status::Pending;
        true
    }
    pub fn claim(&mut self, expected_path: &str, slot: usize, channel: Channel, handler: &Key, site: usize) -> bool {
        if expected_path != self.path || site >= 4096 { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        if s.status != Status::Pending || channel != s.origin.channel
            || self.snapshot.match_keys(self.snapshot.digest(), &s.origin.payload, s.origin.mode, handler) != Evidence::Yes {
            return false;
        }
        s.status = Status::Claimed { handler: handler.clone(), site };
        true
    }
    /// Explicit modeled disposition, not evidence that recovery occurred.
    pub fn discharge(&mut self, expected_path: &str, slot: usize, handler: &Key, site: usize, disposition: Disposition) -> bool {
        if expected_path != self.path { return false; }
        let Some(s) = self.slots.get_mut(slot) else { return false; };
        if !matches!(&s.status, Status::Claimed { handler: h, site: t } if h == handler && *t == site) {
            return false;
        }
        s.status = Status::Discharged { disposition };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nominal_snapshot_reference::{validate, Type};

    #[test]
    fn java_claim_contract_against_independent_closure() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let stale = "c".repeat(64);
        let mut counts = (0usize, 0usize, 0usize);
        for mask in 0..1024u32 {
            let mut reach = [[false; 5]; 5];
            let mut types = Vec::new();
            let mut bit = 0;
            for (i, row) in reach.iter_mut().enumerate() {
                row[i] = true;
                let mut parents = Vec::new();
                for (j, edge) in row.iter_mut().take(i).enumerate() {
                    if mask & (1 << bit) != 0 {
                        parents.push(j);
                        *edge = true;
                    }
                    bit += 1;
                }
                types.push(Type { id: i, parents });
            }
            for k in 0..5 {
                let inherited = reach[k];
                for row in &mut reach {
                    if row[k] {
                        for (cell, value) in row.iter_mut().zip(inherited) { *cell |= value; }
                    }
                }
            }
            if !reach.iter().all(|row| row[0]) { continue; }
            let snapshot = validate(&scope, &types, true).unwrap();
            let foreign = validate(&stale, &types, true).unwrap();
            let partial = validate(&scope, &types, false).unwrap();
            for p in 0..5 {
                for h in 0..5 {
                    let handler = snapshot.key(h).unwrap();
                    for mode in [Payload::Exact, Payload::UpperBoundOpen, Payload::UpperBoundClosed] {
                        let compatible = reach.iter().enumerate().filter(|(t, row)| {
                            if mode == Payload::Exact { *t == p } else { row[p] }
                        }).all(|(_, row)| row[h]);
                        for (channel, wrong) in [(Channel::Throw,Channel::Raise),(Channel::Raise,Channel::Err),(Channel::Err,Channel::Throw)] {
                            counts.0 += 1;
                            let origin = Origin { channel, payload: snapshot.key(p).unwrap(), mode };
                            let mut ledger = Ledger::new(&snapshot, &path, &[origin.clone(), origin]).unwrap();
                            assert!(!ledger.claim(&path,0,channel,&handler,4));
                            assert!(!ledger.issue(&stale,0));
                            assert!(ledger.issue(&path,0));
                            assert!(ledger.issue(&path,1));
                            assert!(!ledger.issue(&path,0));
                            assert!(!ledger.discharge(&path,0,&handler,4,Disposition::Recovered));
                            assert!(!ledger.claim(&stale,0,channel,&handler,4));
                            assert!(!ledger.claim(&path,0,channel,&foreign.key(h).unwrap(),4));
                            assert!(!ledger.claim(&path,0,channel,&handler,4096));
                            assert!(!ledger.claim(&path,0,wrong,&handler,4));
                            assert_eq!(ledger.outstanding(),2);
                            assert_eq!(ledger.state(0),Some(State::Pending));
                            assert_eq!(ledger.claim(&path,0,channel,&handler,4),compatible);
                            assert_eq!(ledger.outstanding(),2);
                            assert_eq!(ledger.state(1),Some(State::Pending));
                            assert_eq!(ledger.disposition(0),None);
                            if compatible {
                                counts.1 += 1;
                                assert_eq!(ledger.state(0),Some(State::Claimed));
                                assert!(!ledger.claim(&path,0,channel,&handler,4));
                                for (pin,slot,key,site) in [
                                    (stale.as_str(),0,handler.clone(),4),
                                    (path.as_str(),0,handler.clone(),5),
                                    (path.as_str(),0,snapshot.key((h+1)%5).unwrap(),4),
                                    (path.as_str(),1,handler.clone(),4),
                                    (path.as_str(),0,foreign.key(h).unwrap(),4),
                                ] {
                                    assert!(!ledger.discharge(pin,slot,&key,site,Disposition::Recovered));
                                    assert_eq!(ledger.outstanding(),2);
                                    assert_eq!(ledger.state(0),Some(State::Claimed));
                                    assert_eq!(ledger.state(1),Some(State::Pending));
                                }
                                assert!(ledger.discharge(&path,0,&handler,4,Disposition::Recovered));
                                assert!(!ledger.discharge(&path,0,&handler,4,Disposition::Recovered));
                                assert!(!ledger.issue(&path,0));
                                assert_eq!(ledger.state(0),Some(State::Discharged));
                                assert_eq!(ledger.disposition(0),Some(Disposition::Recovered));
                                assert_eq!(ledger.outstanding(),1);
                            } else {
                                counts.2 += 1;
                                assert_eq!(ledger.state(0),Some(State::Pending));
                                assert_eq!(ledger.outstanding(),2);
                            }
                            let partial_origin = Origin { channel, payload: partial.key(p).unwrap(), mode };
                            let mut incomplete = Ledger::new(&partial,&path,&[partial_origin]).unwrap();
                            assert!(incomplete.issue(&path,0));
                            assert!(!incomplete.claim(&path,0,channel,&partial.key(h).unwrap(),4));
                            assert_eq!(incomplete.state(0),Some(State::Pending));
                            assert_eq!(incomplete.outstanding(),1);
                        }
                    }
                }
            }
        }
        assert_eq!(counts,(70875,37017,33858));
    }

    #[test]
    fn invalid_origins_and_four_slot_boundary() {
        let scope = "a".repeat(64);
        let path = "b".repeat(64);
        let types = [Type { id: 0, parents: vec![] }];
        let snapshot = validate(&scope,&types,true).unwrap();
        let foreign = validate(&path,&types,true).unwrap();
        let origin = Origin { channel: Channel::Throw, payload: snapshot.key(0).unwrap(), mode: Payload::Exact };
        assert!(Ledger::new(&snapshot,&path,&vec![origin.clone();5]).is_err());
        assert!(Ledger::new(&snapshot,"invalid",&[]).is_err());
        assert!(Ledger::new(&snapshot,&path,&[Origin { payload: foreign.key(0).unwrap(), ..origin.clone() }]).is_err());
        assert!(Ledger::new(&snapshot,&path,&[Origin { payload: Key { snapshot: snapshot.digest().into(), ordinal: 128 }, ..origin.clone() }]).is_err());
        let mut ledger = Ledger::new(&snapshot,&path,&vec![origin;4]).unwrap();
        let key = snapshot.key(0).unwrap();
        assert_eq!(ledger.state(4),None);
        assert!(!ledger.issue(&path,4));
        assert!(!ledger.claim(&path,4,Channel::Throw,&key,0));
        assert!(!ledger.discharge(&path,4,&key,0,Disposition::Recovered));
        for i in 0..4 { assert!(ledger.issue(&path,i)); }
        assert_eq!(ledger.outstanding(),4);
        assert!(ledger.claim(&path,3,Channel::Throw,&key,4095));
        assert!(ledger.discharge(&path,3,&key,4095,Disposition::ErrorResponse));
        assert_eq!(ledger.outstanding(),3);
        for i in 0..3 { assert_eq!(ledger.state(i),Some(State::Pending)); }
    }
}
