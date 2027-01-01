//! Census from actual parser/checker output, not authored lifetime facts.
use atto_compiler::{check, lexer, parser};
use check::typed_cfg_census::{from_checked_program, PointKind};

fn checked(source: &str) -> check::TProgram {
    let ast = parser::Parser::new(lexer::lex(source).unwrap()).parse_program().unwrap();
    check::check(&ast).unwrap()
}

#[test]
fn actual_typed_branch_has_two_arms_and_shared_return() {
    let program = checked("pub fnc main(): int { let x = 40; if x eq 40 then set x <- x + 2; else set x <- 1; fi return x; }");
    let census = from_checked_program(&program).unwrap();
    let main = census.iter().find(|f| f.name == "main").unwrap();
    assert_eq!(main.points[main.entry].kind, PointKind::Set(0));
    let branches: Vec<_> = main.points.iter().filter(|p| p.kind == PointKind::Branch).collect();
    assert_eq!(branches.len(), 1);
    let branch = branches[0];
    assert_eq!(branch.reads, vec![0]);
    let yes = &main.points[branch.successors[0]];
    let no = &main.points[branch.successors[1]];
    assert_eq!(yes.kind, PointKind::Set(0));
    assert_eq!(no.kind, PointKind::Set(0));
    assert_eq!(yes.reads, vec![0]);
    assert!(no.reads.is_empty());
    assert_eq!(yes.successors, no.successors);
    let ret = &main.points[yes.successors[0]];
    assert_eq!(ret.kind, PointKind::Return);
    assert_eq!(ret.reads, vec![0]);
    assert!(ret.successors.is_empty());
    assert_eq!(census, from_checked_program(&program).unwrap());
}

#[test]
fn call_and_heap_effects_do_not_get_partial_certificates() {
    for source in [
        "fnc f(): int { return 42; } pub fnc main(): int { return f(); }",
        "define class C as pub let int n = 42; end pub fnc main(): int { let c = new C(); return c.n; }",
    ] {
        let program = checked(source);
        assert_eq!(from_checked_program(&program).unwrap_err().code, "E_TYPED_CENSUS");
    }
}

#[test]
fn checked_for_continue_routes_through_update_before_backedge() {
    let program = checked(include_str!("fixtures/pass/18-continue-in-for.atto"));
    let graph = from_checked_program(&program).unwrap();
    let main = graph.iter().find(|f| f.name == "main").unwrap();
    let (head_id, head) = main.points.iter().enumerate()
        .find(|(_, p)| p.kind == PointKind::LoopHead).unwrap();
    assert_eq!(head.successors.len(), 2);
    let jump = main.points.iter().find(|p| p.kind == PointKind::Continue).unwrap();
    let update = &main.points[jump.successors[0]];
    assert!(matches!(update.kind, PointKind::Set(_)));
    assert_eq!(update.successors, vec![head_id]);
    assert_eq!(main.points[head.successors[1]].kind, PointKind::Return);
}

#[test]
fn checked_unconditional_loop_break_targets_following_return() {
    let program = checked(include_str!("fixtures/pass/16-loop-break.atto"));
    let graph = from_checked_program(&program).unwrap();
    let main = graph.iter().find(|f| f.name == "main").unwrap();
    let head = main.points.iter().find(|p| p.kind == PointKind::LoopHead).unwrap();
    assert_eq!(head.successors.len(), 1);
    let jump = main.points.iter().find(|p| p.kind == PointKind::Break).unwrap();
    assert_eq!(main.points[jump.successors[0]].kind, PointKind::Return);
    assert!(main.points.iter().flat_map(|p| &p.successors).all(|&id| id < main.points.len()));
}

#[test]
fn nested_loop_transfers_bind_to_nearest_loop() {
    let program = checked("pub fnc main(): int { let x = 0; loop { loop { set x <- x + 1; break; } if x eq 42 then break; fi continue; } return x; }");
    let graph = from_checked_program(&program).unwrap();
    let main = graph.iter().find(|f| f.name == "main").unwrap();
    let breaks: Vec<_> = main.points.iter().filter(|p| p.kind == PointKind::Break).collect();
    assert_eq!(breaks.len(), 2);
    assert_ne!(breaks[0].successors, breaks[1].successors);
    assert_eq!(breaks.iter().filter(|p| main.points[p.successors[0]].kind == PointKind::Return).count(), 1);
    let cont = main.points.iter().find(|p| p.kind == PointKind::Continue).unwrap();
    assert_eq!(main.points[cont.successors[0]].kind, PointKind::LoopHead);
}

#[test]
fn scalar_worklist_converges_on_actual_compiler_cycles() {
    use check::typed_cfg_census::scalar_liveness;
    let program = checked(include_str!("fixtures/pass/18-continue-in-for.atto"));
    let graphs = from_checked_program(&program).unwrap();
    let facts = scalar_liveness(&program).unwrap();
    for (graph, fact) in graphs.iter().zip(&facts) {
        assert_eq!(graph.name, fact.function);
        for (id, point) in graph.points.iter().enumerate() {
            if !fact.is_reachable(id) { continue; }
            for slot in 0..8 {
                let out = point.successors.iter().any(|&succ|
                    fact.live_before(succ, slot) == Some(true));
                let killed = point.kind == PointKind::Set(slot);
                let input = point.reads.contains(&slot) || (out && !killed);
                assert_eq!(fact.live_after(id, slot), Some(out));
                assert_eq!(fact.live_before(id, slot), Some(input));
            }
        }
        let (head, _) = graph.points.iter().enumerate()
            .find(|(_, p)| p.kind == PointKind::LoopHead).unwrap();
        assert!(fact.live_before(head, 0).unwrap());
        assert!(fact.live_before(head, 2).unwrap());
    }
}

