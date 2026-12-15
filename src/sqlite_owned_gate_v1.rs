//! Host-only SQLite handle/async completion admission candidate.
//! Does not enable SQLite imports or implement a storage or transport provider.
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Owner {
    tenant: u64,
    actor: u64,
    incarnation: u64,
    issuer: Arc<()>,
}
impl Owner {
    /// Trusted runtime only; never construct from unauthenticated guest fields.
    pub fn new(tenant: u64, actor: u64, incarnation: u64) -> Result<Self, Error> {
        if tenant == 0 || actor == 0 || incarnation == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self { tenant, actor, incarnation, issuer: Arc::new(()) })
    }
    fn same(&self, other: &Self) -> bool {
        self.tenant == other.tenant && self.actor == other.actor
            && self.incarnation == other.incarnation
            && Arc::ptr_eq(&self.issuer, &other.issuer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { Invalid, Foreign, Retired, Busy, Stale, Cancelled, Exhausted }

#[derive(Debug)]
pub struct Ticket {
    issuer: Arc<()>,
    id: u64,
}
struct Flight { id: u64, cancelled: bool }

pub struct SqliteOwnedGate<T> {
    owner: Owner,
    issuer: Arc<()>,
    store: Option<T>,
    next: u64,
    flight: Option<Flight>,
}
impl<T> SqliteOwnedGate<T> {
    pub fn new(owner: &Owner, store: T) -> Self {
        Self { owner: owner.clone(), issuer: Arc::new(()), store: Some(store), next: 1, flight: None }
    }
    fn check(&self, owner: &Owner) -> Result<(), Error> {
        if !self.owner.same(owner) { return Err(Error::Foreign); }
        if self.store.is_none() { return Err(Error::Retired); }
        Ok(())
    }
    /// Scoped host access. Guest code must not be able to supply this closure.
    /// Provider must not retain a transaction or loan over a network suspension.
    pub fn with_store<R>(&mut self, owner: &Owner, f: impl FnOnce(&mut T) -> R) -> Result<R, Error> {
        self.check(owner)?;
        Ok(f(self.store.as_mut().ok_or(Error::Retired)?))
    }
    /// Trusted caller has already copied and durably admitted the operation.
    pub fn begin_push(&mut self, owner: &Owner) -> Result<Ticket, Error> {
        self.check(owner)?;
        if self.flight.is_some() { return Err(Error::Busy); }
        let id = self.next;
        self.next = id.checked_add(1).ok_or(Error::Exhausted)?;
        self.flight = Some(Flight { id, cancelled: false });
        Ok(Ticket { issuer: self.issuer.clone(), id })
    }
    fn check_ticket(&self, owner: &Owner, ticket: &Ticket) -> Result<(), Error> {
        self.check(owner)?;
        if !Arc::ptr_eq(&self.issuer, &ticket.issuer)
            || self.flight.as_ref().map(|f| f.id) != Some(ticket.id) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Cancellation prevents ACK, but does not release transport credit.
    pub fn cancel(&mut self, owner: &Owner, ticket: &Ticket) -> Result<(), Error> {
        self.check_ticket(owner, ticket)?;
        self.flight.as_mut().ok_or(Error::Stale)?.cancelled = true;
        Ok(())
    }
    /// Called by the trusted transport ONLY when its request is retired.
    /// The closure must authenticate and compare complete durable receipt identity.
    pub fn finish<R>(&mut self, owner: &Owner, ticket: &Ticket,
        settle: impl FnOnce(&mut T) -> R) -> Result<R, Error> {
        self.check_ticket(owner, ticket)?;
        let flight = self.flight.take().ok_or(Error::Stale)?;
        if flight.cancelled { return Err(Error::Cancelled); }
        self.with_store(owner, settle)
    }
    /// Retiring the owner drops the local handle; external runtime still drains
    /// network transport before reclaiming any global in-flight credit.
    pub fn retire(&mut self, owner: &Owner) -> Result<(), Error> {
        self.check(owner)?;
        self.flight = None;
        self.store = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ownership_and_issuer() {
        let owner = Owner::new(1, 2, 3).unwrap();
        let mut gate = SqliteOwnedGate::new(&owner, 0);
        for ids in [(2,2,3),(1,4,3),(1,2,4),(1,2,3)] {
            let other = Owner::new(ids.0, ids.1, ids.2).unwrap();
            assert_eq!(gate.with_store(&other, |_| panic!("foreign access")), Err::<(),_>(Error::Foreign));
        }
        assert_eq!(gate.with_store(&owner.clone(), |n| {*n += 1; *n}), Ok(1));
        assert!(Owner::new(0, 2, 3).is_err());
    }
    #[test]
    fn cancel_drain_replay_and_cross_gate() {
        let owner = Owner::new(1, 2, 3).unwrap();
        let mut a = SqliteOwnedGate::new(&owner, 0);
        let mut b = SqliteOwnedGate::new(&owner, 0);
        let ticket = a.begin_push(&owner).unwrap();
        let other = b.begin_push(&owner).unwrap();
        assert_eq!(a.finish(&owner, &other, |_| panic!("foreign ticket")), Err::<(),_>(Error::Stale));
        a.cancel(&owner, &ticket).unwrap();
        assert_eq!(a.begin_push(&owner).unwrap_err(), Error::Busy);
        assert_eq!(a.finish(&owner, &ticket, |_| panic!("cancelled ACK")), Err::<(),_>(Error::Cancelled));
        let next = a.begin_push(&owner).unwrap();
        assert_eq!(a.finish(&owner, &ticket, |_| panic!("stale ACK")), Err::<(),_>(Error::Stale));
        assert_eq!(a.finish(&owner, &next, |n| {*n += 1; *n}), Ok(1));
        assert_eq!(a.finish(&owner, &next, |_| panic!("duplicate completion")), Err::<(),_>(Error::Stale));
    }
    #[test]
    fn retirement_and_exhaustion() {
        let owner = Owner::new(1, 2, 3).unwrap();
        let mut gate = SqliteOwnedGate::new(&owner, ());
        gate.next = u64::MAX;
        assert_eq!(gate.begin_push(&owner).unwrap_err(), Error::Exhausted);
        gate.next = 1;
        let ticket = gate.begin_push(&owner).unwrap();
        gate.retire(&owner).unwrap();
        assert_eq!(gate.finish(&owner, &ticket, |_| panic!("retired ACK")), Err::<(),_>(Error::Retired));
        assert_eq!(gate.begin_push(&owner).unwrap_err(), Error::Retired);
    }
}
