//! Exhaustive finite graph oracle for deterministic lockfile installation.
use atto_compiler::dependency_lock::{install_order, Lock, LockedPackage, Source};

fn permutations(prefix: &mut Vec<usize>, rest: &[usize], out: &mut Vec<Vec<usize>>) {
    if rest.is_empty() {
        out.push(prefix.clone());
        return;
    }
    for (i, &value) in rest.iter().enumerate() {
        prefix.push(value);
        let mut remaining = rest.to_vec();
        remaining.remove(i);
        permutations(prefix, &remaining, out);
        prefix.pop();
    }
}

#[test]
fn four_node_graphs_match_independent_permutation_oracle() {
    let nodes = [0usize, 1, 2, 3];
    let edges: Vec<_> = nodes.iter().flat_map(|&a| {
        nodes.iter().filter(move |&&b| a != b).map(move |&b| (a, b))
    }).collect();
    let mut orders = Vec::new();
    permutations(&mut Vec::new(), &nodes, &mut orders);
    assert_eq!(orders.len(), 24);
    let identity = |n: usize| format!("@acme.test.pkg{n}@1.0.0");
    let mut acyclic = 0;
    let mut cyclic = 0;
    for mask in 0usize..(1usize << edges.len()) {
        let deps: Vec<_> = edges.iter().enumerate()
            .filter(|(i, _)| mask & (1 << i) != 0)
            .map(|(_, &e)| e).collect();
        let lock = Lock {
            root: "@acme.test.root@1.0.0".into(),
            offline: true,
            uses_sha256: None,
            packages: nodes.iter().map(|&a| LockedPackage {
                name: format!("@acme.test.pkg{a}"),
                version: "1.0.0".into(),
                source: Source::Vendor(format!("vendor/pkg{a}")),
                tree_sha256: "0".repeat(64),
                deps: deps.iter().filter(|&&(u, _)| u == a)
                    .map(|&(_, b)| identity(b)).collect(),
            }).collect(),
        };
        let expected = orders.iter().find(|order| deps.iter().all(|&(a,b)| {
            order.iter().position(|&v| v == b).unwrap()
                < order.iter().position(|&v| v == a).unwrap()
        }));
        match expected {
            Some(order) => {
                acyclic += 1;
                let wanted: Vec<_> = order.iter().map(|&n| identity(n)).collect();
                assert_eq!(install_order(&lock).unwrap(), wanted, "graph {mask}");
                let mut reversed = lock.clone();
                reversed.packages.reverse();
                assert_eq!(install_order(&reversed).unwrap(), wanted, "reversed graph {mask}");
            }
            None => {
                cyclic += 1;
                assert_eq!(install_order(&lock).unwrap_err().code, "E_LOCK_CYCLE", "graph {mask}");
            }
        }
    }
    assert_eq!((acyclic, cyclic), (543, 3553));
}
