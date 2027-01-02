//! Actual compiled scalar cleanup frames, bounded serial interleavings.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn compiled_cleanup_interleavings() {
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
const ptr=h=>Number(h&0xffffffffn);
const bytes=(x,h)=>new Uint8Array(x.memory.buffer,ptr(h),stride).slice();
function* interleave(a,b,prefix=[]){
  if(!a&&!b){yield prefix;return;}
  if(a)yield* interleave(a-1,b,[...prefix,0]);
  if(b)yield* interleave(a,b-1,[...prefix,1]);
}
let histories=0,operations=0,drops=0,completed=0;
for(let a=0;a<=3;a++)for(let b=0;b<=3;b++){
  for(const schedule of interleave(a+1,b+1)){
    let log=[];
    const x=new WebAssembly.Instance(mod,{atto:{print_i64:v=>log.push(Number(v)),print_newline:()=>{}}}).exports;
    const h=[x.atto_task_main(),x.atto_task_main()];
    assert(Math.abs(ptr(h[0])-ptr(h[1]))>=stride);
    const target=[a,b],stage=[0,0],closed=[false,false],expected=[];
    for(const i of schedule){
      const j=1-i,peer=bytes(x,h[j]);
      assert(!closed[i]);
      if(stage[i]===target[i]){
        x.atto_task_close(h[i]);
        if(stage[i]===1){expected.push(11);drops++;}
        if(stage[i]===2){expected.push(22,11);drops+=2;}
        closed[i]=true;
        const own=bytes(x,h[i]);
        assert(own.slice(16,32).every(v=>v===0),'request/result not scrubbed');
        assert(own.slice(40).every(v=>v===0),'capture slots not scrubbed');
      }else{
        const status=x.atto_task_resume(h[i],0n);
        stage[i]++;
        if(stage[i]===3){
          assert.equal(status,0);assert.equal(x.atto_task_result(h[i]),42n);
          expected.push(22,11);drops+=2;completed++;
        }else{
          assert.equal(status,5);assert.equal(x.atto_task_request(h[i]),BigInt(stage[i]));
        }
      }
      assert.deepEqual(log,expected,'cleanup order or count');
      assert.deepEqual(bytes(x,h[j]),peer,'peer frame changed');
      assert.equal(x.panic_code.value,0);
      operations++;
    }
    assert.deepEqual(closed,[true,true]);
    const recycled=x.atto_task_main();
    assert.equal(ptr(recycled),ptr(h[schedule.at(-1)]));
    assert(!h.includes(recycled),'reused generation');
    assert(bytes(x,recycled).slice(40).every(v=>v===0));
    x.atto_task_close(recycled);
    assert.deepEqual(log,expected,'unstarted recycled task invoked cleanup');
    histories++;
  }
}
assert.equal(histories,242);assert.equal(operations,1578);
assert.ok(drops>0&&completed>0);
console.log('RUST_CLEANUP_INTERLEAVINGS_PASS histories='+histories+' operations='+operations+' drops='+drops+' completed='+completed);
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
    assert!(receipt.starts_with("RUST_CLEANUP_INTERLEAVINGS_PASS histories=242 operations=1578 "));
    print!("{receipt}");
}
