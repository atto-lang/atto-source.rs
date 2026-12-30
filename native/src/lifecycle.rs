//! Local supervisor lifecycle transitions for a serialized, trusted journal.
//! The caller validates authority and holds exclusive journal ownership from
//! loading the record through durable publication. Revision is a CAS input,
//! never a credential. External effects need independent fencing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Authority {
    actor: u64,
    supervisor: u64,
    revision: u64,
    asleep: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Turn,
    Hibernate,
    Handoff(u64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Denied {
    Invalid,
    Stale,
    Exhausted,
    AlreadyAsleep,
}

impl Authority {
    pub fn restore(
        actor: u64,
        supervisor: u64,
        revision: u64,
        asleep: bool,
    ) -> Result<Self, Denied> {
        if actor == 0 || supervisor == 0 || revision == 0 {
            return Err(Denied::Invalid);
        }
        Ok(Self {
            actor,
            supervisor,
            revision,
            asleep,
        })
    }
    pub fn actor(self) -> u64 {
        self.actor
    }
    pub fn supervisor(self) -> u64 {
        self.supervisor
    }
    pub fn revision(self) -> u64 {
        self.revision
    }
    pub fn asleep(self) -> bool {
        self.asleep
    }
    pub fn check(self, supervisor: u64, expected: u64) -> Result<(), Denied> {
        if self.supervisor != supervisor || self.revision != expected {
            return Err(Denied::Stale);
        }
        Ok(())
    }
    /// This stages the next record. Publish it only with the corresponding
    /// state, inbox and receipts. A failed turn cannot wake a dormant actor.
    pub fn stage(mut self, supervisor: u64, expected: u64, change: Change) -> Result<Self, Denied> {
        self.check(supervisor, expected)?;
        match change {
            Change::Hibernate if self.asleep => return Err(Denied::AlreadyAsleep),
            Change::Hibernate => self.asleep = true,
            Change::Turn => self.asleep = false,
            Change::Handoff(to) if to == 0 || to == self.supervisor => return Err(Denied::Invalid),
            Change::Handoff(to) => self.supervisor = to,
        }
        self.revision = self.revision.checked_add(1).ok_or(Denied::Exhausted)?;
        Ok(self)
    }
    /// A fork starts dormant under a separately authorized supervisor.
    /// Only detached state is inherited. The child journal must be empty.
    pub fn child(self, supervisor: u64, expected: u64, id: u64, to: u64) -> Result<Self, Denied> {
        self.check(supervisor, expected)?;
        if id == self.actor {
            return Err(Denied::Invalid);
        }
        Self::restore(id, to, 1, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_authority_stays_stale_after_round_trip() {
        let a = Authority::restore(1, 4, 1, false).unwrap();
        let b = a.stage(4, 1, Change::Handoff(5)).unwrap();
        let c = b.stage(5, 2, Change::Handoff(4)).unwrap();
        assert_eq!(c.stage(4, 1, Change::Turn), Err(Denied::Stale));
        assert_eq!(c.child(5, 3, 2, 9), Err(Denied::Stale));
        assert_eq!(c.child(4, 3, 1, 9), Err(Denied::Invalid));
        assert_eq!(c.stage(4, 3, Change::Handoff(4)), Err(Denied::Invalid));
    }
    #[test]
    fn exhausted_and_dormant_transitions() {
        let a = Authority::restore(1, 2, u64::MAX, true).unwrap();
        assert_eq!(a.stage(2, u64::MAX, Change::Turn), Err(Denied::Exhausted));
        assert_eq!(
            a.stage(2, u64::MAX, Change::Hibernate),
            Err(Denied::AlreadyAsleep)
        );
        let child = a.child(2, u64::MAX, 7, 3).unwrap();
        assert!(child.asleep());
        assert!(!child.stage(3, 1, Change::Turn).unwrap().asleep());
    }
}
