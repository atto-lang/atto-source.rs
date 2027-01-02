//! Trusted host adapter and checks for resolved execution contracts.
//! The embedding supplies authenticated profiles and complete summaries.
//! No source inference, artifact authentication or guest ABI is implied.
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    TenantVm,
    SingleThread,
    Unsupported,
    TrustedNative,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Denial {
    NativeThread,
    Blocking,
    Quota,
    Spawn,
    Panic,
    Unknown,
    Send,
    Sync,
    Scope,
    Suspension,
    Heap,
    Authority,
    Representation,
}

/// Capability for a single host budget. The embedding retains one instance per
/// budget across requests and never exposes construction through a guest ABI.
pub struct Threads {
    profile: Profile,
    available: AtomicUsize,
}
struct Permit<'a>(&'a AtomicUsize);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}
impl Threads {
    pub fn new(profile: Profile, limit: usize) -> Self {
        Self {
            profile,
            available: AtomicUsize::new(limit),
        }
    }
    /// Blocking scoped bridge for callers outside scheduler carriers.
    /// No join handle escapes. Rust verifies closure and result Send and
    /// requires Sync for borrowed shared data. The quota covers physical join.
    pub fn spawn_join_blocking<T: Send>(
        &self,
        blocking_allowed: bool,
        job: impl FnOnce() -> T + Send,
    ) -> Result<T, Denial> {
        if self.profile != Profile::TrustedNative {
            return Err(Denial::NativeThread);
        }
        if !blocking_allowed {
            return Err(Denial::Blocking);
        }
        let mut n = self.available.load(Ordering::Acquire);
        loop {
            let next = n.checked_sub(1).ok_or(Denial::Quota)?;
            match self
                .available
                .compare_exchange_weak(n, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(actual) => n = actual,
            }
        }
        let _permit = Permit(&self.available);
        std::thread::scope(|scope| {
            let thread = std::thread::Builder::new()
                .spawn_scoped(scope, job)
                .map_err(|_| Denial::Spawn)?;
            thread.join().map_err(|_| Denial::Panic)
        })
    }
}

/// Direct effects include host calls, callbacks and destructors. An unresolved
/// indirect target or absent imported summary must be represented as Unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Pure,
    Blocking,
    NativeThread,
    Suspend,
    TaskSpawn,
    ActorSend,
    Unknown,
}
pub struct Callable<'a> {
    pub effects: &'a [Effect],
    pub callees: &'a [usize],
}
/// Logical suspension, task creation and mailbox access are independent
/// of native worker control. This is an effect summary, never a capability.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects {
    pub blocking: bool,
    pub native_thread: bool,
    pub suspends: bool,
    pub spawns_task: bool,
    pub sends_message: bool,
}

impl Effects {
    fn include(&mut self, other: Self) -> bool {
        let before = *self;
        self.blocking |= other.blocking;
        self.native_thread |= other.native_thread;
        self.suspends |= other.suspends;
        self.spawns_task |= other.spawns_task;
        self.sends_message |= other.sends_message;
        before != *self
    }

    /// A caller may overdeclare its effects, but may never hide a callee's.
    pub fn covered_by(self, mut declared: Self) -> bool {
        !declared.include(self)
    }
}

