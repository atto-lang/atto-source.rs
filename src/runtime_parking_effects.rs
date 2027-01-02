//! Internal effect closure over already-resolved callable IDs. No source
//! spelling recognition, guest admission, or continuation codegen here.
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParkingEffects {
    pub explicit_suspend: bool,
    pub runtime_park: bool,
    pub unresolved: bool,
}
impl ParkingEffects {
    pub fn requires_resumable_frame(self) -> bool {
        self.explicit_suspend || self.runtime_park || self.unresolved
    }
    pub fn requires_suspend_annotation(self) -> bool {
        self.explicit_suspend
    }
    pub fn safe_with_exclusive_loan(self) -> bool {
        !self.requires_resumable_frame()
    }
    fn union(self, other: Self) -> Self {
        Self {
            explicit_suspend: self.explicit_suspend || other.explicit_suspend,
            runtime_park: self.runtime_park || other.runtime_park,
            unresolved: self.unresolved || other.unresolved,
        }
    }
}

/// None denotes an unresolved/foreign/dynamic call; never proves nonparking.
/// The frontend is responsible for producing real resolved IDs, not names.
pub struct CallableParking {
    pub direct: ParkingEffects,
    pub calls: Vec<Option<usize>>,
}

pub fn infer_parking(nodes: &[CallableParking]) -> Result<Vec<ParkingEffects>, &'static str> {
    if nodes.len() > 1024 {
        return Err("parking graph callable budget exceeded");
    }
    let mut edges = 0usize;
    for node in nodes {
        if node.calls.len() > 1024 || node.calls.len() > 16384 - edges {
            return Err("parking graph edge budget exceeded");
        }
        edges += node.calls.len();
    }
    let mut reverse = vec![Vec::new(); nodes.len()];
    let mut effects: Vec<_> = nodes.iter().map(|n| n.direct).collect();
    for (caller, node) in nodes.iter().enumerate() {
        for target in &node.calls {
            match *target {
                Some(callee) if callee < nodes.len() => reverse[callee].push(caller),
                Some(_) => return Err("invalid resolved parking graph target"),
                None => effects[caller].unresolved = true,
            }
        }
    }
    // Monotonic 3-bit lattice: each row changes at most three times.
    let mut queue: VecDeque<_> = (0..nodes.len()).collect();
    let mut enqueued = vec![true; nodes.len()];
    while let Some(callee) = queue.pop_front() {
        enqueued[callee] = false;
        for &caller in &reverse[callee] {
            let next = effects[caller].union(effects[callee]);
            if next != effects[caller] {
                effects[caller] = next;
                if !enqueued[caller] {
                    queue.push_back(caller);
                    enqueued[caller] = true;
                }
            }
        }
    }
    Ok(effects)
}

/// Facts supplied by resolution for the whole expression, including receiver,
/// arguments, formatter, callbacks and the selected immediate primitive.
/// None for a physical-blocking summary means unknown, never permission.
pub struct ImmediateSite {
    pub root: usize,
    pub has_immediate_variant: bool,
}

