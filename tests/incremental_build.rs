//! Incremental compilation v1: content-addressed keys, cache hits,
//! reachability-scoped invalidation and reverse-dependency refresh sets.
use atto_compiler::incremental::{build_key, ImportGraph, IncrementalCompiler, RefreshPlanner};
use atto_compiler::linker::{compile_linked, LinkUnit};
use std::collections::BTreeSet;

const MAIN: &str = r#"
use namespace web;
import module Orders from "+lib/orders.atto";
pub fnc main(): int { return Orders.total(21); }
"#;
const ORDERS: &str = r#"
use namespace sales;
import module Math from "./math.atto";
export pub module Orders;
define module Orders as
    pub fnc total(int x): int { return Math.double(x); }
end
"#;
const MATH: &str = r#"
use namespace maths;
export pub module Math;
define module Math as
    pub fnc double(int x): int { return x * 2; }
end
"#;
const MATH_TRIPLE: &str = r#"
use namespace maths;
export pub module Math;
define module Math as
    pub fnc double(int x): int { return x * 3; }
end
"#;
const UNUSED_A: &str = r#"
use namespace extra;
export pub module Extra;
define module Extra as
    pub fnc one(): int { return 1; }
end
"#;
const UNUSED_B: &str = r#"
use namespace extra;
export pub module Extra;
define module Extra as
    pub fnc one(): int { return 2; }
end
"#;

fn units<'a>(math: &'a str, extra: &'a str) -> Vec<LinkUnit<'a>> {
    vec![
        LinkUnit {
            path: "src/main.atto",
            package: "acme@1.0.0",
            source: MAIN,
        },
        LinkUnit {
            path: "lib/orders.atto",
            package: "acme@1.0.0",
            source: ORDERS,
        },
        LinkUnit {
            path: "lib/math.atto",
            package: "acme@1.0.0",
            source: math,
        },
        LinkUnit {
            path: "lib/extra.atto",
            package: "acme@1.0.0",
            source: extra,
        },
    ]
}

fn graph3(math: &str) -> Vec<LinkUnit<'_>> {
    units(math, UNUSED_A).into_iter().take(3).collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn cache_hit_returns_byte_identical_artifact_without_recompiling() {
    let u = graph3(MATH);
    let direct = compile_linked("src/main.atto", &u).expect("fixture compiles");
    let mut c = IncrementalCompiler::default();
    let first = c.compile("src/main.atto", &u).unwrap();
    let second = c.compile("src/main.atto", &u).unwrap();
    assert_eq!(first, direct);
    assert_eq!(second, direct);
    assert_eq!((c.stats().hits, c.stats().misses), (1, 1));
}

#[test]
fn incremental_borrow_reports_recheck_current_cross_package_sources() {
    use atto_compiler::borrow_export::{self, ReportContext};
    use atto_compiler::sha256::hex_digest;

    let entry = "src/main.atto";
    let mut compiler = IncrementalCompiler::default();
    for (current, changed) in [(MATH, false), (MATH_TRIPLE, true)] {
        let mut units = graph3(current);
        units[2].package = "provider@1.0.0";
        let clean = compiler.compile(entry, &units).unwrap();
        assert_eq!(compiler.compile(entry, &units).unwrap(), clean);
        units.reverse();

        borrow_export::begin();
        let compiled = compiler.compile(entry, &units);
        let records = borrow_export::finish();
        assert_eq!(compiled.unwrap(), clean);
        assert_eq!(records.len(), 3);
        let report = borrow_export::report_lines(&records, &ReportContext {
            compiler_git_sha: &"a".repeat(40), source_sha256: "", source_path: "", case: None,
        });
        let math = report.lines().find(|line| line.contains("\"sourcePath\":\"lib/math.atto\"")).unwrap();
        assert!(math.contains(&format!("\"sourceSha256\":\"{}\",\"sourceUnitId\":2,", hex_digest(current.as_bytes()))));
        assert_eq!(math.contains(&hex_digest(MATH_TRIPLE.as_bytes())), changed);
    }
    assert_eq!((compiler.stats().hits, compiler.stats().misses), (2, 2));
}

