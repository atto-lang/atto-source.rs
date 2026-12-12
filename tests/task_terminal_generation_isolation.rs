//! Actual emitted task ABI: terminal generation reuse, stale token exclusion,
//! and unaffected live sibling. Test-only memory injection avoids 2^32 cycles.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn terminal_generation_rejection_preserves_closed_head_and_live_sibling() {
    let wasm=compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }")
        .expect("compile suspended scalar task");
    let driver=r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
const x=new WebAssembly.Instance(mod,{}).exports;
const ptr=h=>Number(BigInt.asUintN(64,h)&0xffffffffn);
const gen=h=>BigInt.asUintN(64,h)>>32n;
const snapshot=()=>new Uint8Array(x.memory.buffer).slice();
const first=x.atto_task_main(),sibling=x.atto_task_main();
assert.notEqual(ptr(first),ptr(sibling));
assert.equal(x.atto_task_resume(sibling,0n),5);
assert.equal(x.atto_task_request(sibling),1n);
x.atto_task_close(first);
new DataView(x.memory.buffer).setUint32(ptr(first)+12,0xfffffffe,true);
const terminal=x.atto_task_main();
assert.equal(ptr(terminal),ptr(first));
assert.equal(gen(terminal),0xffffffffn);
assert.notEqual(terminal,first);
assert.equal(x.atto_task_resume(terminal,0n),5);
assert.equal(x.atto_task_request(terminal),1n);
assert.equal(x.atto_task_resume(terminal,0n),0);
assert.equal(x.atto_task_result(terminal),42n);
x.atto_task_close(terminal);
const before=snapshot();
for(let i=0;i<16;i++){
  assert.throws(()=>x.atto_task_main(),WebAssembly.RuntimeError);
  assert.equal(x.panic_code.value,7);
  assert.deepEqual(snapshot(),before);
}
for(const stale of [first,terminal]){
  for(const method of ['atto_task_request','atto_task_resume','atto_task_result','atto_task_close']){
    assert.throws(()=>method==='atto_task_resume'?x[method](stale,0n):x[method](stale),WebAssembly.RuntimeError,method);
    assert.deepEqual(snapshot(),before,method);
  }
}
assert.equal(x.atto_task_request(sibling),1n);
assert.equal(x.atto_task_resume(sibling,0n),0);
assert.equal(x.atto_task_result(sibling),42n);
x.atto_task_close(sibling);
const fresh=x.atto_task_main();
assert.equal(ptr(fresh),ptr(sibling));
assert.equal(gen(fresh),gen(sibling)+1n);
assert.equal(x.atto_task_resume(fresh,0n),5);
assert.equal(x.atto_task_request(fresh),1n);
assert.equal(x.atto_task_resume(fresh,0n),0);
assert.equal(x.atto_task_result(fresh),42n);
x.atto_task_close(fresh);
console.log('TASK_TERMINAL_GENERATION_ISOLATION_PASS denied_allocations=16 stale_calls=8 sibling_recycles=1');
"#;
    let mut child=Command::new("node").args(["-e",driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output=child.wait_with_output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    let result=String::from_utf8(output.stdout).unwrap();
    assert_eq!(result.trim(),"TASK_TERMINAL_GENERATION_ISOLATION_PASS denied_allocations=16 stale_calls=8 sibling_recycles=1");
    print!("{result}");
}
