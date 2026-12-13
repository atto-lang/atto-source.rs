//! A finite, deterministic typed-IR graph audit for actor DATA send effects.
//! This module is shared byte-identically by the Rust/Wasm and LLVM-repository
//! Rust frontends. It DOES NOT authorize or route supervisor CONTROL messages.
#![forbid(unsafe_code)]

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectNode<T> {
    pub sends: Vec<T>,
    pub calls: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectError {
    OutboundTypeViolation,
    UnknownCallTarget,
}

/// Audit all function bodies reachable from actor handlers/methods and from
/// every actor field initializer. Reaching a helper through an initializer is
/// NOT an escape hatch. This graph already represents fully resolved typed IR:
/// the compiler must reject dynamic/erased call targets before building it.
///
/// An explicit Never bound is None. A Payload(T) bound is Some(T). Absence of
/// a source-level sends clause is deliberately NOT handled by this function:
/// callers must infer and publish that effect separately before claiming strict
/// typed actor interface parity.
pub fn audit_effect<T: Copy + Eq>(
    allowed: Option<T>,
    functions: &[EffectNode<T>],
    entrypoints: &[u32],
    initializers: &[EffectNode<T>],
) -> Result<(), EffectError> {
    // Inspect all initializers, including those whose results are unused.
    for init in initializers {
        if init.sends.iter().any(|v| Some(*v) != allowed) {
            return Err(EffectError::OutboundTypeViolation);
        }
    }
    // Reject any forged/missing index even if an earlier allowed path would
    // otherwise look harmless. Visit on enqueue to bound traversals of cycles
    // and dense call graphs to at most one scan per compiled function.
    let mut seen = vec![false; functions.len()];
    let mut work = Vec::<usize>::new();
    for id in entrypoints.iter().copied()
        .chain(initializers.iter().flat_map(|node| node.calls.iter().copied()))
    {
        let index = usize::try_from(id).map_err(|_| EffectError::UnknownCallTarget)?;
        if index >= functions.len() {
            return Err(EffectError::UnknownCallTarget);
        }
        if !seen[index] {
            seen[index] = true;
            work.push(index);
        }
    }
    while let Some(index) = work.pop() {
        let node = &functions[index];
        if node.sends.iter().any(|v| Some(*v) != allowed) {
            return Err(EffectError::OutboundTypeViolation);
        }
        for id in &node.calls {
            let target = usize::try_from(*id).map_err(|_| EffectError::UnknownCallTarget)?;
            if target >= functions.len() {
                return Err(EffectError::UnknownCallTarget);
            }
            if !seen[target] {
                seen[target] = true;
                work.push(target);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn node(sends: &[u8], calls: &[u32]) -> EffectNode<u8> {
        EffectNode { sends: sends.to_vec(), calls: calls.to_vec() }
    }

    #[test]
    fn never_effect_accepts_no_application_sends() {
        assert_eq!(audit_effect::<u8>(None, &[node(&[], &[])], &[0], &[]), Ok(()));
    }

    #[test]
    fn never_rejects_direct_send() {
        assert_eq!(audit_effect(None, &[node(&[1], &[])], &[0], &[]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn never_rejects_send_through_multiple_helpers() {
        let graph = [node(&[], &[1]), node(&[], &[2]), node(&[1], &[])];
        assert_eq!(audit_effect(None, &graph, &[0], &[]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn never_rejects_direct_initializer_send() {
        assert_eq!(audit_effect(None, &[], &[], &[node(&[1], &[])]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn never_rejects_helper_send_from_initializer() {
        let graph = [node(&[], &[1]), node(&[2], &[])];
        assert_eq!(audit_effect(None, &graph, &[], &[node(&[], &[0])]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn declared_payload_allows_matching_calls_and_initializers() {
        let graph = [node(&[], &[1]), node(&[1], &[0])]; // cycle
        assert_eq!(audit_effect(Some(1), &graph, &[0],
            &[node(&[1], &[1])]), Ok(()));
    }

    #[test]
    fn declared_payload_rejects_mixed_type() {
        let graph = [node(&[], &[1]), node(&[2], &[])];
        assert_eq!(audit_effect(Some(1), &graph, &[0], &[]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn initializer_only_call_path_is_checked_even_when_handler_is_safe() {
        let graph = [node(&[], &[]), node(&[], &[2]), node(&[9], &[])];
        assert_eq!(audit_effect(Some(1), &graph, &[0], &[node(&[], &[1])]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn reachable_missing_callee_is_rejected() {
        let graph = [node(&[], &[2])];
        assert_eq!(audit_effect(Some(1), &graph, &[0], &[]),
            Err(EffectError::UnknownCallTarget));
        assert_eq!(audit_effect(Some(1), &graph, &[4], &[]),
            Err(EffectError::UnknownCallTarget));
        assert_eq!(audit_effect(Some(1), &graph, &[], &[node(&[], &[4])]),
            Err(EffectError::UnknownCallTarget));
    }

    #[test]
    fn deeply_cyclic_helpers_terminate_without_recursive_stack() {
        let mut graph = Vec::new();
        for i in 0..2048u32 {
            graph.push(node(&[], &[if i == 2047 { 0 } else { i + 1 }]));
        }
        assert_eq!(audit_effect(None, &graph, &[0], &[]), Ok(()));
        graph[1536].sends.push(1);
        assert_eq!(audit_effect(None, &graph, &[0], &[]),
            Err(EffectError::OutboundTypeViolation));
    }

    #[test]
    fn unreachable_ordinary_helpers_are_not_actor_effects() {
        let graph = [node(&[], &[]), node(&[2], &[])];
        assert_eq!(audit_effect(Some(1), &graph, &[0], &[]), Ok(()));
    }

    #[test]
    fn inferred_effect_is_not_silently_interpreted_as_never_or_any() {
        // Caller must not pass None for an omitted sends clause: this helper
        // has no inference entry point. Explicit never is audited only.
        assert_eq!(audit_effect::<u8>(None, &[], &[], &[]), Ok(()));
    }
}

#[cfg(test)]
mod nominal_exhaustive_tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Family { WorkerEvent, UnrelatedEvent }

    // Independent oracle: compute transitive closure by matrix saturation,
    // rather than traversing the worklist used by audit_effect.
    // Two distinct nominal families may have identical payload shapes.
    #[test]
    fn nominal_effect_matches_exhaustive_three_node_closure() {
        let families = [None, Some(Family::WorkerEvent), Some(Family::UnrelatedEvent)];
        let mut cases = 0usize;
        for edges in 0u16..512 {
            let mut closure = [[false; 3]; 3];
            for (i, row) in closure.iter_mut().enumerate() {
                for (j, connected) in row.iter_mut().enumerate() {
                    *connected = i == j || edges & (1 << (i * 3 + j)) != 0;
                }
            }
            for k in 0..3 {
                for i in 0..3 {
                    for j in 0..3 {
                        let connected = closure[i][k] && closure[k][j];
                        closure[i][j] |= connected;
                    }
                }
            }
            for assignment in 0usize..27 {
                let sends = [families[assignment % 3],
                    families[(assignment / 3) % 3], families[assignment / 9]];
                let graph: Vec<EffectNode<Family>> = (0..3).map(|i| EffectNode {
                    sends: sends[i].into_iter().collect(),
                    calls: (0..3).filter(|j| edges & (1 << (i * 3 + j)) != 0)
                        .map(|j| j as u32).collect(),
                }).collect();
                for roots_mask in 0u8..8 {
                    let roots: Vec<u32> = (0..3).filter(|i| roots_mask & (1 << i) != 0)
                        .map(|i| i as u32).collect();
                    for init_mode in 0..4 {
                        let init_root = init_mode == 1;
                        let init_send = match init_mode {
                            2 => Some(Family::WorkerEvent),
                            3 => Some(Family::UnrelatedEvent),
                            _ => None,
                        };
                        let initializers = [EffectNode {
                            sends: init_send.into_iter().collect(),
                            calls: if init_root { vec![0] } else { vec![] },
                        }];
                        let reachable = [0, 1, 2].map(|j|
                            (0..3).any(|i| (roots_mask & (1 << i) != 0
                                || (init_root && i == 0)) && closure[i][j]));
                        for allowed in families {
                            let forbidden = init_send.is_some_and(|v| Some(v) != allowed)
                                || (0..3).any(|i| reachable[i]
                                    && sends[i].is_some_and(|v| Some(v) != allowed));
                            let expected = if forbidden {
                                Err(EffectError::OutboundTypeViolation)
                            } else {
                                Ok(())
                            };
                            assert_eq!(audit_effect(allowed, &graph, &roots, &initializers),
                                expected, "edges={edges} assignment={assignment} roots={roots_mask} init={init_mode} allowed={allowed:?}");
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 1_327_104);
    }
}