#[test]
fn reachable_byte_change_always_invalidates() {
    let mut c = IncrementalCompiler::default();
    let a = c.compile("src/main.atto", &graph3(MATH)).unwrap();
    let b = c.compile("src/main.atto", &graph3(MATH_TRIPLE)).unwrap();
    assert_ne!(a, b, "different guest semantics must produce a different artifact");
    assert_eq!(c.stats().misses, 2);
    assert_ne!(
        build_key("src/main.atto", &graph3(MATH)).unwrap(),
        build_key("src/main.atto", &graph3(MATH_TRIPLE)).unwrap()
    );
}

#[test]
fn every_supplied_unit_is_keyed_because_the_linker_rejects_unreachable_units() {
    // compile_linked's *result* depends on unreachable inputs (E_UNBOUND),
    // so excluding them from the key would make a cache hit unsound.
    let with_extra = units(MATH, UNUSED_A);
    assert_eq!(compile_linked("src/main.atto", &with_extra).unwrap_err().code, "E_UNBOUND");
    assert_ne!(
        build_key("src/main.atto", &with_extra).unwrap(),
        build_key("src/main.atto", &units(MATH, UNUSED_B)).unwrap()
    );
    assert_ne!(
        build_key("src/main.atto", &with_extra).unwrap(),
        build_key("src/main.atto", &graph3(MATH)).unwrap()
    );
}

#[test]
fn key_is_independent_of_unit_order() {
    let mut reversed = graph3(MATH);
    reversed.reverse();
    assert_eq!(
        build_key("src/main.atto", &graph3(MATH)).unwrap(),
        build_key("src/main.atto", &reversed).unwrap()
    );
}

#[test]
fn package_identity_is_part_of_the_key() {
    let mut u = units(MATH, UNUSED_A);
    let before = build_key("src/main.atto", &u).unwrap();
    u[2].package = "acme@1.0.1";
    assert_ne!(before, build_key("src/main.atto", &u).unwrap());
}

#[test]
fn diagnostics_are_cached_and_identical() {
    let broken = r#"
use namespace maths;
export pub module Math;
define module Math as
    pub fnc double(int x): int { return x * ; }
end
"#;
    let u = graph3(broken);
    let mut c = IncrementalCompiler::default();
    let e1 = c.compile("src/main.atto", &u).expect_err("broken source must not emit a guest");
    let e2 = c.compile("src/main.atto", &u).expect_err("cached result must stay an error");
    assert_eq!(e1, e2);
    assert_eq!(c.stats().hits, 1);
}

#[test]
fn edit_refresh_set_is_changed_file_plus_transitive_importers() {
    let u = units(MATH, UNUSED_A);
    let g = ImportGraph::build(&u).unwrap();
    assert_eq!(
        g.affected_by(&set(&["lib/math.atto"])),
        set(&["lib/math.atto", "lib/orders.atto", "src/main.atto"])
    );
    assert_eq!(g.affected_by(&set(&["lib/extra.atto"])), set(&["lib/extra.atto"]));
    assert_eq!(
        g.reachable("src/main.atto").unwrap(),
        set(&["lib/math.atto", "lib/orders.atto", "src/main.atto"])
    );
}

#[test]
fn changed_since_last_reports_edits_additions_and_removals() {
    let mut c = IncrementalCompiler::default();
    assert_eq!(c.changed_since_last(&units(MATH, UNUSED_A)).len(), 4);
    assert!(c.changed_since_last(&units(MATH, UNUSED_A)).is_empty());
    assert_eq!(c.changed_since_last(&units(MATH_TRIPLE, UNUSED_A)), set(&["lib/math.atto"]));
    let fewer = &units(MATH_TRIPLE, UNUSED_A)[..3];
    assert_eq!(c.changed_since_last(fewer), set(&["lib/extra.atto"]));
}

