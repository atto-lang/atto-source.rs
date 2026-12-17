//! Actual compiled scalar cleanup frames, bounded serial interleavings.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn compiled_live_successor_cleanup() {
    let source = r#"pub susp fnc main(): int {
        val captured = 11;
        defer (|int x| -> _ -> { stdio.println(x); })(captured);
        await sleeper(1ms);
        defer (|int x| -> _ -> { stdio.println(x); })(22);
        await sleeper(2ms);
        return 42;
    }"#;
    let wasm = compile(source).expect("compile persistent scalar cleanup");
    assert_eq!(wasm, compile(source).unwrap());
    let driver = r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
const stride=(()=>{const p=new WebAssembly.Instance(mod,{atto:{print_i64:()=>{},print_newline:()=>{}}}).exports;
  p.atto_task_main();return Number(p.atto_task_main()&0xffffffffn)-8;})();
const ptr=h=>Number(h&0xffffffffn),gen=h=>BigInt.asUintN(64,h)>>32n;
const bytes=(x,h)=>new Uint8Array(x.memory.buffer,ptr(h),stride).slice();
const make=log=>new WebAssembly.Instance(mod,{atto:{print_i64:v=>log.push(Number(v)),print_newline:()=>{}}}).exports;
function* perm(a){if(!a.length){yield [];return;}for(let i=0;i<a.length;i++)for(const p of perm(a.filter((_,j)=>i!==j)))yield [a[i],...p];}
let histories=0,reuses=0,stale=0;
for(const depths of perm([0,1,2,3]))for(const order of perm([0,1,2,3])){
  const log=[],expected=[],x=make(log);
  const old=depths.map(()=>x.atto_task_main()),live=new Set(old),next=[];
  function check(){assert.deepEqual(log,expected);assert.equal(x.panic_code.value,0);}
  function isolated(h,fn){
    const peers=[...live].filter(v=>v!==h).map(v=>[v,bytes(x,v)]);
    fn();for(const [v,snapshot] of peers)assert.deepEqual(bytes(x,v),snapshot);
    check();
  }
  for(let i=0;i<4;i++)for(let j=0;j<depths[i];j++)isolated(old[i],()=>{
    const status=x.atto_task_resume(old[i],0n);
    if(j===2){assert.equal(status,0);assert.equal(x.atto_task_result(old[i]),42n);expected.push(22,11);}
    else{assert.equal(status,5);assert.equal(x.atto_task_request(old[i]),BigInt(j+1));}
  });
  for(let k=0;k<4;k+=2){
    for(const i of order.slice(k,k+2))isolated(old[i],()=>{
      x.atto_task_close(old[i]);live.delete(old[i]);
      if(depths[i]===1)expected.push(11);if(depths[i]===2)expected.push(22,11);
      const data=bytes(x,old[i]);assert(data.slice(16,32).every(v=>v===0));assert(data.slice(40).every(v=>v===0));
    });
    for(const i of order.slice(k,k+2).reverse()){
      isolated(null,()=>{
        const h=x.atto_task_main();
        assert.equal(ptr(h),ptr(old[i]));assert.equal(gen(h),gen(old[i])+1n);
        assert(bytes(x,h).slice(40).every(v=>v===0));live.add(h);next[i]=h;reuses++;
      });
      isolated(next[i],()=>{assert.equal(x.atto_task_resume(next[i],0n),5);assert.equal(x.atto_task_request(next[i]),1n);});
    }
  }
  assert.equal(live.size,4);
  for(const i of order.slice().reverse())isolated(next[i],()=>{
    assert.equal(x.atto_task_resume(next[i],0n),5);
    assert.equal(x.atto_task_request(next[i]),2n);
    assert.equal(x.atto_task_resume(next[i],0n),0);
    assert.equal(x.atto_task_result(next[i]),42n);expected.push(22,11);
    x.atto_task_close(next[i]);live.delete(next[i]);
  });
  assert.equal(live.size,0);histories++;
}
for(const op of ['atto_task_request','atto_task_resume','atto_task_result','atto_task_close'])for(let i=0;i<4;i++){
  const log=[],x=make(log),old=Array.from({length:4},()=>x.atto_task_main());
  for(const h of old){assert.equal(x.atto_task_resume(h,0n),5);x.atto_task_close(h);}
  const next=Array.from({length:4},()=>x.atto_task_main());
  for(const h of next)assert.equal(x.atto_task_resume(h,0n),5);
  const before=next.map(h=>bytes(x,h)),out=log.slice();
  assert.throws(()=>op==='atto_task_resume'?x[op](old[i],0n):x[op](old[i]),WebAssembly.RuntimeError);
  assert.equal(x.panic_code.value,7);assert.deepEqual(next.map(h=>bytes(x,h)),before);assert.deepEqual(log,out);stale++;
}
assert.equal(histories,576);assert.equal(reuses,2304);assert.equal(stale,16);
console.log('LIVE_SUCCESSOR_CLEANUP_PASS histories=576 reuses=2304 stale=16');
"#;
    let mut child = Command::new("node")
        .args(["-e", driver])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Node required for actual Wasm execution");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "actual cleanup refinement: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt = String::from_utf8(output.stdout).unwrap();
    assert_eq!(receipt.trim(), "LIVE_SUCCESSOR_CLEANUP_PASS histories=576 reuses=2304 stale=16");
    print!("{receipt}");
}