#[test]
fn overwritten_slots_do_not_extend_liveness_before_definition() {
    use check::typed_cfg_census::scalar_liveness;
    let program = checked("pub fnc main(): int { let x = 1; set x <- 42; return x; }");
    let graphs = from_checked_program(&program).unwrap();
    let facts = scalar_liveness(&program).unwrap();
    let graph = &graphs[0];
    let fact = &facts[0];
    let first = graph.entry;
    let second = graph.points[first].successors[0];
    assert_eq!(fact.live_before(first, 0), Some(false));
    assert_eq!(fact.live_after(first, 0), Some(false));
    assert_eq!(fact.live_before(second, 0), Some(false));
    assert_eq!(fact.live_after(second, 0), Some(true));
    assert_eq!(fact.live_before(usize::MAX, 0), None);
    for (id, point) in graph.points.iter().enumerate() {
        if point.kind == PointKind::Exit {
            assert_eq!(fact.live_before(id, 0), None);
        }
    }
}

#[test]
fn typed_read_occurrences_do_not_collapse_repeated_reads() {
    let program = checked("fnc repeat(int a, int b): int { return a + b * a; } pub fnc main(): int { return 42; }");
    let graphs = from_checked_program(&program).unwrap();
    let g = graphs.iter().find(|f| f.name == "repeat").unwrap();
    let point = &g.points[g.entry];
    assert_eq!(point.kind, PointKind::Return);
    assert_eq!(point.read_occurrences, vec![0, 1, 0]);
    assert_eq!(point.reads, vec![0, 1]);
}

#[test]
fn actual_typed_liveness_matches_independent_path_witness() {
    use check::typed_cfg_census::{FunctionCensus, scalar_liveness};
    use std::collections::BTreeSet;
    // A slot is live at a point iff a path reaches a use before the next
    // definition. This search uses no fixed-point equations or solver state.
    fn witness(g: &FunctionCensus, starts: Vec<usize>, slot: u32) -> bool {
        let mut todo = starts;
        let mut seen = BTreeSet::new();
        while let Some(id) = todo.pop() {
            if !seen.insert(id) { continue; }
            let p = &g.points[id];
            if p.read_occurrences.contains(&slot) { return true; }
            if p.kind == PointKind::Set(slot) { continue; }
            todo.extend(p.successors.iter().copied());
        }
        false
    }
    let sources = [
        "pub fnc main(): int { let x = 1; set x <- 42; return x; }",
        "pub fnc main(): int { let x = 40; if x eq 40 then set x <- x + 2; else set x <- 1; fi return x; }",
        include_str!("fixtures/pass/18-continue-in-for.atto"),
        include_str!("fixtures/pass/16-loop-break.atto"),
        "pub fnc main(): int { let x = 0; loop { loop { set x <- x + 1; break; } if x eq 42 then break; fi continue; } return x; }",
        "fnc repeat(int a, int b): int { return a + b * a; } pub fnc main(): int { return 42; }",
    ];
    let mut checked_pairs = 0;
    for source in sources {
        let program = checked(source);
        let graphs = from_checked_program(&program).unwrap();
        let facts = scalar_liveness(&program).unwrap();
        for (g, f) in graphs.iter().zip(&facts) {
            let mut reachable = BTreeSet::new();
            let mut todo = vec![g.entry];
            while let Some(id) = todo.pop() {
                if reachable.insert(id) { todo.extend(g.points[id].successors.iter().copied()); }
            }
            let mut slots = BTreeSet::new();
            for p in &g.points {
                slots.extend(p.read_occurrences.iter().copied());
                if let PointKind::Set(slot) = p.kind { slots.insert(slot); }
                assert_eq!(p.reads, p.read_occurrences.iter().copied().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>());
            }
            slots.insert(u32::MAX); // deliberately absent slot
            for (id,p) in g.points.iter().enumerate() {
                assert_eq!(f.is_reachable(id), reachable.contains(&id));
                for &slot in &slots {
                    let expected_in = reachable.contains(&id).then(|| witness(g, vec![id], slot));
                    let expected_out = reachable.contains(&id).then(|| witness(g, p.successors.clone(), slot));
                    assert_eq!(f.live_before(id,slot),expected_in,"{} point {id} slot {slot}",g.name);
                    assert_eq!(f.live_after(id,slot),expected_out,"{} point {id} slot {slot}",g.name);
                    checked_pairs += 1;
                }
            }
        }
    }
    assert!(checked_pairs > 100);
    println!("TYPED_LIVENESS_PATH_PAIRS {checked_pairs}");
}