#[test]
fn bounded_cache_evicts_oldest_and_rejects_bad_capacity() {
    assert!(IncrementalCompiler::with_capacity(0).is_err());
    assert!(IncrementalCompiler::with_capacity(4097).is_err());
    let mut c = IncrementalCompiler::with_capacity(1).unwrap();
    c.compile("src/main.atto", &graph3(MATH)).unwrap();
    c.compile("src/main.atto", &graph3(MATH_TRIPLE)).unwrap();
    assert_eq!((c.len(), c.stats().evictions), (1, 1));
    c.compile("src/main.atto", &graph3(MATH)).unwrap();
    assert_eq!(c.stats().misses, 3, "evicted entry must be recompiled");
}

#[test]
fn missing_entry_and_duplicate_paths_fail_closed() {
    let u = units(MATH, UNUSED_A);
    assert_eq!(build_key("src/nope.atto", &u).unwrap_err().code, "E_UNBOUND");
    let mut dup = units(MATH, UNUSED_A);
    dup[3].path = "lib/math.atto";
    assert_eq!(build_key("src/main.atto", &dup).unwrap_err().code, "E_DUPLICATE");
}

#[test]
fn package_rebind_is_reported_as_edit_even_when_source_is_unchanged() {
    let mut c = IncrementalCompiler::default();
    let mut u = graph3(MATH);
    c.changed_since_last(&u);
    u[2].package = "acme@1.0.1";
    assert_eq!(c.changed_since_last(&u), set(&["lib/math.atto"]));
}

#[test]
fn cross_package_rebind_rechecks_package_private_namespace_access() {
    let package_private_math = MATH.replace("export pub module", "export pub[pkg] module");
    let entry = "src/main.atto";
    let mut units = graph3(&package_private_math);
    let mut compiler = IncrementalCompiler::default();
    let original = compiler.compile(entry, &units).unwrap();

    // Only the provider's package changes. No source bytes or paths change.
    units[2].package = "external@1.0.0";
    let clean = compile_linked(entry, &units).unwrap_err();
    assert_eq!(clean.code, "E_VISIBILITY");
    assert_eq!(compiler.compile(entry, &units).unwrap_err(), clean);
    assert_eq!(compiler.compile(entry, &units).unwrap_err(), clean);

    units[2].package = units[1].package;
    assert_eq!(compiler.compile(entry, &units).unwrap(), original);
    assert_eq!(compiler.stats().misses, 2);
    assert_eq!(compiler.stats().hits, 2);
}

#[test]
fn cached_compile_does_not_suppress_borrow_export() {
    use atto_compiler::borrow_export::{self, Ev};

    let mut u = graph3(MATH);
    u[0].source = r#"
use namespace web;
import module Orders from "+lib/orders.atto";
define class Invoice as pub let int total = 0; end
pub fnc main(): int {
    let mut invoice = new Invoice();
    invoice.total = Orders.total(21);
    return invoice.total;
}
"#;
    u[2].package = "math@1.0.0";
    let mut c = IncrementalCompiler::default();
    let expected = c.compile("src/main.atto", &u).unwrap();
    borrow_export::begin();
    let direct = compile_linked("src/main.atto", &u);
    let direct_records = borrow_export::finish();
    assert_eq!(direct.unwrap(), expected);
    let direct_main = direct_records.iter().find(|record| record.function == "main").unwrap();
    assert!(direct_main.mir.as_ref().unwrap().iter().any(|(event, _)| {
        matches!(event, Ev::Write { .. })
    }));

    borrow_export::begin();
    let warm = c.compile("src/main.atto", &u);
    let warm_records = borrow_export::finish();
    assert_eq!(warm.unwrap(), expected);
    assert_eq!(warm_records.len(), direct_records.len());
    let warm_main = warm_records.iter().find(|record| record.function == "main").unwrap();
    assert_eq!(warm_main.mir, direct_main.mir);
    assert_eq!(c.stats().hits, 0);
}

