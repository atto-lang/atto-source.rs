//! Production correspondence for the finite reverse-import closure oracle.
use atto_compiler::incremental::{ImportGraph, RefreshPlanner};
use atto_compiler::linker::LinkUnit;
use std::collections::{BTreeMap, BTreeSet};

const PATHS: [&str; 4] = ["lib/a.atto", "lib/b.atto", "lib/c.atto", "lib/d.atto"];
const FILES: [&str; 4] = ["a.atto", "b.atto", "c.atto", "d.atto"];

// Encode only non-self edges; the SMT model additionally covers self edges.
fn rows(n: usize, mask: usize) -> [usize; 4] {
    let mut r = [0; 4];
    let mut bit = 0;
    for (i, row) in r.iter_mut().enumerate().take(n) {
        for j in 0..n {
            if i != j {
                if mask & (1 << bit) != 0 {
                    *row |= 1 << j;
                }
                bit += 1;
            }
        }
    }
    r
}

// Independent Floyd-Warshall oracle, not the production reverse worklist.
fn reach(n: usize, mut r: [usize; 4]) -> [usize; 4] {
    for (i, row) in r.iter_mut().enumerate().take(n) {
        *row |= 1 << i;
    }
    for k in 0..n {
        let via = r[k];
        for row in r.iter_mut().take(n) {
            if *row & (1 << k) != 0 {
                *row |= via;
            }
        }
    }
    r
}
fn names(n: usize, mask: usize) -> BTreeSet<String> {
    PATHS.iter().take(n).enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, p)| (*p).to_string()).collect()
}
fn affected(n: usize, r: [usize; 4], seed: usize) -> BTreeSet<String> {
    let mask = r.iter().take(n).enumerate()
        .fold(0, |out, (i, row)| out | (usize::from(row & seed != 0) << i));
    names(n, mask)
}
fn graph(n: usize, r: [usize; 4]) -> ImportGraph {
    let edges: BTreeMap<_, _> = PATHS.iter().take(n).enumerate().map(|(i, p)| {
        let deps = PATHS.iter().take(n).enumerate()
            .filter(|(j, _)| r[i] & (1 << j) != 0)
            .map(|(_, q)| (*q).to_string()).collect();
        ((*p).to_string(), deps)
    }).collect();
    ImportGraph { edges }
}

#[test]
fn actual_four_vertex_worklist_matches_floyd_warshall() {
    let mut count = 0;
    for mask in 0..4096 {
        let r = rows(4, mask);
        let g = graph(4, r);
        let closure = reach(4, r);
        for seed in 0..16 {
            assert_eq!(g.affected_by(&names(4, seed)), affected(4, closure, seed));
            count += 1;
        }
    }
    assert_eq!(count, 65_536);
    println!("PRODUCTION_GRAPH_CASES={count}");
}

fn source(r: [usize; 4], n: usize) -> Vec<String> {
    r.iter().take(n).map(|row| {
        let mut s = String::from("use namespace demo;\n");
        for (j, file) in FILES.iter().enumerate().take(n) {
            if row & (1 << j) != 0 {
                s.push_str(&format!("import module M{j} from \"./{file}\";\n"));
            }
        }
        s.push_str("pub fnc f(): int { return 0; }\n");
        s
    }).collect()
}
fn units(src: &[String], rebind: usize) -> Vec<LinkUnit<'_>> {
    src.iter().enumerate().map(|(i, s)| LinkUnit {
        path: PATHS[i],
        package: if rebind & (1 << i) != 0 { "acme@2.0.0" } else { "acme@1.0.0" },
        source: s,
    }).collect()
}

#[test]
fn actual_refresh_planner_all_three_vertex_edge_transitions() {
    let mut count = 0;
    let sources: Vec<_> = (0..64).map(|mask| source(rows(3, mask), 3)).collect();
    for old in 0..64 {
        for new in 0..64 {
            let a = rows(3, old);
            let b = rows(3, new);
            let rebind = (old ^ (new >> 1)) & 7;
            let mut seed = rebind;
            let mut union = [0; 4];
            for i in 0..3 {
                if a[i] != b[i] { seed |= 1 << i; }
                union[i] = a[i] | b[i];
            }
            let initial = units(&sources[old], 0);
            let next = units(&sources[new], rebind);
            let mut planner = RefreshPlanner::default();
            assert_eq!(planner.update(&initial).unwrap(), names(3, 7));
            assert_eq!(planner.update(&next).unwrap(), affected(3, reach(3, union), seed),
                "old={old} new={new} rebind={rebind}");
            let parses = planner.parsed_units();
            assert!(planner.update(&next).unwrap().is_empty());
            assert_eq!(planner.parsed_units(), parses);
            count += 1;
        }
    }
    assert_eq!(count, 4096);
    println!("PRODUCTION_REFRESH_TRANSITIONS={count}");
}

#[test]
fn late_parse_failure_does_not_publish_staged_edges_or_digests() {
    // Old chain a->b->c, proposed chain a->c, then fail at c after a and b.
    let old = source([2, 4, 0, 0], 3);
    let edited = source([4, 0, 0, 0], 3);
    let before = units(&old, 0);
    let next = units(&edited, 0);
    let mut broken = units(&edited, 0);
    broken[2].source = "import module";
    let mut planner = RefreshPlanner::default();
    planner.update(&before).unwrap();
    assert_eq!(planner.parsed_units(), 3);
    let expected = ImportGraph::build(&broken).unwrap_err();
    assert_eq!(planner.update(&broken).unwrap_err(), expected);
    let attempts = planner.parsed_units();
    assert_eq!(attempts, 6);
    assert!(planner.update(&before).unwrap().is_empty());
    assert_eq!(planner.parsed_units(), attempts);
    assert_eq!(planner.update(&next).unwrap(), names(3, 3));
    assert_eq!(planner.parsed_units(), attempts + 2);
    assert!(planner.update(&next).unwrap().is_empty());
    assert_eq!(planner.update(&[]).unwrap(), names(3, 7));
    assert!(planner.update(&[]).unwrap().is_empty());
}
