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
        "fnc leaf(int x): int { let n = x; while n < 42 do set n <- n+1; done return n; } fnc mid(int x): int { return leaf(x); } pub susp fnc main(): int { return mid(40); }",
        "fnc leaf(int x): int { stdio.println(x); return x; } pub susp fnc main(): int { return leaf(42); }",
    ]{
        assert!(compile(src).is_ok(),"ordinary compile must not change");
        let err=compile_with_task_turn_bound(src).unwrap_err();
        assert_eq!(err.code,"E_TASK_WORK_UNPROVEN","{err:?}");
    }
}
#[test]
fn actual_scalar_task_loop_and_independent_child_get_bounds(){
    let src="susp fnc child(int x): int { await sleeper(1ms); return x+1; } pub susp fnc main(): int { let n = 0; while n < 10000 do set n <- n+1; done return await child(n); }";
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
    let src = "susp fnc child(int x): int { await sleeper(1ms); return x+1; } pub susp fnc main(): int { let n = 0; while n < 10000 do set n <- n+1; done return await child(n); }";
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

#[test]
fn actual_compiler_direct_task_rank_certificate_preserves_guest() {
    use atto_compiler::{compile_with_direct_task_call_order_v1, task_turn_bound::{TaskWaitSiteKind as K, verify_direct_task_call_order_v1}};
    let source = "susp fnc leaf(int x): int { return x+1; } susp fnc mid(int x): int { return await leaf(x); } pub susp fnc main(): int { return await mid(41); }";
    let (wasm,sites,ranks)=compile_with_direct_task_call_order_v1(source).unwrap();
    assert_eq!(wasm,compile(source).unwrap());
    assert_eq!(ranks.len(),3);
    assert_eq!(sites.iter().filter(|s|matches!(s.kind,K::AwaitTaskCall{..})).count(),2);
    verify_direct_task_call_order_v1(&sites,&ranks).unwrap();
    let mut bad=ranks.clone(); for r in &mut bad { r.rank=0; }
    assert!(verify_direct_task_call_order_v1(&sites,&bad).is_err());
    let again=compile_with_direct_task_call_order_v1(source).unwrap();
    assert_eq!((sites,ranks),(again.1,again.2));
}

#[test]
fn compiler_certificate_refuses_external_timer_and_cooperative_loop() {
    use atto_compiler::compile_with_direct_task_call_order_v1;
    for source in [
        "pub susp fnc main(): int { await sleeper(1ms); return 42; }",
        "pub susp fnc main(): int { let n = 0; while n < 42 do set n <- n+1; done return n; }",
    ] {
        assert!(compile(source).is_ok());
        assert_eq!(compile_with_direct_task_call_order_v1(source).unwrap_err().code,"E_TASK_WORK_UNPROVEN");
    }
}

#[test]
fn direct_call_certificate_executes_actual_guest_and_releases_all_frames() {
    use atto_compiler::{compile_with_direct_task_call_order_v1,task_turn_bound::verify_direct_task_call_order_v1};
    use std::{io::Write,process::{Command,Stdio}};
    // The driver uses only the public task ABI, not private frame layout.
    // These three finite fixtures have independently specified result and trace.
    let driver = r#"
const assert=require('node:assert/strict');
const bytes=require('node:fs').readFileSync(0);
assert(WebAssembly.validate(bytes));
const mod=new WebAssembly.Module(bytes);
assert.deepEqual(WebAssembly.Module.imports(mod),[]);
const marker=WebAssembly.Module.customSections(mod,'atto.task.v1');
assert.equal(marker.length,1);
assert.deepEqual([...new Uint8Array(marker[0])],[1]);
const x=new WebAssembly.Instance(mod,{}).exports;
const expected=JSON.parse(process.argv[1]);
for(let run=0;run<16;run++){
  const root=x.atto_task_main(), live=new Set([root]), used=new Set([root]);
  const stack=[{h:root,wake:0n}], trace=[];
  let closes=0,maxDepth=1,result;
  assert.equal(typeof root,'bigint');assert.notEqual(root,0n);
  for(let turns=0;stack.length;turns++){
    assert(turns<32,'finite fixture exceeded turn budget');
    const current=stack.at(-1);
    const status=x.atto_task_resume(current.h,current.wake);
    current.wake=0n;trace.push(status);
    if(status===1){
      const child=x.atto_task_request(current.h);
      assert.equal(typeof child,'bigint');assert.notEqual(child,0n);
      assert(!used.has(child),'unexpected repeated activation identity');
      used.add(child);live.add(child);stack.push({h:child,wake:0n});
      maxDepth=Math.max(maxDepth,stack.length);
    }else if(status===0){
      const value=x.atto_task_result(current.h);
      x.atto_task_close(current.h);closes++;
      assert(live.delete(current.h));stack.pop();
      if(stack.length)stack.at(-1).wake=value;else result=value;
    }else if(status!==6)throw Error('unexpected request status '+status);
  }
  assert.equal(result,42n);
  assert.deepEqual(trace,expected.trace);
  assert.equal(maxDepth,expected.depth);
  assert.equal(closes,expected.closes);
  assert.equal(live.size,0);
  assert.equal(x.panic_code.value,0);
}
console.log('DIRECT_TASK_GUEST_PASS repetitions=16 trace='+expected.trace.join(',')+' closes='+expected.closes+' depth='+expected.depth);
"#;
    for (source,expected) in [
        ("susp fnc leaf(int x): int { return x+1; } susp fnc mid(int x): int { return await leaf(x); } pub susp fnc main(): int { return await mid(41); }",r#"{"trace":[1,1,0,0,0],"depth":3,"closes":3}"#),
        ("susp fnc leaf(int x): int { return x+1; } pub susp fnc main(): int { val a = await leaf(20); val b = await leaf(a); return b+20; }",r#"{"trace":[1,0,1,0,0],"depth":2,"closes":3}"#),
        ("pub susp fnc main(): int { return await (40+2); }",r#"{"trace":[0],"depth":1,"closes":1}"#),
    ] {
        let (wasm,sites,ranks)=compile_with_direct_task_call_order_v1(source).unwrap();
        verify_direct_task_call_order_v1(&sites,&ranks).unwrap();
        assert_eq!(wasm,compile(source).unwrap());
        let mut child=Command::new("node").args(["-e",driver,expected])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node required for compiled guest qualification");
        child.stdin.take().unwrap().write_all(&wasm).unwrap();
        let output=child.wait_with_output().unwrap();
        assert!(output.status.success(), "guest: {}",String::from_utf8_lossy(&output.stderr));
        print!("{}",String::from_utf8(output.stdout).unwrap());
    }
}