#[test]
fn same_leaf_providers_keep_distinct_bindings_across_incremental_builds() {
    let entry = "src/main.atto";
    let mut units = [
        LinkUnit { path: entry, package: "app@1", source: concat!(
            "use namespace app;\n",
            "import namespace math as billing from \"+billing/math.atto\";\n",
            "import namespace math as metrics from \"+metrics/math.atto\";\n",
            "pub fnc main(): int { return billing.answer() + metrics.answer(); }",
        ) },
        LinkUnit { path: "billing/math.atto", package: "billing@1",
            source: "use namespace billing.math; pub fnc answer(): int { return 20; }" },
        LinkUnit { path: "metrics/math.atto", package: "metrics@1",
            source: "use namespace metrics.math; pub fnc answer(): int { return 22; }" },
    ];
    let mut compiler = IncrementalCompiler::default();
    let cold = compiler.compile(entry, &units).unwrap();
    units.swap(1, 2);
    assert_eq!(compiler.compile(entry, &units).unwrap(), cold);
    assert_eq!(compiler.stats().hits, 1);

    units[2].source = "use namespace billing.math; pub fnc answer(): int { return 21; }";
    let edited = compiler.compile(entry, &units).unwrap();
    assert_ne!(edited, cold);
    assert_eq!(edited, compile_linked(entry, &units).unwrap());
    assert_eq!(compiler.stats().misses, 2);
}

#[test]
fn byte_budget_bypasses_oversize_artifact_without_changing_compilation() {
    let u = graph3(MATH);
    let clean = compile_linked("src/main.atto", &u).unwrap();
    let mut c = IncrementalCompiler::with_limits(64, 1).unwrap();
    assert_eq!(c.compile("src/main.atto", &u).unwrap(), clean);
    assert_eq!(c.compile("src/main.atto", &u).unwrap(), clean);
    assert_eq!((c.len(), c.retained_bytes(), c.stats().hits, c.stats().misses), (0, 0, 0, 2));
    assert!(IncrementalCompiler::with_limits(64, 0).is_err());
}

#[test]
fn byte_budget_evicts_even_below_entry_capacity() {
    let u = graph3(MATH);
    let v = graph3(MATH_TRIPLE);
    let first = compile_linked("src/main.atto", &u).unwrap();
    let second = compile_linked("src/main.atto", &v).unwrap();
    let path_bytes: usize = u.iter().map(|x| x.path.len()).sum();
    let budget = first.len().max(second.len()) + path_bytes + 32;
    let mut c = IncrementalCompiler::with_limits(64, budget).unwrap();
    assert_eq!(c.compile("src/main.atto", &u).unwrap(), first);
    assert_eq!(c.compile("src/main.atto", &v).unwrap(), second);
    assert_eq!(c.len(), 1);
    assert_eq!(c.stats().evictions, 1);
    assert!(c.retained_bytes() <= budget);
    assert_eq!(c.compile("src/main.atto", &v).unwrap(), second);
    assert_eq!(c.stats().hits, 1);
}

#[test]
fn exact_hits_skip_import_graph_validation_but_edits_and_invalid_inputs_do_not() {
    let mut c = IncrementalCompiler::default();
    let u = graph3(MATH);
    let clean = compile_linked("src/main.atto", &u).unwrap();
    assert_eq!(c.compile("src/main.atto", &u).unwrap(), clean);
    assert_eq!(c.graph_validations(), 1);
    for _ in 0..16 {
        assert_eq!(c.compile("src/main.atto", &u).unwrap(), clean);
    }
    let mut reversed = graph3(MATH);
    reversed.reverse();
    assert_eq!(c.compile("src/main.atto", &reversed).unwrap(), clean);
    assert_eq!(c.graph_validations(), 1);
    assert_eq!(c.stats().hits, 17);

    let edited = graph3(MATH_TRIPLE);
    assert_eq!(
        c.compile("src/main.atto", &edited).unwrap(),
        compile_linked("src/main.atto", &edited).unwrap()
    );
    assert_eq!(c.graph_validations(), 2);

    let mut duplicate = graph3(MATH);
    duplicate[2].path = duplicate[1].path;
    let want = compile_linked("src/main.atto", &duplicate).unwrap_err();
    assert_eq!(c.compile("src/main.atto", &duplicate).unwrap_err(), want);
    assert_eq!(c.graph_validations(), 3);
    assert_eq!(c.compile("src/main.atto", &u).unwrap(), clean);
    assert_eq!(c.graph_validations(), 3);
}

