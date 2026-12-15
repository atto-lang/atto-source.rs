use atto_compiler::{compile,compile_with_task_turn_bound};
#[test]
fn checked_task_bound_counts_duplicate_calls_and_preserves_guest(){
    let one="fnc leaf(int x): int { return x + 1; } pub susp fnc main(): int { return leaf(40); }";
    let two="fnc leaf(int x): int { return x + 1; } pub susp fnc main(): int { return leaf(20) + leaf(20); }";
    let (a,aa)=compile_with_task_turn_bound(one).unwrap();
    let (b,bb)=compile_with_task_turn_bound(two).unwrap();
    assert_eq!(a,compile(one).unwrap());assert_eq!(b,compile(two).unwrap());
    assert_eq!(aa.len(),1);assert_eq!(bb.len(),1);
    assert!(bb[0].max_nodes_per_step>aa[0].max_nodes_per_step);
    // leaf = function entry + return + binary + two operands = 5;
    // call includes its argument, hence 7 per occurrence.
    assert_eq!(aa[0].max_nodes_per_step,8);
    assert_eq!(bb[0].max_nodes_per_step,16);
    assert_eq!(bb[0].max_typed_node_visits,bb[0].dispatcher_visits*16);
}
#[test]
fn transitive_recursion_loop_and_host_work_fail_closed_only_in_bound_profile(){
    for src in [
        "fnc leaf(int x): int { return leaf(x); } fnc mid(int x): int { return leaf(x); } pub susp fnc main(): int { return mid(40); }",
        "fnc leaf(int x): int { let n = x; while n < 42 do n = n+1; done return n; } fnc mid(int x): int { return leaf(x); } pub susp fnc main(): int { return mid(40); }",
        "fnc leaf(int x): int { stdio.println(x); return x; } pub susp fnc main(): int { return leaf(42); }",
    ]{
        assert!(compile(src).is_ok(),"ordinary compile must not change");
        let err=compile_with_task_turn_bound(src).unwrap_err();
        assert_eq!(err.code,"E_TASK_WORK_UNPROVEN","{err:?}");
    }
}
#[test]
fn actual_scalar_task_loop_and_independent_child_get_bounds(){
    let src="susp fnc child(int x): int { await sleeper(1ms); return x+1; } pub susp fnc main(): int { let n = 0; while n < 10000 do n = n+1; done return await child(n); }";
    let (wasm,bounds)=compile_with_task_turn_bound(src).unwrap();
    assert_eq!(wasm,compile(src).unwrap());assert_eq!(bounds.len(),2);
    assert!(bounds.iter().all(|b|b.max_typed_node_visits>0&&b.dispatcher_visits<=8388608));
}
#[test]
fn exponential_shared_callee_multiplicity_cannot_bypass_cap(){
    let mut src=String::from("fnc f0(int x): int { return x; }\n");
    for n in 1..=20{src+=&format!("fnc f{n}(int x): int {{ return f{}(x)+f{}(x); }}\n",n-1,n-1);}
    src+="pub susp fnc main(): int { return f20(0); }";
    assert!(compile(&src).is_ok());
    assert_eq!(compile_with_task_turn_bound(&src).unwrap_err().code,"E_TASK_WORK_UNPROVEN");
}

#[test]
fn actual_checked_task_wait_sites_distinguish_call_timer_and_cooperation() {
    use atto_compiler::{compile_with_task_wait_sites_v1, task_turn_bound::TaskWaitSiteKind as K};
    let src = "susp fnc child(int x): int { await sleeper(1ms); return x+1; } pub susp fnc main(): int { let n = 0; while n < 10000 do n = n+1; done return await child(n); }";
    let (wasm, sites) = compile_with_task_wait_sites_v1(src).unwrap();
    assert_eq!(wasm, compile(src).unwrap());
    let timer = sites.iter().find(|s| s.kind == K::Timer).expect("actual typed timer site");
    assert!(sites.iter().any(|s| s.kind == (K::AwaitTaskCall { function: timer.function })));
    assert!(sites.iter().any(|s| s.kind == K::CooperativeBackEdge));
    assert!(sites.iter().any(|s| s.kind == K::ResumeDelivery));
    let ids: std::collections::BTreeSet<_> =
        sites.iter().map(|s| (s.function, s.pc)).collect();
    assert_eq!(ids.len(), sites.len());
    assert_eq!(sites, compile_with_task_wait_sites_v1(src).unwrap().1);
}

#[test]
fn advisory_wait_sites_refuse_opaque_and_recursive_work() {
    use atto_compiler::compile_with_task_wait_sites_v1;
    for source in [
        "fnc leaf(int x): int { return leaf(x); } pub susp fnc main(): int { return leaf(42); }",
        "fnc leaf(int x): int { stdio.println(x); return x; } pub susp fnc main(): int { return leaf(42); }",
    ] {
        assert!(compile(source).is_ok());
        assert_eq!(compile_with_task_wait_sites_v1(source).unwrap_err().code, "E_TASK_WORK_UNPROVEN");
    }
}
