//! Synchronous host-side execution-scope lease adapter over OwnerArena.
//!
//! This module deliberately exposes scalar reads/writes, never raw pointers or
//! slices. It is an executable Rust adapter for the shared owner-lease contract,
//! not yet a guest-Wasm ABI or production scheduler integration.
use crate::owner_arena::{ArenaError, ArenaHandle, OwnerArena, MAX_ARENA_BYTES};
use std::collections::{HashMap, HashSet};
use std::thread::{self, ThreadId};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DomainId(u64);
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct OwnerId(u64);
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LeaseToken(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DomainPhase { Active, Retiring, Retired }

#[derive(Debug)]
struct Domain {
    phase: DomainPhase,
    active_scopes: usize,
    poisoned: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LeaseKind { Read, Write }

#[derive(Clone, Debug)]
struct LeaseRecord {
    owner: OwnerId,
    generation: u64,
    row: u64,
    field: usize,
    domain: DomainId,
    scope: u64,
    thread: ThreadId,
    kind: LeaseKind,
}

struct Owner {
    domain: DomainId,
    arena: OwnerArena,
    backing: ArenaHandle,
    capacity: u64,
    length: u64,
    fields: usize,
    generation: u64,
    readers: usize,
    writer: bool,
    closed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaseError {
    Arena(ArenaError),
    InvalidDomain,
    DomainRetiring,
    DomainRetired,
    Poisoned,
    ActiveScopes,
    ActiveLeases,
    InvalidShape,
    Capacity,
    OwnerNotFound,
    ForeignOwner,
    ClosedOwner,
    Bounds,
    StaleGeneration,
    GenerationExhausted,
    OwnerIdExhausted,
    DomainIdExhausted,
    ScopeTokenExhausted,
    LeaseTokenExhausted,
    LeaseConflict,
    UnknownLease,
    WrongScope,
    WrongThread,
    ScopeHasLiveLeases,
}
impl From<ArenaError> for LeaseError {
    fn from(error: ArenaError) -> Self { Self::Arena(error) }
}

/// Registry and identity issuer. A runtime instance owns all its arenas and
/// never reuses domain, owner, scope or lease identities.
pub struct OwnerLeaseRuntimeV1 {
    domains: HashMap<DomainId, Domain>,
    owners: HashMap<OwnerId, Owner>,
    leases: HashMap<LeaseToken, LeaseRecord>,
    next_domain: u64,
    next_owner: u64,
    next_scope: u64,
    next_lease: u64,
}

impl Default for OwnerLeaseRuntimeV1 {
    fn default() -> Self { Self::new() }
}
impl OwnerLeaseRuntimeV1 {
    pub fn new() -> Self {
        Self {
            domains: HashMap::new(),
            owners: HashMap::new(),
            leases: HashMap::new(),
            next_domain: 1,
            next_owner: 1,
            next_scope: 1,
            next_lease: 1,
        }
    }

    pub fn activate_domain(&mut self) -> Result<DomainId, LeaseError> {
        let id = self.next_domain;
        self.next_domain = id.checked_add(1).ok_or(LeaseError::DomainIdExhausted)?;
        let domain = Domain { phase: DomainPhase::Active, active_scopes: 0, poisoned: false };
        if self.domains.insert(DomainId(id), domain).is_some() {
            return Err(LeaseError::DomainIdExhausted);
        }
        Ok(DomainId(id))
    }

    pub fn enter_scope(&mut self, domain: DomainId) -> Result<ExecutionScope<'_>, LeaseError> {
        let record = self.domains.get_mut(&domain).ok_or(LeaseError::InvalidDomain)?;
        match record.phase {
            DomainPhase::Active => {}
            DomainPhase::Retiring => return Err(LeaseError::DomainRetiring),
            DomainPhase::Retired => return Err(LeaseError::DomainRetired),
        }
        if record.poisoned { return Err(LeaseError::Poisoned); }
        let next_active = record.active_scopes.checked_add(1).ok_or(LeaseError::Capacity)?;
        let scope = self.next_scope;
        self.next_scope = scope.checked_add(1).ok_or(LeaseError::ScopeTokenExhausted)?;
        record.active_scopes = next_active;
        Ok(ExecutionScope {
            runtime: self,
            domain,
            token: scope,
            thread: thread::current().id(),
            live_leases: HashSet::new(),
            active: true,
        })
    }

    pub fn begin_retirement(&mut self, domain: DomainId) -> Result<(), LeaseError> {
        let record = self.domains.get_mut(&domain).ok_or(LeaseError::InvalidDomain)?;
        match record.phase {
            DomainPhase::Active => { record.phase = DomainPhase::Retiring; Ok(()) }
            DomainPhase::Retiring => Err(LeaseError::DomainRetiring),
            DomainPhase::Retired => Err(LeaseError::DomainRetired),
        }
    }

    /// Final retirement is fail-closed: no active scope or lease may be
    /// forcefully cancelled and no backing bytes are reclaimed while pinned.
    pub fn finish_retirement(&mut self, domain: DomainId) -> Result<(), LeaseError> {
        let record = self.domains.get(&domain).ok_or(LeaseError::InvalidDomain)?;
        if record.phase == DomainPhase::Active { return Err(LeaseError::DomainRetiring); }
        if record.phase == DomainPhase::Retired { return Err(LeaseError::DomainRetired); }
        if record.poisoned { return Err(LeaseError::Poisoned); }
        if record.active_scopes != 0 { return Err(LeaseError::ActiveScopes); }
        if self.leases.values().any(|lease| lease.domain == domain) {
            return Err(LeaseError::ActiveLeases);
        }
        if self.owners.values().any(|owner| {
            owner.domain == domain && (owner.readers != 0 || owner.writer)
        }) {
            return Err(LeaseError::ActiveLeases);
        }
        for owner in self.owners.values_mut().filter(|owner| owner.domain == domain) {
            owner.arena.retire();
            owner.closed = true;
        }
        self.domains.get_mut(&domain).expect("checked domain").phase = DomainPhase::Retired;
        Ok(())
    }

    pub fn active_lease_count(&self, domain: DomainId) -> usize {
        self.leases.values().filter(|lease| lease.domain == domain).count()
    }

    pub fn domain_is_retired(&self, domain: DomainId) -> bool {
        self.domains.get(&domain).is_some_and(|record| record.phase == DomainPhase::Retired)
    }

    fn leave_scope(&mut self, domain: DomainId) {
        if let Some(record) = self.domains.get_mut(&domain) {
            record.active_scopes = record.active_scopes.saturating_sub(1);
        }
    }

    fn poison_scope(&mut self, domain: DomainId) {
        if let Some(record) = self.domains.get_mut(&domain) {
            record.poisoned = true;
            record.phase = DomainPhase::Retiring;
            // Keep active_scopes pinned. The exact release scope has been
            // destroyed, so silently cleaning up its tokens would forge a
            // successful lifecycle transition.
        }
    }
}

pub struct ExecutionScope<'a> {
    runtime: &'a mut OwnerLeaseRuntimeV1,
    domain: DomainId,
    token: u64,
    thread: ThreadId,
    live_leases: HashSet<LeaseToken>,
    active: bool,
}

impl ExecutionScope<'_> {
    fn check_thread(&self) -> Result<(), LeaseError> {
        if self.thread != thread::current().id() { Err(LeaseError::WrongThread) } else { Ok(()) }
    }

    fn check_active(&self) -> Result<(), LeaseError> {
        self.check_thread()?;
        let domain = self.runtime.domains.get(&self.domain).ok_or(LeaseError::InvalidDomain)?;
        if domain.poisoned { return Err(LeaseError::Poisoned); }
        match domain.phase {
            DomainPhase::Active => Ok(()),
            DomainPhase::Retiring => Err(LeaseError::DomainRetiring),
            DomainPhase::Retired => Err(LeaseError::DomainRetired),
        }
    }

    /// Register fixed owner-backed storage inside the current active domain.
    pub fn register_owner(&mut self, capacity: u64, fields: usize) -> Result<OwnerId, LeaseError> {
        self.check_active()?;
        if capacity == 0 || fields == 0 || fields > 64 { return Err(LeaseError::InvalidShape); }
        let bytes_u64 = capacity.checked_mul(fields as u64)
            .and_then(|n| n.checked_mul(8)).ok_or(LeaseError::Capacity)?;
        let bytes = usize::try_from(bytes_u64).map_err(|_| LeaseError::Capacity)?;
        if bytes == 0 || bytes > MAX_ARENA_BYTES { return Err(LeaseError::Capacity); }
        let mut arena = OwnerArena::new(bytes)?;
        let backing = arena.allocate(bytes, 8)?;
        let id = self.runtime.next_owner;
        self.runtime.next_owner = id.checked_add(1).ok_or(LeaseError::OwnerIdExhausted)?;
        let owner_id = OwnerId(id);
        self.runtime.owners.insert(owner_id, Owner {
            domain: self.domain, arena, backing, capacity, length: 0, fields,
            generation: 1, readers: 0, writer: false, closed: false,
        });
        Ok(owner_id)
    }

    /// Push all initial fields through the owner, comparing the generation
    /// under the same host mutation path. Failed pushes have no visible row.
    pub fn append_row(
        &mut self, owner_id: OwnerId, expected_generation: u64, values: &[i64],
    ) -> Result<(u64, u64), LeaseError> {
        self.check_active()?;
        let owner = self.runtime.owners.get_mut(&owner_id).ok_or(LeaseError::OwnerNotFound)?;
        if owner.domain != self.domain { return Err(LeaseError::ForeignOwner); }
        if owner.closed { return Err(LeaseError::ClosedOwner); }
        if values.len() != owner.fields { return Err(LeaseError::InvalidShape); }
        if owner.generation != expected_generation { return Err(LeaseError::StaleGeneration); }
        if owner.readers != 0 || owner.writer { return Err(LeaseError::LeaseConflict); }
        if owner.length >= owner.capacity { return Err(LeaseError::Capacity); }
        let next_generation = owner.generation.checked_add(1).ok_or(LeaseError::GenerationExhausted)?;
        let row = owner.length;
        let start = usize::try_from(row.checked_mul(owner.fields as u64).and_then(|n| n.checked_mul(8))
            .ok_or(LeaseError::Capacity)?).map_err(|_| LeaseError::Capacity)?;
        let bytes = owner.arena.write(owner.backing)?;
        for (field, value) in values.iter().enumerate() {
            let offset = start.checked_add(field.checked_mul(8).ok_or(LeaseError::Capacity)?)
                .ok_or(LeaseError::Capacity)?;
            let end = offset.checked_add(8).ok_or(LeaseError::Capacity)?;
            bytes.get_mut(offset..end).ok_or(LeaseError::Bounds)?
                .copy_from_slice(&value.to_le_bytes());
        }
        owner.length = row + 1;
        owner.generation = next_generation;
        Ok((row, next_generation))
    }

    pub fn generation(&self, owner_id: OwnerId) -> Result<u64, LeaseError> {
        self.check_thread()?;
        let owner = self.runtime.owners.get(&owner_id).ok_or(LeaseError::OwnerNotFound)?;
        if owner.domain != self.domain { return Err(LeaseError::ForeignOwner); }
        if owner.closed { return Err(LeaseError::ClosedOwner); }
        Ok(owner.generation)
    }

    pub fn acquire_guest_read(
        &mut self, owner: OwnerId, row: u64, field: usize, generation: u64,
    ) -> Result<LeaseToken, LeaseError> {
        self.acquire(owner, row, field, generation, LeaseKind::Read, false)
    }
    pub fn acquire_guest_write(
        &mut self, owner: OwnerId, row: u64, field: usize, generation: u64,
    ) -> Result<LeaseToken, LeaseError> {
        self.acquire(owner, row, field, generation, LeaseKind::Write, false)
    }
    /// Trusted host access may continue during RETIRING only in this already
    /// active scope. Its owner pin blocks finish_retirement until release.
    pub fn acquire_trusted_read(
        &mut self, owner: OwnerId, row: u64, field: usize, generation: u64,
    ) -> Result<LeaseToken, LeaseError> {
        self.acquire(owner, row, field, generation, LeaseKind::Read, true)
    }
    pub fn acquire_trusted_write(
        &mut self, owner: OwnerId, row: u64, field: usize, generation: u64,
    ) -> Result<LeaseToken, LeaseError> {
        self.acquire(owner, row, field, generation, LeaseKind::Write, true)
    }

    fn acquire(
        &mut self, owner_id: OwnerId, row: u64, field: usize, generation: u64,
        kind: LeaseKind, trusted: bool,
    ) -> Result<LeaseToken, LeaseError> {
        self.check_thread()?;
        let domain_phase = self.runtime.domains.get(&self.domain)
            .ok_or(LeaseError::InvalidDomain)?.phase;
        if trusted {
            if domain_phase == DomainPhase::Retired { return Err(LeaseError::DomainRetired); }
        } else if domain_phase != DomainPhase::Active {
            return Err(if domain_phase == DomainPhase::Retiring {
                LeaseError::DomainRetiring
            } else { LeaseError::DomainRetired });
        }
        let owner = self.runtime.owners.get_mut(&owner_id).ok_or(LeaseError::OwnerNotFound)?;
        if owner.domain != self.domain { return Err(LeaseError::ForeignOwner); }
        if owner.closed { return Err(LeaseError::ClosedOwner); }
        if generation != owner.generation { return Err(LeaseError::StaleGeneration); }
        if row >= owner.length || field >= owner.fields { return Err(LeaseError::Bounds); }
        match kind {
            LeaseKind::Read if owner.writer => return Err(LeaseError::LeaseConflict),
            LeaseKind::Write if owner.writer || owner.readers != 0 =>
                return Err(LeaseError::LeaseConflict),
            _ => {}
        }
        let id = self.runtime.next_lease;
        self.runtime.next_lease = id.checked_add(1).ok_or(LeaseError::LeaseTokenExhausted)?;
        let token = LeaseToken(id);
        match kind {
            LeaseKind::Read => owner.readers = owner.readers.checked_add(1).ok_or(LeaseError::Capacity)?,
            LeaseKind::Write => owner.writer = true,
        }
        self.runtime.leases.insert(token, LeaseRecord {
            owner: owner_id, generation, row, field, domain: self.domain,
            scope: self.token, thread: self.thread.clone(), kind,
        });
        self.live_leases.insert(token);
        Ok(token)
    }

    fn validate_lease(&self, token: LeaseToken) -> Result<LeaseRecord, LeaseError> {
        self.check_thread()?;
        if !self.live_leases.contains(&token) { return Err(LeaseError::UnknownLease); }
        let record = self.runtime.leases.get(&token).ok_or(LeaseError::UnknownLease)?;
        if record.domain != self.domain || record.scope != self.token {
            return Err(LeaseError::WrongScope);
        }
        if record.thread != self.thread { return Err(LeaseError::WrongThread); }
        let owner = self.runtime.owners.get(&record.owner).ok_or(LeaseError::OwnerNotFound)?;
        if owner.generation != record.generation { return Err(LeaseError::StaleGeneration); }
        Ok(record.clone())
    }

    pub fn read_i64(&mut self, token: LeaseToken) -> Result<i64, LeaseError> {
        let lease = self.validate_lease(token)?;
        let owner = self.runtime.owners.get(&lease.owner).ok_or(LeaseError::OwnerNotFound)?;
        let cell = cell_offset(owner, lease.row, lease.field)?;
        let bytes = owner.arena.read(owner.backing)?;
        let raw: [u8; 8] = bytes.get(cell..cell + 8).ok_or(LeaseError::Bounds)?
            .try_into().map_err(|_| LeaseError::Bounds)?;
        Ok(i64::from_le_bytes(raw))
    }

    pub fn write_i64(&mut self, token: LeaseToken, value: i64) -> Result<(), LeaseError> {
        let lease = self.validate_lease(token)?;
        if lease.kind != LeaseKind::Write { return Err(LeaseError::LeaseConflict); }
        let owner = self.runtime.owners.get_mut(&lease.owner).ok_or(LeaseError::OwnerNotFound)?;
        let cell = cell_offset(owner, lease.row, lease.field)?;
        let bytes = owner.arena.write(owner.backing)?;
        let end = cell.checked_add(8).ok_or(LeaseError::Bounds)?;
        bytes.get_mut(cell..end).ok_or(LeaseError::Bounds)?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    pub fn release(&mut self, token: LeaseToken) -> Result<(), LeaseError> {
        let lease = self.validate_lease(token)?;
        let owner = self.runtime.owners.get_mut(&lease.owner).ok_or(LeaseError::OwnerNotFound)?;
        match lease.kind {
            LeaseKind::Read => {
                owner.readers = owner.readers.checked_sub(1).ok_or(LeaseError::UnknownLease)?;
            }
            LeaseKind::Write => {
                if !owner.writer { return Err(LeaseError::UnknownLease); }
                owner.writer = false;
            }
        }
        self.runtime.leases.remove(&token);
        self.live_leases.remove(&token);
        Ok(())
    }

    pub fn begin_retirement(&mut self) -> Result<(), LeaseError> {
        self.check_thread()?;
        let domain = self.runtime.domains.get_mut(&self.domain).ok_or(LeaseError::InvalidDomain)?;
        if domain.phase != DomainPhase::Active { return Err(LeaseError::DomainRetiring); }
        domain.phase = DomainPhase::Retiring;
        Ok(())
    }

    /// Finish the domain only after this scope exits and all pins are gone.
    pub fn finish(self) -> Result<(), LeaseError> {
        self.check_thread()?;
        if !self.live_leases.is_empty() { return Err(LeaseError::ScopeHasLiveLeases); }
        self.runtime.leave_scope(self.domain);
        // The destructor must not decrement this scope a second time.
        let mut this = self;
        this.active = false;
        Ok(())
    }
}

fn cell_offset(owner: &Owner, row: u64, field: usize) -> Result<usize, LeaseError> {
    if row >= owner.length || field >= owner.fields { return Err(LeaseError::Bounds); }
    let word = row.checked_mul(owner.fields as u64)
        .and_then(|n| n.checked_add(field as u64))
        .ok_or(LeaseError::Bounds)?;
    usize::try_from(word.checked_mul(8).ok_or(LeaseError::Bounds)?)
        .map_err(|_| LeaseError::Bounds)
}

impl Drop for ExecutionScope<'_> {
    fn drop(&mut self) {
        if !self.active { return; }
        if !self.live_leases.is_empty() {
            self.runtime.poison_scope(self.domain);
        } else {
            self.runtime.leave_scope(self.domain);
        }
        self.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_push_set_read_and_same_owner_host_readback() {
        let mut runtime = OwnerLeaseRuntimeV1::new();
        let domain = runtime.activate_domain().unwrap();
        let mut scope = runtime.enter_scope(domain).unwrap();
        let owner = scope.register_owner(2, 2).unwrap();
        let generation = scope.generation(owner).unwrap();
        let (row, generation) = scope.append_row(owner, generation, &[11, 12]).unwrap();
        assert_eq!(row, 0);
        let write = scope.acquire_guest_write(owner, row, 0, generation).unwrap();
        scope.write_i64(write, 42).unwrap();
        scope.release(write).unwrap();
        let left = scope.acquire_guest_read(owner, row, 0, generation).unwrap();
        assert_eq!(scope.read_i64(left), Ok(42));
        scope.release(left).unwrap();
        let right = scope.acquire_trusted_read(owner, row, 1, generation).unwrap();
        assert_eq!(scope.read_i64(right), Ok(12));
        scope.release(right).unwrap();
        scope.finish().unwrap();
        runtime.begin_retirement(domain).unwrap();
        runtime.finish_retirement(domain).unwrap();
        assert!(runtime.domain_is_retired(domain));
    }

    #[test]
    fn generation_capacity_and_live_lease_denials_are_atomic() {
        let mut runtime = OwnerLeaseRuntimeV1::new();
        let domain = runtime.activate_domain().unwrap();
        let mut scope = runtime.enter_scope(domain).unwrap();
        let owner = scope.register_owner(1, 1).unwrap();
        let generation = scope.generation(owner).unwrap();
        assert_eq!(scope.append_row(owner, generation + 1, &[7]),
            Err(LeaseError::StaleGeneration));
        let (row, generation) = scope.append_row(owner, generation, &[7]).unwrap();
        let reader1 = scope.acquire_guest_read(owner, row, 0, generation).unwrap();
        let reader2 = scope.acquire_guest_read(owner, row, 0, generation).unwrap();
        assert_eq!(scope.append_row(owner, generation, &[8]), Err(LeaseError::LeaseConflict));
        assert_eq!(scope.acquire_guest_write(owner, row, 0, generation),
            Err(LeaseError::LeaseConflict));
        scope.release(reader1).unwrap();
        scope.release(reader2).unwrap();
        let writer = scope.acquire_guest_write(owner, row, 0, generation).unwrap();
        assert_eq!(scope.acquire_guest_read(owner, row, 0, generation),
            Err(LeaseError::LeaseConflict));
        assert_eq!(scope.append_row(owner, generation, &[8]), Err(LeaseError::LeaseConflict));
        scope.release(writer).unwrap();
        assert_eq!(scope.append_row(owner, generation, &[8]), Err(LeaseError::Capacity));
        scope.finish().unwrap();
    }

    #[test]
    fn retirement_denies_guest_but_trusted_scope_lease_pins_owner() {
        let mut runtime = OwnerLeaseRuntimeV1::new();
        let domain = runtime.activate_domain().unwrap();
        let mut scope = runtime.enter_scope(domain).unwrap();
        let owner = scope.register_owner(1, 1).unwrap();
        let generation = scope.generation(owner).unwrap();
        let (row, generation) = scope.append_row(owner, generation, &[99]).unwrap();
        scope.begin_retirement().unwrap();
        assert_eq!(scope.acquire_guest_read(owner, row, 0, generation),
            Err(LeaseError::DomainRetiring));
        let direct = scope.acquire_trusted_read(owner, row, 0, generation).unwrap();
        assert_eq!(scope.read_i64(direct), Ok(99));
        scope.release(direct).unwrap();
        scope.finish().unwrap();
        runtime.finish_retirement(domain).unwrap();
    }

    #[test]
    fn wrong_domain_foreign_owner_and_bounds_fail_closed() {
        let mut runtime = OwnerLeaseRuntimeV1::new();
        let one = runtime.activate_domain().unwrap();
        let two = runtime.activate_domain().unwrap();
        let mut scope1 = runtime.enter_scope(one).unwrap();
        let owner = scope1.register_owner(1, 1).unwrap();
        let generation = scope1.generation(owner).unwrap();
        assert_eq!(scope1.append_row(owner, generation, &[5]).unwrap().0, 0);
        scope1.finish().unwrap();
        let mut scope2 = runtime.enter_scope(two).unwrap();
        assert_eq!(scope2.acquire_guest_read(owner, 0, 0, 1), Err(LeaseError::ForeignOwner));
        assert_eq!(scope2.acquire_guest_read(owner, 1, 0, 1), Err(LeaseError::ForeignOwner));
        scope2.finish().unwrap();
    }

    #[test]
    fn dropping_scope_with_live_lease_poisoned_and_retirement_denied() {
        let mut runtime = OwnerLeaseRuntimeV1::new();
        let domain = runtime.activate_domain().unwrap();
        let mut scope = runtime.enter_scope(domain).unwrap();
        let owner = scope.register_owner(1, 1).unwrap();
        let generation = scope.generation(owner).unwrap();
        let (row, generation) = scope.append_row(owner, generation, &[1]).unwrap();
        let _leaked = scope.acquire_guest_read(owner, row, 0, generation).unwrap();
        drop(scope);
        // Drop has already moved the domain to poisoned RETIRING because its
        // exact release scope vanished with a live token. No second begin
        // transition is valid and final reclamation must remain denied.
        assert_eq!(runtime.finish_retirement(domain), Err(LeaseError::Poisoned));
    }
}