#[test]
fn refresh_planner_rechecks_missing_provider_and_transitive_users() {
    let mut p = RefreshPlanner::default();
    let complete = graph3(MATH);
    assert_eq!(p.update(&complete).unwrap(), set(&["src/main.atto","lib/orders.atto","lib/math.atto"]));
    assert!(p.update(&complete).unwrap().is_empty());
    let missing = &complete[..2];
    assert_eq!(p.update(missing).unwrap(), set(&["src/main.atto","lib/orders.atto","lib/math.atto"]));
    assert_eq!(compile_linked("src/main.atto", missing).unwrap_err().code, "E_UNBOUND");
    assert_eq!(p.update(&complete).unwrap(), set(&["src/main.atto","lib/orders.atto","lib/math.atto"]));
    assert!(compile_linked("src/main.atto", &complete).is_ok());
}

#[test]
fn refresh_planner_rejects_duplicate_without_committing_and_tracks_package_rebind() {
    let mut p = RefreshPlanner::default();
    let mut complete = graph3(MATH);
    p.update(&complete).unwrap();
    let mut duplicate = graph3(MATH);
    duplicate[2].path = "lib/orders.atto";
    assert_eq!(p.update(&duplicate).unwrap_err().code, "E_DUPLICATE");
    assert!(p.update(&complete).unwrap().is_empty());
    complete[2].package = "acme@2.0.0";
    assert_eq!(p.update(&complete).unwrap(), set(&["src/main.atto","lib/orders.atto","lib/math.atto"]));
    assert!(p.update(&complete).unwrap().is_empty());
}

#[test]
fn refresh_planner_reports_removed_edges_and_reordered_inventory() {
    let mut p = RefreshPlanner::default();
    let complete = graph3(MATH);
    p.update(&complete).unwrap();
    let mut reordered = graph3(MATH);
    reordered.reverse();
    assert!(p.update(&reordered).unwrap().is_empty());
    let new_orders = r#"use namespace sales;
export pub module Orders;
define module Orders as
    pub fnc total(int x): int { return x * 2; }
end"#;
    let mut changed = graph3(MATH);
    changed[1].source = new_orders;
    changed.pop();
    assert_eq!(p.update(&changed).unwrap(), set(&["src/main.atto","lib/orders.atto","lib/math.atto"]));
    assert!(compile_linked("src/main.atto", &changed).is_ok());
    assert!(p.update(&changed).unwrap().is_empty());
}


#[test]
fn refresh_reuses_exact_import_parses_and_commits_deletion_transactionally() {
    let mut p = RefreshPlanner::default();
    let complete = graph3(MATH);
    let all = set(&["src/main.atto","lib/orders.atto","lib/math.atto"]);
    assert_eq!(p.update(&complete).unwrap(), all);
    assert_eq!(p.parsed_units(), 3);
    assert!(p.update(&complete).unwrap().is_empty());
    assert_eq!(p.parsed_units(), 3);
    let edited = graph3(MATH_TRIPLE);
    assert_eq!(p.update(&edited).unwrap(), all);
    assert_eq!(p.parsed_units(), 4);
    let mut duplicate = graph3(MATH_TRIPLE);
    duplicate[2].path = duplicate[1].path;
    assert_eq!(p.update(&duplicate).unwrap_err().code, "E_DUPLICATE");
    let attempted = p.parsed_units();
    assert!(p.update(&edited).unwrap().is_empty());
    assert_eq!(p.parsed_units(), attempted);
    assert_eq!(p.update(&[]).unwrap(), all);
    assert!(p.update(&[]).unwrap().is_empty());
    assert_eq!(p.parsed_units(), attempted);
    assert_eq!(p.update(&edited).unwrap(), all);
    assert_eq!(p.parsed_units(), attempted+3);
    assert!(build_key("src/main.atto", &[]).is_err());
}

