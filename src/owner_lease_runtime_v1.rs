//! Synchronous host-side execution-scope lease adapter over OwnerArena.
//!
//! This module deliberately exposes scalar reads/writes, never raw pointers or
//! slices. It is an executable Rust adapter for the shared owner-lease contract,
//! not yet a guest-Wasm ABI or production scheduler integration.
use crate::owner_arena::{ArenaError, ArenaHandle, OwnerArena, MAX_ARENA_BYTES};
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::rc::Rc;
use std::thread::{self, ThreadId};
use std::sync::atomic::{AtomicU64, Ordering};

// Process-wide identities prevent a copied token from aliasing an unrelated registry.
static NEXT_DOMAIN: AtomicU64 = AtomicU64::new(1);
static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
static NEXT_SCOPE: AtomicU64 = AtomicU64::new(1);
static NEXT_LEASE: AtomicU64 = AtomicU64::new(1);
fn issue_id(counter: &AtomicU64, error: LeaseError) -> Result<u64, LeaseError> {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1).ok_or(error)?;
        match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(current),
            Err(observed) => current = observed,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct I64PairSchemaV1 {
    pub nominal: String,
    pub fields: [String; 2],
    pub mutable: [bool; 2],
    pub exported: bool,
}
impl I64PairSchemaV1 {
    fn valid(&self) -> bool {
        let valid_name = |s: &str| !s.is_empty() && s.len() < 64 && !s.contains('\0');
        valid_name(&self.nominal) && self.fields.iter().all(|s| valid_name(s)) &&
            self.fields[0] != self.fields[1]
    }
}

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
    pair_schema: Option<I64PairSchemaV1>,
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
    ImmutableField,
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
    ScopeCancelled,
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
        }
    }

    pub fn activate_domain(&mut self) -> Result<DomainId, LeaseError> {
        let id = issue_id(&NEXT_DOMAIN, LeaseError::DomainIdExhausted)?;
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
        let scope = issue_id(&NEXT_SCOPE, LeaseError::ScopeTokenExhausted)?;
        record.active_scopes = next_active;
        Ok(ExecutionScope {
            runtime: self,
            domain,
            token: scope,
            thread: thread::current().id(),
            live_leases: HashSet::new(),
            active: true,
            cancelled: false,
            _thread_bound: PhantomData,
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
        // All checks precede reclamation. Retire (zero) the bytes, then drop
        // their allocation and registration; retaining closed arenas would
        // otherwise accumulate the full backing capacity on every retirement.
        self.owners.retain(|_, owner| {
            if owner.domain != domain { return true; }
            owner.arena.retire();
            owner.closed = true;
            false
        });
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
    cancelled: bool,
    // Prevent safe transfer or sharing of a scope across OS threads, including Drop.
    _thread_bound: PhantomData<Rc<()>>,
}

impl ExecutionScope<'_> {
    fn check_thread(&self) -> Result<(), LeaseError> {
        if self.thread != thread::current().id() { Err(LeaseError::WrongThread) }
        else if !self.active { Err(LeaseError::ScopeCancelled) }
        else { Ok(()) }
    }

    fn check_active(&self) -> Result<(), LeaseError> {
        self.check_thread()?;
        if self.cancelled { return Err(LeaseError::ScopeCancelled); }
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
        let id = issue_id(&NEXT_OWNER, LeaseError::OwnerIdExhausted)?;
        let owner_id = OwnerId(id);
        self.runtime.owners.insert(owner_id, Owner {
            domain: self.domain, arena, backing, capacity, length: 0, fields, pair_schema: None,
            generation: 1, readers: 0, writer: false, closed: false,
        });
        Ok(owner_id)
    }

    pub fn register_i64_pair(&mut self, capacity: u64, schema: I64PairSchemaV1)
        -> Result<OwnerId, LeaseError> {
        if !schema.valid() { return Err(LeaseError::InvalidShape); }
        let id = self.register_owner(capacity, 2)?;
        self.runtime.owners.get_mut(&id).expect("registered owner").pair_schema = Some(schema);
        Ok(id)
    }

    pub fn validate_empty_i64_pair(&self, id: OwnerId, generation: u64,
        schema: &I64PairSchemaV1, capacity: u64) -> Result<(), LeaseError> {
        self.check_active()?;
        let owner = self.runtime.owners.get(&id).ok_or(LeaseError::OwnerNotFound)?;
        if owner.domain != self.domain { return Err(LeaseError::ForeignOwner); }
        if owner.closed { return Err(LeaseError::ClosedOwner); }
        if owner.generation != generation { return Err(LeaseError::StaleGeneration); }
        if owner.pair_schema.as_ref() != Some(schema) || owner.capacity != capacity ||
            owner.length != 0 || owner.readers != 0 || owner.writer {
            return Err(LeaseError::InvalidShape);
        }
        Ok(())
    }

    pub fn append_i64_pair(&mut self, id: OwnerId, generation: u64, expected_row: u64,
        values: [i64; 2]) -> Result<(u64, u64), LeaseError> {
        self.check_active()?;
        let owner = self.runtime.owners.get(&id).ok_or(LeaseError::OwnerNotFound)?;
        if owner.domain != self.domain { return Err(LeaseError::ForeignOwner); }
        if owner.closed { return Err(LeaseError::ClosedOwner); }
        if owner.generation != generation { return Err(LeaseError::StaleGeneration); }
        if owner.pair_schema.is_none() || owner.length != expected_row {
            return Err(LeaseError::InvalidShape);
        }
        self.append_row(id, generation, &values)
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
        // Preflight the entire row before writing any payload bytes.
        let size = values.len().checked_mul(8).ok_or(LeaseError::Capacity)?;
        let end = start.checked_add(size).ok_or(LeaseError::Capacity)?;
        let bytes = owner.arena.write(owner.backing)?;
        let destination = bytes.get_mut(start..end).ok_or(LeaseError::Bounds)?;
        for (cell, value) in destination.chunks_exact_mut(8).zip(values) {
            cell.copy_from_slice(&value.to_le_bytes());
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
        // Cancellation forbids all new pins, including trusted host acquisition.
        // Existing authorized pins remain usable for cooperative cleanup.
        if self.cancelled { return Err(LeaseError::ScopeCancelled); }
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
        if kind == LeaseKind::Write && owner.pair_schema.as_ref().is_some_and(|schema| !schema.mutable[field]) {
            return Err(LeaseError::ImmutableField);
        }
        match kind {
            LeaseKind::Read if owner.writer => return Err(LeaseError::LeaseConflict),
            LeaseKind::Write if owner.writer || owner.readers != 0 =>
                return Err(LeaseError::LeaseConflict),
            _ => {}
        }
        // Check the reader count before consuming a process-wide identity.
        let next_readers = if kind == LeaseKind::Read {
            owner.readers.checked_add(1).ok_or(LeaseError::Capacity)?
        } else { owner.readers };
        let id = issue_id(&NEXT_LEASE, LeaseError::LeaseTokenExhausted)?;
        let token = LeaseToken(id);
        match kind {
            LeaseKind::Read => owner.readers = next_readers,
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
        let end = cell.checked_add(8).ok_or(LeaseError::Bounds)?;
        let raw: [u8; 8] = bytes.get(cell..end).ok_or(LeaseError::Bounds)?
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

    /// Cooperative cancellation of this exact scope. Does not revoke existing
    /// leases, retire the domain, or permit cross-thread scope transfer.
    /// The scheduler must invoke this at an authorized synchronous safepoint.
    pub fn request_cancellation(&mut self) -> Result<(), LeaseError> {
        self.check_thread()?;
        self.cancelled = true;
        Ok(())
    }

    pub fn is_cancelled(&self) -> bool { self.cancelled }

    /// Non-consuming exit attempt lets a cancelled caller release outstanding
    /// pins and retry. On success the scope is terminal and admits no work.
    pub fn try_finish(&mut self) -> Result<(), LeaseError> {
        if self.thread != thread::current().id() { return Err(LeaseError::WrongThread); }
        if !self.active { return Ok(()); }
        if !self.live_leases.is_empty() { return Err(LeaseError::ScopeHasLiveLeases); }
        self.runtime.leave_scope(self.domain);
        self.active = false;
        self.cancelled = true;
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
    pub fn finish(mut self) -> Result<(), LeaseError> {
        self.try_finish()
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
    fn retirement_preflights_every_owner_and_reclaims_only_target_domain() {
        let mut r = OwnerLeaseRuntimeV1::new();
        let d = r.activate_domain().unwrap();
        let foreign = r.activate_domain().unwrap();
        let (a, b, ga, gb);
        {
            let mut s = r.enter_scope(d).unwrap();
            a = s.register_owner(2, 1).unwrap();
            b = s.register_owner(2, 1).unwrap();
            (_, ga) = s.append_row(a, 1, &[17]).unwrap();
            (_, gb) = s.append_row(b, 1, &[29]).unwrap();
            s.finish().unwrap();
        }
        let (c, gc);
        {
            let mut s = r.enter_scope(foreign).unwrap();
            c = s.register_owner(2, 1).unwrap();
            (_, gc) = s.append_row(c, 1, &[43]).unwrap();
            s.finish().unwrap();
        }
        r.begin_retirement(d).unwrap();
        // White-box pin-count injection: the synchronous public Rust adapter
        // cannot retain an independent direct pin beyond its scope yet.
        // Exercise the defensive preflight separately from public behavior.
        r.owners.get_mut(&b).unwrap().readers = 1;
        assert_eq!(r.finish_retirement(d), Err(LeaseError::ActiveLeases));
        for (id, generation, value) in [(a, ga, 17i64), (b, gb, 29), (c, gc, 43)] {
            let owner = r.owners.get(&id).unwrap();
            assert!(!owner.closed && !owner.arena.is_retired());
            assert_eq!(owner.generation, generation);
            assert_eq!(owner.length, 1);
            assert_eq!(&owner.arena.read(owner.backing).unwrap()[..8], &value.to_le_bytes());
        }
        assert!(!r.domain_is_retired(d));
        r.owners.get_mut(&b).unwrap().readers = 0;
        r.finish_retirement(d).unwrap();
        assert!(r.domain_is_retired(d));
        assert!(!r.owners.contains_key(&a) && !r.owners.contains_key(&b));
        assert_eq!(r.owners.len(), 1);
        assert_eq!(r.finish_retirement(d), Err(LeaseError::DomainRetired));
        let mut s = r.enter_scope(foreign).unwrap();
        let token = s.acquire_guest_read(c, 0, 0, gc).unwrap();
        assert_eq!(s.read_i64(token), Ok(43));
        s.release(token).unwrap();
        s.finish().unwrap();
    }

    #[test]
    fn repeated_domain_retirement_does_not_retain_owner_allocations() {
        let mut r = OwnerLeaseRuntimeV1::new();
        for _ in 0..128 {
            let d = r.activate_domain().unwrap();
            let mut s = r.enter_scope(d).unwrap();
            let o = s.register_owner(32, 2).unwrap();
            s.append_row(o, 1, &[1, 2]).unwrap();
            s.finish().unwrap();
            r.begin_retirement(d).unwrap();
            r.finish_retirement(d).unwrap();
            assert!(r.owners.is_empty() && r.leases.is_empty());
            assert!(r.domain_is_retired(d));
        }
    }

    #[test]
    fn stale_release_never_consumes_replacement_or_unrelated_lease() {
        let mut r = OwnerLeaseRuntimeV1::new();
        let d = r.activate_domain().unwrap();
        let mut s = r.enter_scope(d).unwrap();
        let o = s.register_owner(1, 2).unwrap();
        let (row, g) = s.append_row(o, 1, &[11, 22]).unwrap();
        let mut retired = Vec::new();
        for _ in 0..64 {
            let a = s.acquire_guest_read(o, row, 0, g).unwrap();
            let b = s.acquire_guest_read(o, row, 1, g).unwrap();
            assert_ne!(a, b);
            s.release(a).unwrap();
            retired.push(a);
            let replacement = s.acquire_guest_read(o, row, 0, g).unwrap();
            for &old in &retired {
                assert_ne!(old, replacement);
                assert_eq!(s.release(old), Err(LeaseError::UnknownLease));
                assert_eq!(s.read_i64(old), Err(LeaseError::UnknownLease));
                assert_eq!(s.write_i64(old, 99), Err(LeaseError::UnknownLease));
                assert_eq!(s.read_i64(replacement), Ok(11));
                assert_eq!(s.read_i64(b), Ok(22));
                assert_eq!(s.acquire_guest_write(o, row, 0, g), Err(LeaseError::LeaseConflict));
            }
            s.release(replacement).unwrap();
            s.release(b).unwrap();
            let w = s.acquire_guest_write(o, row, 0, g).unwrap();
            s.write_i64(w, 11).unwrap();
            s.release(w).unwrap();
        }
        s.finish().unwrap();
        assert_eq!(r.active_lease_count(d), 0);
        let mut later = r.enter_scope(d).unwrap();
        let fresh = later.acquire_guest_read(o, row, 0, g).unwrap();
        for old in retired {
            assert_eq!(later.release(old), Err(LeaseError::UnknownLease));
            assert_eq!(later.read_i64(fresh), Ok(11));
        }
        later.release(fresh).unwrap();
        later.finish().unwrap();
        r.begin_retirement(d).unwrap();
        r.finish_retirement(d).unwrap();
    }

    #[test]
    fn concurrent_identity_exhaustion_does_not_wrap_or_duplicate() {
        // Independent counter: never reset or exhaust production global issuers.
        let counter = AtomicU64::new(u64::MAX - 64);
        let issued = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..8 {
                let counter = &counter;
                workers.push(scope.spawn(move || {
                    let mut ids = Vec::new();
                    for _ in 0..16 {
                        match issue_id(counter, LeaseError::LeaseTokenExhausted) {
                            Ok(id) => ids.push(id),
                            Err(e) => assert_eq!(e, LeaseError::LeaseTokenExhausted),
                        }
                    }
                    ids
                }));
            }
            workers.into_iter().flat_map(|w| w.join().unwrap()).collect::<Vec<_>>()
        });
        assert_eq!(issued.len(), 64);
        assert_eq!(issued.iter().copied().collect::<HashSet<_>>().len(), 64);
        assert!(issued.iter().all(|&id| id >= u64::MAX - 64 && id < u64::MAX));
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
        for _ in 0..16 {
            assert_eq!(issue_id(&counter, LeaseError::LeaseTokenExhausted),
                Err(LeaseError::LeaseTokenExhausted));
        }
        assert_eq!(counter.load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn foreign_runtime_ids_and_tokens_never_alias() {
        let mut a = OwnerLeaseRuntimeV1::new();
        let mut b = OwnerLeaseRuntimeV1::new();
        let da = a.activate_domain().unwrap();
        let db = b.activate_domain().unwrap();
        assert_ne!(da, db);
        assert!(matches!(b.enter_scope(da), Err(LeaseError::InvalidDomain)));
        let mut sa = a.enter_scope(da).unwrap();
        let mut sb = b.enter_scope(db).unwrap();
        let oa = sa.register_owner(1, 1).unwrap();
        let ob = sb.register_owner(1, 1).unwrap();
        assert_ne!(oa, ob);
        let (_, ga) = sa.append_row(oa, 1, &[11]).unwrap();
        let (_, gb) = sb.append_row(ob, 1, &[99]).unwrap();
        let ta = sa.acquire_guest_read(oa, 0, 0, ga).unwrap();
        let tb = sb.acquire_guest_read(ob, 0, 0, gb).unwrap();
        assert_ne!(ta, tb);
        assert_eq!(sb.acquire_guest_read(oa, 0, 0, ga), Err(LeaseError::OwnerNotFound));
        assert_eq!(sb.read_i64(ta), Err(LeaseError::UnknownLease));
        assert_eq!(sb.release(ta), Err(LeaseError::UnknownLease));
        assert_eq!(sb.read_i64(tb), Ok(99));
        sa.release(ta).unwrap(); sb.release(tb).unwrap();
        sa.finish().unwrap(); sb.finish().unwrap();
    }

    #[test]
    fn exact_pair_schema_and_atomic_immutable_initialization() {
        let mut r = OwnerLeaseRuntimeV1::new();
        let d = r.activate_domain().unwrap();
        let mut s = r.enter_scope(d).unwrap();
        let schema = I64PairSchemaV1 { nominal: "Pair".into(), fields: ["left".into(), "right".into()],
            mutable: [true, false], exported: false };
        let id = s.register_i64_pair(2, schema.clone()).unwrap();
        assert_eq!(s.validate_empty_i64_pair(id, 1, &schema, 2), Ok(()));
        let mut other = schema.clone(); other.nominal = "Other".into();
        assert_eq!(s.validate_empty_i64_pair(id, 1, &other, 2), Err(LeaseError::InvalidShape));
        other = schema.clone(); other.fields.swap(0, 1);
        assert_eq!(s.validate_empty_i64_pair(id, 1, &other, 2), Err(LeaseError::InvalidShape));
        other = schema.clone(); other.mutable[1] = true;
        assert_eq!(s.validate_empty_i64_pair(id, 1, &other, 2), Err(LeaseError::InvalidShape));
        assert_eq!(s.validate_empty_i64_pair(id, 1, &schema, 3), Err(LeaseError::InvalidShape));
        assert_eq!(s.append_i64_pair(id, 1, 1, [11, 12]), Err(LeaseError::InvalidShape));
        assert_eq!(s.generation(id), Ok(1));
        assert_eq!(s.append_i64_pair(id, 1, 0, [11, 12]), Ok((0, 2)));
        assert_eq!(s.append_i64_pair(id, 1, 1, [99, 99]), Err(LeaseError::StaleGeneration));
        assert_eq!(s.acquire_guest_write(id, 0, 1, 2), Err(LeaseError::ImmutableField));
        let t = s.acquire_guest_read(id, 0, 1, 2).unwrap();
        assert_eq!(s.read_i64(t), Ok(12));
        assert_eq!(s.append_i64_pair(id, 2, 1, [99, 99]), Err(LeaseError::LeaseConflict));
        s.release(t).unwrap();
        let w = s.acquire_guest_write(id, 0, 0, 2).unwrap();
        s.write_i64(w, 42).unwrap(); s.release(w).unwrap();
        let t = s.acquire_guest_read(id, 0, 0, 2).unwrap();
        assert_eq!(s.read_i64(t), Ok(42)); s.release(t).unwrap();
        s.finish().unwrap();
    }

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
    fn cancelled_scope_preserves_pins_and_denies_all_new_admissions() {
        let mut r = OwnerLeaseRuntimeV1::new();
        let d = r.activate_domain().unwrap();
        for i in 0..64 {
            let mut s = r.enter_scope(d).unwrap();
            let a = s.register_owner(2, 1).unwrap();
            let b = s.register_owner(2, 1).unwrap();
            let (_, ga) = s.append_row(a, 1, &[i]).unwrap();
            let (_, gb) = s.append_row(b, 1, &[i + 10]).unwrap();
            let x = s.acquire_guest_write(a, 0, 0, ga).unwrap();
            let y = s.acquire_guest_read(b, 0, 0, gb).unwrap();
            s.request_cancellation().unwrap();
            s.request_cancellation().unwrap();
            assert!(s.is_cancelled());
            assert_eq!(s.try_finish(), Err(LeaseError::ScopeHasLiveLeases));
            for (o,g) in [(a,ga),(b,gb)] {
                assert_eq!(s.acquire_guest_read(o,0,0,g),Err(LeaseError::ScopeCancelled));
                assert_eq!(s.acquire_guest_write(o,0,0,g),Err(LeaseError::ScopeCancelled));
                assert_eq!(s.acquire_trusted_read(o,0,0,g),Err(LeaseError::ScopeCancelled));
                assert_eq!(s.acquire_trusted_write(o,0,0,g),Err(LeaseError::ScopeCancelled));
                assert_eq!(s.append_row(o,g,&[99]),Err(LeaseError::ScopeCancelled));
            }
            assert_eq!(s.register_owner(1,1), Err(LeaseError::ScopeCancelled));
            assert_eq!(s.read_i64(x),Ok(i));
            assert_eq!(s.read_i64(y),Ok(i+10));
            s.write_i64(x,i+1).unwrap();
            assert_eq!(s.read_i64(x),Ok(i+1));
            s.release(x).unwrap();
            assert_eq!(s.try_finish(),Err(LeaseError::ScopeHasLiveLeases));
            s.release(y).unwrap();
            s.try_finish().unwrap();
            s.try_finish().unwrap();
            assert_eq!(s.begin_retirement(),Err(LeaseError::ScopeCancelled));
            assert_eq!(s.acquire_guest_read(a,0,0,ga),Err(LeaseError::ScopeCancelled));
            s.finish().unwrap();
        }
        assert_eq!(r.active_lease_count(d),0);
        r.begin_retirement(d).unwrap();
        r.finish_retirement(d).unwrap();
        assert!(r.owners.is_empty());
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
