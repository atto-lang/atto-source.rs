//! Backend-neutral bounded reference model for owner-backed storage leases.
//!
//! This is an executable Rust conformance model, not a substitute for testing
//! the production scheduler, unsafe memory accesses, or generated native code.
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Phase { Active, Retiring, Retired }

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct State {
    phase: Phase,
    executing: bool,
    owner_open: bool,
    registry_lease: bool,
    direct_lease: bool,
    unregistered: bool,
    retired_once: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            phase: Phase::Active,
            executing: false,
            owner_open: true,
            registry_lease: false,
            direct_lease: false,
            unregistered: false,
            retired_once: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Violation {
    RegistryLeaseOutlivedScope,
    UnregisterWithDirectLease,
    RetiredBeforeQuiescence,
    OwnerClosedWithoutUnregister,
    RetiredIdentityReused,
}

fn may_acquire_guest_lease(s: State) -> bool {
    s.phase == Phase::Active && s.executing && s.owner_open && !s.registry_lease
}

fn may_issue_trusted_direct_lease(s: State) -> bool {
    s.executing && s.owner_open && !s.direct_lease
}

fn violation(s: State) -> Option<Violation> {
    if s.retired_once && s.phase != Phase::Retired {
        return Some(Violation::RetiredIdentityReused);
    }
    if s.registry_lease && !s.executing {
        return Some(Violation::RegistryLeaseOutlivedScope);
    }
    if s.unregistered && s.direct_lease {
        return Some(Violation::UnregisterWithDirectLease);
    }
    if s.phase == Phase::Retired
        && (s.executing || s.owner_open || s.registry_lease || s.direct_lease)
    {
        return Some(Violation::RetiredBeforeQuiescence);
    }
    if !s.owner_open && !s.unregistered && s.phase != Phase::Retired {
        return Some(Violation::OwnerClosedWithoutUnregister);
    }
    None
}

#[derive(Clone, Copy, Debug)]
enum Mutant {
    Correct,
    FinishWithDirectLease,
    UnregisterWithDirectLease,
    ExitWithRegistryLease,
    ReactivateRetiredIdentity,
}

#[derive(Debug)]
struct Exploration {
    states: usize,
    transitions: usize,
}

fn explore(mutant: Mutant) -> Result<Exploration, Violation> {
    let initial = State::default();
    let mut queue = VecDeque::from([initial]);
    let mut seen = HashSet::from([initial]);
    let mut transitions = 0;

    while let Some(s) = queue.pop_front() {
        if let Some(v) = violation(s) { return Err(v); }
        let mut next = Vec::with_capacity(9);

        // Enter/exit one non-copyable execution scope.
        if s.phase == Phase::Active && !s.executing {
            let mut n = s; n.executing = true; next.push(n);
        }
        if s.executing
            && (!s.registry_lease || matches!(mutant, Mutant::ExitWithRegistryLease))
        {
            let mut n = s; n.executing = false; next.push(n);
        }

        if s.phase == Phase::Active {
            let mut n = s; n.phase = Phase::Retiring; next.push(n);
        }

        // Registry-managed lease is acquired/released within the same scope.
        if may_acquire_guest_lease(s) {
            let mut n = s; n.registry_lease = true; next.push(n);
        }
        if s.executing && s.registry_lease {
            let mut n = s; n.registry_lease = false; next.push(n);
        }

        // Trusted host lease is independent of the guest registry.
        // A trusted host may still obtain a direct RAII lease in an already
        // active scope during RETIRING. The lease pins the owner and makes
        // finish-retirement fail until it is released. Guest registry leases
        // remain ACTIVE-only above.
        if may_issue_trusted_direct_lease(s) {
            let mut n = s; n.direct_lease = true; next.push(n);
        }
        if s.direct_lease {
            let mut n = s; n.direct_lease = false; next.push(n);
        }

        if s.phase == Phase::Active && s.executing && s.owner_open
            && (!s.direct_lease || matches!(mutant, Mutant::UnregisterWithDirectLease))
        {
            let mut n = s; n.owner_open = false; n.unregistered = true; next.push(n);
        }

        if s.phase == Phase::Retiring && !s.executing && !s.registry_lease
            && (!s.direct_lease || matches!(mutant, Mutant::FinishWithDirectLease))
        {
            let mut n = s; n.owner_open = false; n.phase = Phase::Retired; n.retired_once = true; next.push(n);
        }

        if s.phase == Phase::Retired && matches!(mutant, Mutant::ReactivateRetiredIdentity) {
            let mut n = s;
            n.phase = Phase::Active;
            n.owner_open = true;
            n.unregistered = false;
            next.push(n);
        }

        for n in next {
            transitions += 1;
            if let Some(v) = violation(n) { return Err(v); }
            if seen.insert(n) { queue.push_back(n); }
        }
    }

    Ok(Exploration { states: seen.len(), transitions })
}

#[test]
fn lifecycle_state_space_is_safe_and_nontrivial() {
    let result = explore(Mutant::Correct).expect("valid transition system violated an invariant");
    assert!(result.states > 1);
    assert!(result.transitions > result.states);
}

#[test]
fn mutation_controls_detect_three_independent_lifecycle_defects() {
    assert_eq!(
        explore(Mutant::FinishWithDirectLease).unwrap_err(),
        Violation::RetiredBeforeQuiescence
    );
    assert_eq!(
        explore(Mutant::UnregisterWithDirectLease).unwrap_err(),
        Violation::UnregisterWithDirectLease
    );
    assert_eq!(
        explore(Mutant::ExitWithRegistryLease).unwrap_err(),
        Violation::RegistryLeaseOutlivedScope
    );
    assert_eq!(
        explore(Mutant::ReactivateRetiredIdentity).unwrap_err(),
        Violation::RetiredIdentityReused
    );
}

#[test]
fn guest_admission_closes_but_trusted_host_lease_pins_retiring_owner() {
    let retiring = State {
        phase: Phase::Retiring,
        executing: true,
        owner_open: true,
        ..State::default()
    };
    assert!(!may_acquire_guest_lease(retiring));
    assert!(may_issue_trusted_direct_lease(retiring));

    let pinned = State { direct_lease: true, ..retiring };
    assert!(!may_issue_trusted_direct_lease(pinned));
    let premature_retirement = State {
        phase: Phase::Retired,
        executing: false,
        owner_open: false,
        direct_lease: true,
        retired_once: true,
        ..State::default()
    };
    assert_eq!(
        violation(premature_retirement),
        Some(Violation::RetiredBeforeQuiescence)
    );
}

#[test]
fn retired_domain_identity_is_terminal() {
    let retired = State {
        phase: Phase::Retired,
        owner_open: false,
        retired_once: true,
        ..State::default()
    };
    assert!(violation(retired).is_none());
    assert_eq!(
        explore(Mutant::ReactivateRetiredIdentity).unwrap_err(),
        Violation::RetiredIdentityReused
    );
}