#[test]
fn exhaustive_old_new_import_graph_union_matches_fixed_point() {
    use std::collections::BTreeMap;
    let names = ["a.atto", "b.atto", "c.atto"];
    let pairs: Vec<_> = (0..3).flat_map(|a| (0..3).filter(move |&b| a != b).map(move |b| (a,b))).collect();
    let make = |mask: usize| -> ImportGraph {
        let mut edges: BTreeMap<String,Vec<String>> = names.iter().map(|n| (n.to_string(),Vec::new())).collect();
        for (i,&(a,b)) in pairs.iter().enumerate() {
            if mask & (1<<i) != 0 { edges.get_mut(names[a]).unwrap().push(names[b].to_string()); }
        }
        ImportGraph { edges }
    };
    let mut cases = 0;
    let mut old_only_disagreements = 0;
    let mut new_only_disagreements = 0;
    for old in 0..64 {
        for new in 0..64 {
            let union = make(old | new);
            for seed in 0..8 {
                let changed: BTreeSet<String> = names.iter().enumerate().filter(|(i,_)| seed & (1<<i) != 0).map(|(_,n)| n.to_string()).collect();
                let mut expected = seed;
                loop {
                    let before = expected;
                    for (i,&(a,b)) in pairs.iter().enumerate() {
                        if (old | new) & (1<<i) != 0 && before & (1<<b) != 0 { expected |= 1<<a; }
                    }
                    if before == expected { break; }
                }
                let expected: BTreeSet<String> = names.iter().enumerate().filter(|(i,_)| expected & (1<<i) != 0).map(|(_,n)| n.to_string()).collect();
                assert_eq!(union.affected_by(&changed),expected);
                old_only_disagreements += usize::from(make(old).affected_by(&changed) != expected);
                new_only_disagreements += usize::from(make(new).affected_by(&changed) != expected);
                cases += 1;
            }
        }
    }
    assert_eq!(cases,32768);
    assert!(old_only_disagreements > 0 && new_only_disagreements > 0);
    println!("IMPORT_UNION cases={cases} old_only_rejected={old_only_disagreements} new_only_rejected={new_only_disagreements}");
}

#[test]
fn refresh_failed_parse_keeps_previous_edges_and_reuses_unchanged_units() {
    let mut planner = RefreshPlanner::default();
    let initial = graph3(MATH);
    planner.update(&initial).unwrap();
    let mut bad = graph3(MATH_TRIPLE);
    bad[0].source = "import module";
    let expected = ImportGraph::build(&bad).unwrap_err();
    assert_eq!(planner.update(&bad).unwrap_err(), expected);
    let attempts = planner.parsed_units();
    assert!(planner.update(&initial).unwrap().is_empty());
    assert_eq!(planner.parsed_units(), attempts);
    let edited = graph3(MATH_TRIPLE);
    assert_eq!(planner.update(&edited).unwrap(), set(&["src/main.atto","lib/orders.atto","lib/math.atto"]));
    assert_eq!(planner.parsed_units(), attempts+1);
}