/// Verify a batch against one bounded graph. Each site root is a synthetic
/// expression node, not the enclosing function (which may park elsewhere).
/// Calls to the ordinary fallback must never replace the selected primitive.
pub fn check_immediate_sites(
    nodes: &[CallableParking],
    direct_blocks: &[Option<bool>],
    sites: &[ImmediateSite],
) -> Result<Vec<Result<(), &'static str>>, &'static str> {
    if sites.len() > 16384 || direct_blocks.len() != nodes.len() {
        return Err("invalid immediate expression graph budget or summary count");
    }
    let effects = infer_parking(nodes)?;
    // Reuse the same monotone closure and graph limits for physical blocking,
    // keeping this dimension independent of language suspension permission.
    let blocking_nodes: Vec<_> = nodes.iter().zip(direct_blocks).map(|(n, b)| CallableParking {
        direct: ParkingEffects {
            runtime_park: *b == Some(true),
            unresolved: b.is_none(),
            ..ParkingEffects::default()
        },
        calls: n.calls.clone(),
    }).collect();
    let blocking = infer_parking(&blocking_nodes)?;
    let mut results = Vec::with_capacity(sites.len());
    for site in sites {
        let e = effects.get(site.root).ok_or("invalid immediate expression root")?;
        let b = blocking[site.root];
        results.push(if !site.has_immediate_variant {
            Err("E_NONBLOCKING_VARIANT_UNAVAILABLE")
        } else if e.unresolved || b.unresolved {
            Err("E_NONBLOCKING_EXPRESSION_UNRESOLVED")
        } else if b.runtime_park {
            Err("E_NONBLOCKING_EXPRESSION_MAY_BLOCK")
        } else if e.explicit_suspend {
            Err("E_NONBLOCKING_EXPRESSION_MAY_SUSPEND")
        } else if e.runtime_park {
            Err("E_NONBLOCKING_EXPRESSION_MAY_PARK")
        } else {
            Ok(())
        });
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    #[test]
    fn immediate_checks_nested_formatting_recursion_and_unrelated_parking() {
        let site = ImmediateSite { root: 0, has_immediate_variant: true };
        let cases = [
            (false, false, Some(false), Ok(())),
            (true, false, Some(false), Err("E_NONBLOCKING_EXPRESSION_MAY_PARK")),
            (false, true, Some(false), Err("E_NONBLOCKING_EXPRESSION_MAY_SUSPEND")),
            (false, false, Some(true), Err("E_NONBLOCKING_EXPRESSION_MAY_BLOCK")),
            (false, false, None, Err("E_NONBLOCKING_EXPRESSION_UNRESOLVED")),
        ];
        for (park, suspend, block, expected) in cases {
            let nodes = [
                node(Default::default(), vec![Some(1)]),
                node(Default::default(), vec![Some(2)]),
                node(ParkingEffects { runtime_park: park, explicit_suspend: suspend, unresolved: false }, vec![Some(1)]),
                node(ParkingEffects { runtime_park: true, ..Default::default() }, vec![Some(0)]),
            ];
            let flags = [Some(false), Some(false), block, Some(true)];
            assert_eq!(check_immediate_sites(&nodes, &flags, std::slice::from_ref(&site)).unwrap(), [expected]);
        }
    }

    #[test]
    fn immediate_rejects_unknown_calls_missing_variants_and_invalid_graphs() {
        let nodes = [node(Default::default(), vec![None])];
        let mut sites = [ImmediateSite { root: 0, has_immediate_variant: false },
                         ImmediateSite { root: 0, has_immediate_variant: true }];
        assert_eq!(check_immediate_sites(&nodes, &[Some(false)], &sites).unwrap(),
                   [Err("E_NONBLOCKING_VARIANT_UNAVAILABLE"), Err("E_NONBLOCKING_EXPRESSION_UNRESOLVED")]);
        assert!(check_immediate_sites(&nodes, &[], &sites).is_err());
        sites[0].root = 1;
        assert!(check_immediate_sites(&nodes, &[Some(false)], &sites).is_err());
    }

    use super::*;
    fn node(direct: ParkingEffects, calls: Vec<Option<usize>>) -> CallableParking {
        CallableParking { direct, calls }
    }
    #[test]
    fn runtime_parking_propagates_through_recursive_callers_without_annotation() {
        let empty = ParkingEffects::default();
        let park = ParkingEffects { runtime_park: true, ..empty };
        let rows = infer_parking(&[
            node(empty, vec![Some(1)]),
            node(empty, vec![Some(0), Some(2)]),
            node(park, vec![]),
            node(empty, vec![]),
        ]).unwrap();
        for row in &rows[..3] {
            assert!(row.requires_resumable_frame());
            assert!(!row.requires_suspend_annotation());
            assert!(!row.safe_with_exclusive_loan());
        }
        assert!(rows[3].safe_with_exclusive_loan());
    }
    #[test]
    fn explicit_and_unresolved_are_not_laundered() {
        let empty = ParkingEffects::default();
        let rows = infer_parking(&[
            node(ParkingEffects { explicit_suspend: true, ..empty }, vec![]),
            node(ParkingEffects { runtime_park: true, ..empty }, vec![Some(0)]),
            node(empty, vec![None]),
            node(empty, vec![Some(2)]),
        ]).unwrap();
        assert!(rows[1].explicit_suspend && rows[1].runtime_park);
        assert!(rows[1].requires_suspend_annotation());
        assert!(rows[3].unresolved);
        assert!(!rows[3].safe_with_exclusive_loan());
        assert!(!rows[3].requires_suspend_annotation());
    }
    #[test]
    fn rejects_invalid_ids_and_graph_budgets() {
        let empty = ParkingEffects::default();
        assert!(infer_parking(&[node(empty, vec![Some(1)])]).is_err());
        assert!(infer_parking(&[node(empty, vec![None; 1025])]).is_err());
        let too_many: Vec<_> = (0..1025).map(|_| node(empty, vec![])).collect();
        assert!(infer_parking(&too_many).is_err());
        let too_wide: Vec<_> = (0..17).map(|_| node(empty, vec![None; 1024])).collect();
        assert!(infer_parking(&too_wide).is_err());
    }
    #[test]
    fn differential_reachability_oracle_and_exact_budget() {
        fn next(state: &mut u64) -> usize {
            *state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (*state >> 32) as usize
        }
        let mut seed = 1127u64;
        for _ in 0..256 {
            let n = 1 + next(&mut seed) % 48;
            let nodes: Vec<_> = (0..n).map(|_| {
                let bits = next(&mut seed) % 16;
                let direct = ParkingEffects {
                    explicit_suspend: bits == 1,
                    runtime_park: bits == 2,
                    unresolved: bits == 3,
                };
                let calls = (0..next(&mut seed) % 8).map(|_| {
                    let target = next(&mut seed) % (n + 3);
                    if target < n { Some(target) } else { None }
                }).collect();
                node(direct, calls)
            }).collect();
            let actual = infer_parking(&nodes).unwrap();
            assert_eq!(actual.len(), n);
            for (root, observed) in actual.iter().enumerate() {
                let mut expected = ParkingEffects::default();
                let mut seen = vec![false; n];
                let mut pending = vec![root];
                while let Some(i) = pending.pop() {
                    if seen[i] { continue; }
                    seen[i] = true;
                    expected.explicit_suspend |= nodes[i].direct.explicit_suspend;
                    expected.runtime_park |= nodes[i].direct.runtime_park;
                    expected.unresolved |= nodes[i].direct.unresolved;
                    for target in &nodes[i].calls {
                        if let Some(t) = target { pending.push(*t); }
                        else { expected.unresolved = true; }
                    }
                }
                assert_eq!(*observed, expected);
                assert_eq!(observed.requires_suspend_annotation(), expected.explicit_suspend);
            }
        }
        let empty = ParkingEffects::default();
        let park = ParkingEffects { runtime_park: true, ..empty };
        let cycle: Vec<_> = (0..1024).map(|i| node(
            if i == 1023 { park } else { empty },
            vec![Some((i + 1) % 1024); 16],
        )).collect();
        assert!(infer_parking(&cycle).unwrap().iter().all(|r| *r == park));
    }

    #[test]
    fn exhaustive_three_callable_graphs_match_independent_transitive_closure() {
        fn mask(bits: usize) -> ParkingEffects {
            ParkingEffects {
                explicit_suspend: bits & 1 != 0,
                runtime_park: bits & 2 != 0,
                unresolved: bits & 4 != 0,
            }
        }
        let mut checked = 0;
        let mut one_hop_counterexamples = 0;
        for graph in 0usize..512 {
            let mut reachable = [[false; 3]; 3];
            let mut nodes: Vec<_> = (0..3)
                .map(|i| {
                    let calls = (0..3)
                        .filter(|&j| graph & (1 << (3 * i + j)) != 0)
                        .map(Some)
                        .collect();
                    node(mask(0), calls)
                })
                .collect();
            for (i, row) in reachable.iter_mut().enumerate() {
                for (j, entry) in row.iter_mut().enumerate() {
                    *entry = i == j || graph & (1 << (3 * i + j)) != 0;
                }
            }
            // Independent Floyd-Warshall reachability, not the production worklist.
            for k in 0..3 {
                let via = reachable[k];
                for row in &mut reachable {
                    if row[k] {
                        for (entry, &through) in row.iter_mut().zip(&via) {
                            *entry |= through;
                        }
                    }
                }
            }
            for labels in 0usize..512 {
                let local = [labels & 7, (labels >> 3) & 7, (labels >> 6) & 7];
                for (n, &bits) in nodes.iter_mut().zip(&local) {
                    n.direct = mask(bits);
                }
                let actual = infer_parking(&nodes).unwrap();
                for (i, row) in reachable.iter().enumerate() {
                    let mut expected = 0;
                    let mut one_hop = local[i];
                    for (j, &bits) in local.iter().enumerate() {
                        if row[j] {
                            expected |= bits;
                        }
                        if graph & (1 << (3 * i + j)) != 0 {
                            one_hop |= bits;
                        }
                    }
                    assert_eq!(actual[i], mask(expected), "graph={graph} labels={labels} root={i}");
                    assert_eq!(actual[i].requires_resumable_frame(), expected != 0);
                    assert_eq!(actual[i].requires_suspend_annotation(), expected & 1 != 0);
                    assert_eq!(actual[i].safe_with_exclusive_loan(), expected == 0);
                    one_hop_counterexamples += usize::from(one_hop != expected);
                    checked += 1;
                }
            }
            // Also exercise actual unresolved calls rather than only direct flags.
            for external in 0usize..8 {
                for (i, n) in nodes.iter_mut().enumerate() {
                    n.direct = mask(0);
                    n.calls.retain(Option::is_some);
                    if external & (1 << i) != 0 {
                        n.calls.push(None);
                    }
                }
                let actual = infer_parking(&nodes).unwrap();
                for (i, row) in reachable.iter().enumerate() {
                    let unresolved = row
                        .iter()
                        .enumerate()
                        .any(|(j, &reached)| reached && external & (1 << j) != 0);
                    assert_eq!(actual[i], mask(if unresolved { 4 } else { 0 }));
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 798_720);
        assert!(
            one_hop_counterexamples > 0,
            "oracle must reject one-hop inference"
        );
    }

}