/// Infer the least transitive effect set for every reachable callable.
/// None means unreachable. Reject any missing reachable edge or summary.
/// Reverse edges propagate each new bit through recursive components without
/// consuming the Rust stack. Input facts must come from verified lowering.
pub fn infer_calls(graph: &[Callable<'_>], root: usize) -> Result<Vec<Option<Effects>>, Denial> {
    let mut pending = vec![root];
    let mut reverse = vec![Vec::new(); graph.len()];
    let mut summaries = vec![None; graph.len()];
    let mut changed = Vec::new();
    while let Some(id) = pending.pop() {
        let node = graph.get(id).ok_or(Denial::Unknown)?;
        if summaries[id].is_some() {
            continue;
        }
        if node.effects.is_empty() {
            return Err(Denial::Unknown);
        }
        let mut facts = Effects::default();
        for effect in node.effects {
            match effect {
                Effect::Unknown => return Err(Denial::Unknown),
                Effect::Pure if node.effects.len() != 1 => return Err(Denial::Unknown),
                Effect::Pure => {}
                Effect::Blocking => facts.blocking = true,
                Effect::NativeThread => facts.native_thread = true,
                Effect::Suspend => facts.suspends = true,
                Effect::TaskSpawn => facts.spawns_task = true,
                Effect::ActorSend => facts.sends_message = true,
            }
        }
        summaries[id] = Some(facts);
        if facts != Effects::default() {
            changed.push(id);
        }
        for &callee in node.callees {
            reverse.get_mut(callee).ok_or(Denial::Unknown)?.push(id);
            pending.push(callee);
        }
    }
    while let Some(id) = changed.pop() {
        let facts = summaries[id].ok_or(Denial::Unknown)?;
        for &caller in &reverse[id] {
            if summaries[caller]
                .as_mut()
                .ok_or(Denial::Unknown)?
                .include(facts)
            {
                changed.push(caller);
            }
        }
    }
    Ok(summaries)
}

pub fn check_calls(
    graph: &[Callable<'_>],
    root: usize,
    profile: Profile,
    blocking_allowed: bool,
) -> Result<(), Denial> {
    let summary = infer_calls(graph, root)?[root].ok_or(Denial::Unknown)?;
    if summary.native_thread && profile != Profile::TrustedNative {
        return Err(Denial::NativeThread);
    }
    if summary.blocking && !blocking_allowed {
        return Err(Denial::Blocking);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum Boundary {
    Inline { suspends: bool },
    OwnedTask { suspends: bool },
    SharedTask { scoped: bool, suspends: bool },
    Actor { authorized: bool },
}
/// Derive from the actual representation that crosses the boundary. A codec
/// submits the independently validated decoded representation, never its source.
pub struct Value<'a> {
    pub children: &'a [usize],
    pub send: bool,
    pub sync: bool,
    pub loan: bool,
    pub private_heap_ref: bool,
    pub suspend_safe: bool,
    pub actor_representation: bool,
}
/// Check every reachable field and closure capture, including cyclic graphs.
/// SharedTask covers immutable captures only. Exclusive captures require a
/// separate proof. Actor authority must already bind destination and mode.
pub fn check_value(values: &[Value<'_>], root: usize, boundary: Boundary) -> Result<(), Denial> {
    let mut pending = vec![root];
    let mut seen = vec![false; values.len()];
    while let Some(id) = pending.pop() {
        let v = values.get(id).ok_or(Denial::Unknown)?;
        if seen[id] {
            continue;
        }
        seen[id] = true;
        match boundary {
            Boundary::Actor { authorized } => {
                if !authorized {
                    return Err(Denial::Authority);
                }
                if v.loan || v.private_heap_ref {
                    return Err(Denial::Heap);
                }
                if !v.actor_representation {
                    return Err(Denial::Representation);
                }
            }
            Boundary::Inline { suspends } => {
                if suspends && !v.suspend_safe {
                    return Err(Denial::Suspension);
                }
            }
            Boundary::OwnedTask { suspends } | Boundary::SharedTask { suspends, .. } => {
                if v.private_heap_ref {
                    return Err(Denial::Heap);
                }
                if suspends && !v.suspend_safe {
                    return Err(Denial::Suspension);
                }
                if let Boundary::SharedTask { scoped, .. } = boundary {
                    if !scoped {
                        return Err(Denial::Scope);
                    }
                    if !v.sync {
                        return Err(Denial::Sync);
                    }
                } else {
                    if v.loan {
                        return Err(Denial::Scope);
                    }
                    if !v.send {
                        return Err(Denial::Send);
                    }
                }
            }
        }
        pending.extend_from_slice(v.children);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_profiles_never_start_job() {
        for profile in [
            Profile::TenantVm,
            Profile::SingleThread,
            Profile::Unsupported,
        ] {
            let g = Threads::new(profile, 8);
            let calls = AtomicUsize::new(0);
            assert_eq!(
                g.spawn_join_blocking(true, || calls.fetch_add(1, Ordering::Relaxed)),
                Err(Denial::NativeThread)
            );
            assert_eq!(calls.load(Ordering::Relaxed), 0);
        }
    }
    #[test]
    fn real_thread_joins_and_restores_budget_after_panic() {
        let g = Threads::new(Profile::TrustedNative, 1);
        let parent = std::thread::current().id();
        let input = String::from("atto");
        assert_eq!(g.spawn_join_blocking(false, || ()), Err(Denial::Blocking));
        let result = g.spawn_join_blocking(true, || {
            assert_ne!(parent, std::thread::current().id());
            assert_eq!(g.spawn_join_blocking(true, || ()), Err(Denial::Quota));
            input.len()
        });
        assert_eq!(result, Ok(4));
        assert_eq!(
            g.spawn_join_blocking(true, || -> () { panic!("test") }),
            Err(Denial::Panic)
        );
        assert_eq!(g.spawn_join_blocking(true, || 42), Ok(42));
    }
    #[test]
    fn indirect_calls_cycles_and_missing_summaries() {
        let mut graph = [
            Callable {
                effects: &[Effect::Pure],
                callees: &[1],
            },
            Callable {
                effects: &[Effect::Pure],
                callees: &[0, 2],
            },
            Callable {
                effects: &[Effect::NativeThread],
                callees: &[],
            },
        ];
        assert_eq!(
            check_calls(&graph, 0, Profile::TenantVm, true),
            Err(Denial::NativeThread)
        );
        assert_eq!(check_calls(&graph, 0, Profile::TrustedNative, true), Ok(()));
        graph[2].effects = &[Effect::Blocking];
        assert_eq!(
            check_calls(&graph, 0, Profile::TrustedNative, false),
            Err(Denial::Blocking)
        );
        graph[2].effects = &[Effect::Unknown];
        assert_eq!(
            check_calls(&graph, 0, Profile::TrustedNative, true),
            Err(Denial::Unknown)
        );
        assert_eq!(
            check_calls(&graph[..2], 0, Profile::TenantVm, true),
            Err(Denial::Unknown)
        );
    }
    fn value(children: &'static [usize]) -> Value<'static> {
        Value {
            children,
            send: true,
            sync: true,
            loan: false,
            private_heap_ref: false,
            suspend_safe: true,
            actor_representation: true,
        }
    }
    #[test]
    fn nested_captures_and_private_aliases() {
        let mut graph = [value(&[1]), value(&[0, 2]), value(&[])];
        let actor = Boundary::Actor { authorized: true };
        let task = Boundary::OwnedTask { suspends: true };
        assert_eq!(check_value(&graph, 0, actor), Ok(()));
        graph[2].private_heap_ref = true;
        assert_eq!(check_value(&graph, 0, actor), Err(Denial::Heap));
        assert_eq!(check_value(&graph, 0, task), Err(Denial::Heap));
        graph[2].private_heap_ref = false;
        graph[2].actor_representation = false;
        assert_eq!(check_value(&graph, 0, task), Ok(()));
        assert_eq!(check_value(&graph, 0, actor), Err(Denial::Representation));
        graph[2].send = false;
        assert_eq!(check_value(&graph, 0, task), Err(Denial::Send));
        assert_eq!(check_value(&graph[..2], 0, task), Err(Denial::Unknown));
        assert_eq!(
            check_value(&graph, 0, Boundary::Actor { authorized: false }),
            Err(Denial::Authority)
        );
    }
    #[test]
    fn inline_and_independent_borrowing() {
        let mut graph = [value(&[])];
        graph[0].loan = true;
        let shared = Boundary::SharedTask {
            scoped: true,
            suspends: false,
        };
        assert_eq!(check_value(&graph, 0, shared), Ok(()));
        assert_eq!(
            check_value(&graph, 0, Boundary::OwnedTask { suspends: false }),
            Err(Denial::Scope)
        );
        assert_eq!(
            check_value(
                &graph,
                0,
                Boundary::SharedTask {
                    scoped: false,
                    suspends: false
                }
            ),
            Err(Denial::Scope)
        );
        graph[0].sync = false;
        assert_eq!(check_value(&graph, 0, shared), Err(Denial::Sync));
        graph[0].suspend_safe = false;
        assert_eq!(
            check_value(&graph, 0, Boundary::Inline { suspends: false }),
            Ok(())
        );
        assert_eq!(
            check_value(&graph, 0, Boundary::Inline { suspends: true }),
            Err(Denial::Suspension)
        );
    }
}

#[cfg(test)]
mod propagation_tests {
    use super::*;

    #[test]
    fn cycle_collects_all_effects_without_polluting_siblings() {
        let graph = [
            Callable {
                effects: &[Effect::Pure],
                callees: &[1, 3],
            },
            Callable {
                effects: &[Effect::Suspend],
                callees: &[2],
            },
            Callable {
                effects: &[Effect::ActorSend, Effect::TaskSpawn],
                callees: &[1],
            },
            Callable {
                effects: &[Effect::Pure],
                callees: &[],
            },
            Callable {
                effects: &[Effect::NativeThread],
                callees: &[],
            },
        ];
        let inferred = infer_calls(&graph, 0).unwrap();
        let expected = Effects {
            suspends: true,
            sends_message: true,
            spawns_task: true,
            ..Effects::default()
        };
        assert_eq!(
            inferred,
            vec![
                Some(expected),
                Some(expected),
                Some(expected),
                Some(Effects::default()),
                None
            ]
        );
        assert!(!expected.covered_by(Effects {
            suspends: false,
            ..expected
        }));
        assert!(expected.covered_by(expected));
        assert_eq!(check_calls(&graph, 0, Profile::TenantVm, false), Ok(()));
    }

    #[test]
    fn hidden_native_and_blocking_effects_survive_cycles() {
        let graph = [
            Callable {
                effects: &[Effect::Pure],
                callees: &[1],
            },
            Callable {
                effects: &[Effect::Blocking],
                callees: &[0, 2],
            },
            Callable {
                effects: &[Effect::NativeThread],
                callees: &[],
            },
        ];
        assert_eq!(
            check_calls(&graph, 0, Profile::TenantVm, true),
            Err(Denial::NativeThread)
        );
        assert_eq!(
            check_calls(&graph, 0, Profile::TrustedNative, false),
            Err(Denial::Blocking)
        );
        assert_eq!(check_calls(&graph, 0, Profile::TrustedNative, true), Ok(()));
    }

    #[test]
    fn contradictory_or_missing_direct_facts_are_rejected() {
        for effects in [
            &[Effect::Pure, Effect::Blocking][..],
            &[],
            &[Effect::Unknown],
        ] {
            assert_eq!(
                infer_calls(
                    &[Callable {
                        effects,
                        callees: &[]
                    }],
                    0
                ),
                Err(Denial::Unknown)
            );
        }
        assert_eq!(infer_calls(&[], 0), Err(Denial::Unknown));
    }
}