#[test]
fn cold_warm_edit_invalid_rollback_differential_history() {
    let mut cache = IncrementalCompiler::default();
    let mut planner = RefreshPlanner::default();
    let initial = graph3(MATH);
    let edited = graph3(MATH_TRIPLE);
    let mut invalid = graph3(MATH_TRIPLE);
    invalid[0].source = "import module";
    let mut duplicate = graph3(MATH_TRIPLE);
    duplicate[2].path = duplicate[1].path;
    let mut reordered = graph3(MATH);
    reordered.reverse();
    let mut rebound = graph3(MATH);
    rebound[2].package = "acme@2.0.0";
    let scenarios = [&initial[..], &edited[..], &invalid[..], &duplicate[..],
        &reordered[..], &rebound[..], &initial[..2], &[][..]];
    // Compare exact results including diagnostics; a failed editor update
    // must leave the last admitted graph available for rollback.
    for i in 0..scenarios.len() {
        for j in 0..scenarios.len() {
            for snapshot in [scenarios[i], scenarios[j], &initial[..], &initial[..]] {
                let direct = compile_linked("src/main.atto", snapshot);
                assert_eq!(cache.compile("src/main.atto", snapshot), direct,
                    "cold/warm differential history {i},{j}");
                let expected = ImportGraph::build(snapshot);
                if snapshot.is_empty() {
                    assert!(planner.update(snapshot).is_ok());
                } else {
                    match expected {
                        Ok(_) => { planner.update(snapshot).unwrap(); },
                        Err(e) => {
                            assert_eq!(planner.update(snapshot).unwrap_err(), e);
                        }
                    }
                }
            }
            assert!(planner.update(&initial).unwrap().is_empty());
        }
    }
    println!("COLD_WARM_EDIT_ROLLBACK comparisons=256 histories=64");
}

#[test]
fn invalid_inventory_uses_cold_linker_diagnostic_precedence() {
    let mut cache = IncrementalCompiler::default();
    let good = graph3(MATH);
    let baseline = cache.compile("src/main.atto", &good).unwrap();
    let mut duplicate_and_bad_header = graph3(MATH);
    duplicate_and_bad_header[0].source = "import module";
    duplicate_and_bad_header[2].path = duplicate_and_bad_header[1].path;
    let mut bad_package = graph3(MATH);
    bad_package[0].package = "";
    let mut bad_path = graph3(MATH);
    bad_path[0].path = "../main.atto";
    let mut bad_header = graph3(MATH);
    bad_header[0].source = "import module";
    let scenarios = [
        ("src/main.atto", &[][..]),
        ("src/main.atto", &duplicate_and_bad_header[..]),
        ("src/main.atto", &bad_package[..]),
        ("src/main.atto", &bad_path[..]),
        ("../main.atto", &good[..]),
        ("src/absent.atto", &bad_header[..]),
        ("src/main.atto", &bad_header[..]),
    ];
    for (entry, inventory) in scenarios {
        let direct = compile_linked(entry, inventory);
        assert!(direct.is_err());
        for _ in 0..2 {
            assert_eq!(cache.compile(entry, inventory), direct);
        }
        assert_eq!(cache.compile("src/main.atto", &good).unwrap(), baseline);
    }
}


// Common-source #316 uses the same three-name inventory census. This
// independently exercises the production Rust import parser/refresh planner,
// not the reference QueryEngine, and does not claim guest execution.
#[test]
fn refresh_inventory_insert_remove_matches_independent_cone_oracle() {
    const NAMES: [&str; 3] = ["a", "b", "c"];
    const MODULES: [&str; 3] = ["A", "B", "C"];
    const PATHS: [&str; 3] = ["lib/a.atto", "lib/b.atto", "lib/c.atto"];
    const PAIRS: [(usize, usize); 6] = [(0, 1), (0, 2), (1, 0), (1, 2), (2, 0), (2, 1)];
    let has = |mask: u8, i: usize| mask & (1 << i) != 0;
    let mut graphs = Vec::new();
    for present in 0u8..8 {
        for edges in 0u8..64 {
            if PAIRS.iter().enumerate().any(|(i, &(a, b))|
                has(edges, i) && (!has(present, a) || !has(present, b))) {
                continue;
            }
            // Independent acyclicity oracle: a topological permutation exists.
            let orders = [[0, 1, 2], [0, 2, 1], [1, 0, 2],
                          [1, 2, 0], [2, 0, 1], [2, 1, 0]];
            if orders.iter().any(|rank| PAIRS.iter().enumerate().all(
                |(i, &(a, b))| !has(edges, i) || rank[a] < rank[b])) {
                graphs.push((present, edges));
            }
        }
    }
    assert_eq!(graphs.len(), 38);
    let sources = |present: u8, edges: u8| -> Vec<(usize, String)> {
        (0..3).filter(|&i| has(present, i)).map(|i| {
            let mut source = format!("use namespace inventory_{};\n", NAMES[i]);
            for (k, &(a, b)) in PAIRS.iter().enumerate() {
                if a == i && has(edges, k) {
                    source.push_str(&format!("import module {} from \"./{}.atto\";\n",
                                             MODULES[b], NAMES[b]));
                }
            }
            source.push_str(&format!("export pub module {};\ndefine module {} as\n    pub fnc value(): int {{ return 1; }}\nend\n",
                                     MODULES[i], MODULES[i]));
            (i, source)
        }).collect()
    };
    fn link_units(sources: &[(usize, String)]) -> Vec<LinkUnit<'_>> {
        sources.iter().map(|(i, source)| LinkUnit {
            path: PATHS[*i], package: "inventory@1.0.0", source: source.as_str(),
        }).collect()
    }
    let names = |mask: u8| -> BTreeSet<String> {
        PATHS.iter().enumerate().filter(|(i, _)| has(mask, *i))
            .map(|(_, name)| name.to_string()).collect()
    };
    let row = |edges: u8, i: usize| -> u8 {
        PAIRS.iter().enumerate().filter(|(k, (a, _))| *a == i && has(edges, *k))
            .fold(0, |mask, (_, (_, b))| mask | (1 << b))
    };
    let mut transitions = 0;
    for &(old_present, old_edges) in &graphs {
        for &(new_present, new_edges) in &graphs {
            let edited = old_present ^ new_present;
            if edited.count_ones() != 1 {
                continue;
            }
            let common = old_present & new_present;
            if PAIRS.iter().enumerate().any(|(i, &(a, b))|
                has(old_edges ^ new_edges, i) && has(common, a) && has(common, b)) {
                continue;
            }
            transitions += 1;
            let old_sources = sources(old_present, old_edges);
            let new_sources = sources(new_present, new_edges);
            let old = link_units(&old_sources);
            let new = link_units(&new_sources);
            // A source edit includes surviving modules with changed import text.
            let mut changed = edited;
            for i in 0..3 {
                if has(common, i) && row(old_edges, i) != row(new_edges, i) {
                    changed |= 1 << i;
                }
            }
            // Independent fixed point of importer reachability on the union.
            let mut expected = changed;
            loop {
                let before = expected;
                for (i, &(a, b)) in PAIRS.iter().enumerate() {
                    if has(old_edges | new_edges, i) && has(before, b) {
                        expected |= 1 << a;
                    }
                }
                if expected == before { break; }
            }
            // Assert that generated imports really reach the intended paths.
            for (units, present, edges) in [(&old, old_present, old_edges),
                                            (&new, new_present, new_edges)] {
                if !units.is_empty() {
                    let actual = ImportGraph::build(units).unwrap();
                    assert_eq!(actual.edges.len(), present.count_ones() as usize);
                    for (i, &path) in PATHS.iter().enumerate() {
                        if has(present, i) {
                            let got: BTreeSet<_> = actual.edges[path].iter().cloned().collect();
                            assert_eq!(got, names(row(edges, i)));
                        }
                    }
                }
            }
            let mut planner = RefreshPlanner::default();
            assert_eq!(planner.update(&old).unwrap(), names(old_present));
            assert_eq!(planner.update(&new).unwrap(), names(expected),
                       "inventory {old_present}/{old_edges} -> {new_present}/{new_edges}");
            let parsed = planner.parsed_units();
            assert!(planner.update(&new).unwrap().is_empty());
            assert_eq!(planner.parsed_units(), parsed);
        }
    }
    assert_eq!(transitions, 192);
}
