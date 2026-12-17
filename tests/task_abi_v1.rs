//! atto.task.v1: compiled `susp` callables executed by an independent,
//! minimal reference scheduler (Node, virtual clock). The production
//! browser scheduler is OresScheduler in atto-lang.github.io/play; this
//! driver only implements the documented step contract (docs/TASK_ABI_V1.md)
//! so the compiler's guest output is checked without that repository.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const DRIVER: &str = r#"
const fs = require('node:fs');
const wasm = fs.readFileSync(0);
if (!WebAssembly.validate(wasm)) throw Error('invalid Wasm');
const mod = new WebAssembly.Module(wasm);
const marker = WebAssembly.Module.customSections(mod, 'atto.task.v1');
if (marker.length !== 1 || new Uint8Array(marker[0])[0] !== 1) throw Error('missing atto.task.v1 marker');
const names = WebAssembly.Module.exports(mod).map(e => e.name);
if (names.includes('main')) throw Error('task guest must not export main');
let out = '';
let memory;
const atto = {
  print_i64: v => { out += String(v); }, print_bool: v => { out += v ? 'true' : 'false'; },
  print_newline: () => { out += '\n'; }, print_f64: v => { out += String(v); },
  print_str: (p, n) => { out += new TextDecoder().decode(new Uint8Array(memory.buffer, p, n)); },
};
const imports = {};
for (const imp of WebAssembly.Module.imports(mod)) {
  if (imp.module !== 'atto' || !(imp.name in atto)) throw Error('unexpected import ' + imp.name);
  (imports.atto ??= {})[imp.name] = atto[imp.name];
}
const inst = new WebAssembly.Instance(mod, imports);
memory = inst.exports.memory;
const x = inst.exports;
const tasks = new Map(); const futures = new Set(); const ready = []; const timers = [];
let next = 1, now = 0, turns = 0, live = 0;
const admit = (h, kind) => { const id = next++; tasks.set(id, { id, h, kind, wake: 0n, waiters: [], done: false }); live++; return id; };
const wakeUp = (t, v, front) => { t.wake = v; front ? ready.unshift(t.id) : ready.push(t.id); };
const root = admit(x.atto_task_main(), 'root'); ready.push(root);
for (;;) {
  const id = ready.shift();
  if (id === undefined) {
    if (!timers.length) { if (live) throw Error('deadlock'); break; }
    timers.sort((a, b) => a.at - b.at || a.seq - b.seq);
    const t = timers.shift(); now = Math.max(now, t.at); wakeUp(tasks.get(t.id), 0n, false); continue;
  }
  const t = tasks.get(id); const w = t.wake; t.wake = 0n;
  if (++turns > 1e6) throw Error('turn budget');
  const s = x.atto_task_resume(t.h, w);
  if (s === 0) {
    t.done = true; t.result = x.atto_task_result(t.h); x.atto_task_close(t.h); live--;
    for (const wid of t.waiters) wakeUp(tasks.get(wid), t.result, t.kind === 'call');
  } else if (s === 1) {
    const c = admit(x.atto_task_request(t.h), 'call'); tasks.get(c).waiters.push(id); ready.unshift(c);
  } else if (s === 2) {
    const f = Number(x.atto_task_request(t.h)); if (!futures.has(f)) throw Error('bad future');
    const target = tasks.get(f); if (target.done) wakeUp(t, target.result, false); else target.waiters.push(id);
  } else if (s === 3 || s === 4) {
    const c = admit(x.atto_task_request(t.h), s === 3 ? 'task' : 'detached');
    if (s === 3) futures.add(c); ready.push(c); wakeUp(t, s === 3 ? BigInt(c) : 0n, true);
  } else if (s === 5) {
    timers.push({ id, at: now + Number(x.atto_task_request(t.h)), seq: turns });
  } else if (s === 6) { wakeUp(t, 0n, false); }
  else throw Error('bad status ' + s);
}
if (x.panic_code.value !== 0) throw Error('panicked');
process.stdout.write(JSON.stringify({ value: String(tasks.get(root).result), stdout: out, now }));
"#;

fn run(src: &str) -> String {
    let wasm = compile(src).unwrap_or_else(|d| panic!("compile rejected task guest: {d}"));
    assert_eq!(wasm, compile(src).unwrap(), "deterministic output");
    let mut child = Command::new("node").args(["-e", DRIVER])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node is required for real Wasm guest execution");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "task guest failed: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn task_await_and_detached_task_run_on_scheduler() {
    let got = run(include_str!("fixtures/task/tasks-async.atto"));
    assert_eq!(got, r#"{"value":"42","stdout":"42\n","now":0}"#);
}

#[test]
fn sleeper_suspends_on_a_host_timer() {
    let got = run(include_str!("fixtures/task/timers-sleep.atto"));
    assert_eq!(got, r#"{"value":"42","stdout":"","now":100}"#);
}

#[test]
fn lexical_borrow_ends_before_await() {
    let got = run(include_str!("fixtures/task/borrow-suspension.atto"));
    assert_eq!(got, r#"{"value":"43","stdout":"","now":0}"#);
}

#[test]
fn loops_recursion_strings_and_interleaving_survive_suspension() {
    let got = run(include_str!("fixtures/task/interleaving.atto"));
    // worker(10, 20ms) wakes at 20/40/60 and worker(1, 30ms) at 30/60/90.
    // At t=60 both are due; the timer registered first (at t=30) runs first.
    assert_eq!(got, r#"{"value":"156","stdout":"120\ntrue\n10\n1\n10\n1\n10\n1\nsum\n33\n10000\ndetached\n","now":90}"#);
}

#[test]
fn ordinary_modules_are_unchanged_by_the_task_abi() {
    let wasm = compile("pub fnc main(): int { return 42; }").unwrap();
    let marker = b"atto.task.v1";
    assert!(!wasm.windows(marker.len()).any(|w| w == marker));
}

#[test]
fn susp_main_may_spawn_and_mail_actors() {
    // Actor delivery is the host Mailman's job (OresVM lane); here we check
    // the guest carries both the actor and the task ABI surfaces.
    let wasm = compile(include_str!("fixtures/task/actors-interleave.atto")).expect("compiles");
    for needle in [&b"atto.task.v1"[..], b"atto.actors", b"actor_receive", b"atto_task_resume", b"actor_send"] {
        assert!(wasm.windows(needle.len()).any(|w| w == needle), "missing {}", String::from_utf8_lossy(needle));
    }
}

#[test]
fn direct_call_suspending_lambdas_lower_to_susp_callables() {
    // typed `suspends |int n| -> n + 1` with a captured task Future upstream
    let got = run(include_str!("fixtures/task/suspends.atto"));
    assert_eq!(got, r#"{"value":"42","stdout":"42\n","now":0}"#);
    // untyped `susp |x| : int -> x + 1`, parameter type fixed by its call
    let got = run(include_str!("fixtures/task/susp-shorthand.atto"));
    assert_eq!(got, r#"{"value":"43","stdout":"","now":0}"#);
}

#[test]
fn request_rejects_closed_and_completed_frames_before_reuse() {
    let source = "pub susp fnc main(): int { val n = 40; await sleeper(1ms); return n + 2; }";
    let wasm = compile(source).expect("compile actual pending task");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const fresh = () => new WebAssembly.Instance(mod, {}).exports;
function pending(x) {
  const h = x.atto_task_main();
  assert.equal(x.atto_task_resume(h, 0n), 5);
  assert.equal(x.atto_task_request(h), 1n);
  return h;
}
for (const terminal of ['closed', 'done', 'reused']) {
  const x = fresh(), h = pending(x);
  if (terminal === 'done') {
    assert.equal(x.atto_task_resume(h, 0n), 0);
    assert.equal(x.atto_task_result(h), 42n);
  } else {
    x.atto_task_close(h);
    if (terminal === 'reused') {
      const next = pending(x);
      assert.notEqual(next, h);
      assert.equal(next & 0xffffffffn, h & 0xffffffffn);
    }
  }
  assert.throws(() => x.atto_task_request(h), WebAssembly.RuntimeError, terminal);
  assert.equal(x.panic_code.value, 7);
}
const x = fresh(), h = pending(x);
assert.equal(x.atto_task_resume(h, 0n), 0);
assert.equal(x.atto_task_result(h), 42n);
x.atto_task_close(h);
assert.equal(x.panic_code.value, 0);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for generated guest regression");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "request lifecycle regression: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn task_handle_requires_an_allocated_frame_start() {
    let wasm = compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }")
        .expect("compile pending task");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
const fresh = () => new WebAssembly.Instance(mod, {}).exports;
const low = h => Number(h & 0xffffffffn);
for (const method of ['atto_task_request', 'atto_task_resume', 'atto_task_result', 'atto_task_close']) {
  const x = fresh();
  const first = x.atto_task_main(), second = x.atto_task_main();
  assert.equal(x.atto_task_resume(first, 0n), 5);
  assert.equal(x.atto_task_request(first), 1n); // genuine older frame
  assert.equal(x.atto_task_resume(second, 0n), 5);
  const p = low(first) + 8;
  // Populate only ordinary frame payload slots, never allocation metadata.
  // A matching header in payload bytes must not make it an allocated frame.
  // +8 is inside the first frame under any admitted class (minimum 40 bytes)
  // and is not the start of the next bump allocation.
  const v = new DataView(x.memory.buffer);
  v.setInt32(p + 8, method === 'atto_task_result' ? 3 : 1, true);
  v.setInt32(p + 12, 1, true);
  v.setBigInt64(p + 24, 123n, true);
  const forged = (1n << 32n) | BigInt(p);
  assert.throws(() => x[method](forged, 0n), WebAssembly.RuntimeError, method);
  assert.equal(x.panic_code.value, 7, method);
}
const x = fresh(), first = x.atto_task_main(), second = x.atto_task_main();
assert.equal(x.atto_task_resume(first, 0n), 5);
assert.equal(x.atto_task_resume(second, 0n), 5);
x.atto_task_close(first);
const recycled = x.atto_task_main();
assert.equal(low(recycled), low(first));
assert.notEqual(recycled, first);
assert.equal(x.atto_task_resume(recycled, 0n), 5);
assert.equal(x.atto_task_request(recycled), 1n);
assert.equal(x.atto_task_resume(second, 0n), 0);
assert.equal(x.atto_task_result(second), 42n);
assert.equal(x.atto_task_resume(recycled, 0n), 0);
assert.equal(x.atto_task_result(recycled), 42n);
x.atto_task_close(second); x.atto_task_close(recycled);
assert.equal(x.panic_code.value, 0);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for actual Wasm provenance regression");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "frame provenance regression: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn task_bitmap_capacity_and_many_live_frames() {
    let wasm = compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }")
        .expect("compile actual pending task");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
const x = new WebAssembly.Instance(mod, {}).exports;
const cap = 16 * 65536 - 16384;
assert.equal(x.memory.buffer.byteLength, 16 * 65536);
// Derive the emitted main-task class size from two fresh bump allocations.
const stride = (() => {
  const p = new WebAssembly.Instance(mod, {}).exports;
  const a = Number(p.atto_task_main() & 0xffffffffn);
  const b = Number(p.atto_task_main() & 0xffffffffn);
  return b - a;
})();
const handles = [];
const expected = Math.floor((cap - 8) / stride);
for(let i=0;i<expected;i++) {
    const h=x.atto_task_main();
    assert.equal(Number(h & 0xffffffffn),8+i*stride);
    handles.push(h);
}
assert.equal(handles.length,expected);
assert.equal(x.panic_code.value,0);
const bitmap = new Uint8Array(x.memory.buffer, cap, 16384);
let bits=0;
for(const byte of bitmap) for(let n=byte;n;n>>>=1) bits+=n&1;
assert.equal(bits,expected,'one bit per allocated frame start, no interior bits');
for(const h of [handles[0],handles[1],handles[expected>>1],handles.at(-1)]){
    assert.equal(x.atto_task_resume(h,0n),5);
    assert.equal(x.atto_task_request(h),1n);
    assert.equal(x.atto_task_resume(h,0n),0);
    assert.equal(x.atto_task_result(h),42n);
}
for(const h of handles) x.atto_task_close(h);
const recycled=x.atto_task_main();
assert.equal(recycled & 0xffffffffn, handles.at(-1) & 0xffffffffn);
assert.notEqual(recycled,handles.at(-1));
assert.equal(x.atto_task_resume(recycled,0n),5);
assert.equal(x.atto_task_request(recycled),1n);
const y = new WebAssembly.Instance(mod, {}).exports;
for(let i=0;i<expected;i++) y.atto_task_main();
const before=Buffer.from(new Uint8Array(y.memory.buffer,cap,16384));
assert.throws(()=>y.atto_task_main(),WebAssembly.RuntimeError);
assert.equal(y.panic_code.value,3);
assert.deepEqual(Buffer.from(new Uint8Array(y.memory.buffer,cap,16384)),before);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for actual Wasm bitmap regression");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "bitmap capacity regression: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn exhausted_task_frame_generation_does_not_consume_free_list_head() {
    let wasm = compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }")
        .expect("compile task for generation boundary regression");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
const x = new WebAssembly.Instance(mod, {}).exports;
const ptr = h => Number(h & 0xffffffffn);
const a=x.atto_task_main(), b=x.atto_task_main();
assert.notEqual(ptr(a),ptr(b));
x.atto_task_close(a); x.atto_task_close(b);
const view=new DataView(x.memory.buffer);
const snapshot=()=>new Uint8Array(x.memory.buffer).slice();
// Test-only fault injection: simulate exhaustion without billions of cycles.
view.setUint32(ptr(b)+12,0xffffffff,true);
const before=snapshot();
for(let i=0;i<2;i++){
  assert.throws(()=>x.atto_task_main(),WebAssembly.RuntimeError);
  assert.equal(x.panic_code.value,7);
  assert.deepEqual(snapshot(),before,'rejected reuse changed frame storage');
}
// Repair test fixture only: ensure the rejected head was not unlinked.
view.setUint32(ptr(b)+12,0xfffffffe,true);
const c=x.atto_task_main();
assert.equal(ptr(c),ptr(b));
assert.equal(BigInt.asUintN(64,c)>>32n,0xffffffffn);
const d=x.atto_task_main();
assert.equal(ptr(d),ptr(a));
assert.notEqual(d,a);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for emitted Wasm regression");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "generation reuse regression: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn interleaved_task_frames_are_disjoint_and_scrubbed_on_recycle() {
    // Scalar continuation-frame baseline only: this does not run deferred
    // handlers or qualify close/cancel semantics for suspended cleanup.
    let wasm = compile("pub susp fnc main(): int { let int n = 40; await sleeper(1ms); set n = 41; await sleeper(2ms); return n + 1; }").expect("compile pending scalar task");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const x = new WebAssembly.Instance(mod, {}).exports;
const ptr = h => Number(h & 0xffffffffn);
// Derive the emitted main-task class size; frames of one type share it.
const stride = (() => {
  const p = new WebAssembly.Instance(mod, {}).exports;
  p.atto_task_main();
  return Number(p.atto_task_main() & 0xffffffffn) - 8;
})();
const bytes = h => new Uint8Array(x.memory.buffer, ptr(h), stride);
const payloadZero = h => {
  const b = bytes(h);
  assert(b.slice(16,32).every(v => v === 0), 'result/request not cleared');
  assert(b.slice(40).every(v => v === 0), 'capture/local payload not cleared');
};
const a = x.atto_task_main();
assert.equal(x.atto_task_resume(a,0n),5);
assert.equal(x.atto_task_request(a),1n);
const b = x.atto_task_main();
assert.equal(ptr(b), ptr(a)+stride, 'overlapping frames');
assert.equal(x.atto_task_resume(b,0n),5);
const savedB = bytes(b).slice();
assert.equal(x.atto_task_resume(a,0n),5);
assert.equal(x.atto_task_request(a),2n);
assert.deepEqual(bytes(b),savedB,'resume of A mutated B');
x.atto_task_close(a);
payloadZero(a);
assert.deepEqual(bytes(b),savedB,'close of A mutated B');
const c = x.atto_task_main();
assert.equal(ptr(c),ptr(a),'expected recycled frame');
assert.notEqual(c,a,'generation must change on reuse');
payloadZero(c);
assert.equal(x.atto_task_resume(c,0n),5);
assert.equal(x.atto_task_request(c),1n);
assert.equal(x.atto_task_resume(b,0n),5);
assert.equal(x.atto_task_request(b),2n);
assert.equal(x.atto_task_resume(b,0n),0);
assert.equal(x.atto_task_result(b),42n);
x.atto_task_close(b);
payloadZero(b);
assert.equal(x.atto_task_resume(c,0n),5);
assert.equal(x.atto_task_resume(c,0n),0);
assert.equal(x.atto_task_result(c),42n);
x.atto_task_close(c);
payloadZero(c);
assert.equal(x.panic_code.value,0);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for generated frame regression");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "frame lifetime regression: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn failed_child_argument_does_not_allocate_an_unpublished_frame() {
    let source = r#"fnc bad(int n): int { return n * n; }
        susp fnc child(int a, int b): int { await sleeper(1ms); return a + b; }
        pub susp fnc main(): int { return await child(40, bad(4611686018427387904)); }"#;
    let wasm=compile(source).expect("actual fallible argument task");
    let driver=r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(mod),[]);
const x=new WebAssembly.Instance(mod,{}).exports;
const ptr=h=>Number(h&0xffffffffn);
const stride=(()=>{const p=new WebAssembly.Instance(mod,{}).exports;p.atto_task_main();
  return Number(p.atto_task_main()&0xffffffffn)-8;})();
const a=x.atto_task_main();
assert.throws(()=>x.atto_task_resume(a,0n),WebAssembly.RuntimeError);
const bits=()=>new Uint8Array(x.memory.buffer,0xfc000,16384).reduce((count,b)=>{
  for(let n=b;n;n>>>=1)count+=n&1;return count;
},0);
assert.equal(bits(),1,'failed argument allocated an unpublished child');
const b=x.atto_task_main();
assert.equal(ptr(b),ptr(a)+stride,'failed argument consumed a child frame');
assert.equal(bits(),2);
"#;
    let mut child=Command::new("node").args(["-e",driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out=child.wait_with_output().unwrap();
    assert!(out.status.success(),"child admission regression: {}",String::from_utf8_lossy(&out.stderr));
}

#[test]
fn staged_child_arguments_preserve_order_and_mixed_scalar_bits() {
    let got=run(r#"fnc first(): int { stdio.println(1); return 40; }
        fnc second(): bool { stdio.println(2); return true; }
        fnc third(): float { stdio.println(3); return -0.5; }
        susp fnc child(int a, bool b, float c): int {
            await sleeper(1ms);
            if b then if c eq -0.5 then return a + 2; fi fi
            return 0;
        }
        pub susp fnc main(): int { return await child(first(), second(), third()); }"#);
    assert_eq!(got,r#"{"value":"42","stdout":"1\n2\n3\n","now":1}"#);
}

#[test]
fn ordinary_task_loops_spend_fuel_and_preserve_locals_across_cooperation() {
    let wasm=compile(r#"pub susp fnc main(): int {
        let n = 0;
        if true then
            while n < 10000 do
                n = n + 1;
            done
        fi
        return n;
    }"#).expect("compile actual ordinary task loop");
    let driver=r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
const x=new WebAssembly.Instance(mod,{}).exports;
const a=x.atto_task_main(), b=x.atto_task_main();
for(let turn=0;turn<2;turn++){
  assert.equal(x.atto_task_resume(a,0n),6,'ordinary task loop did not cooperate');
  assert.equal(x.atto_task_resume(b,0n),6,'peer ordinary task loop did not cooperate');
}
for(const h of [b,a]){
  assert.equal(x.atto_task_resume(h,0n),0);
  assert.equal(x.atto_task_result(h),10000n);
  x.atto_task_close(h);
}
assert.equal(x.panic_code.value,0);
"#;
    let mut child=Command::new("node").args(["-e",driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out=child.wait_with_output().unwrap();
    assert!(out.status.success(),"cooperative loop regression: {}",String::from_utf8_lossy(&out.stderr));
}

#[test]
fn implicit_cooperation_cannot_carry_an_enclosing_lexical_loan() {
    let prefix = "define class Payload as pub let int value = 42; end\n";
    for loop_src in [
        "while n < 10000 do n = n + 1; done",
        "loop { n = n + 1; if n eq 10000 then break; fi }",
        "for (let i = 0; i < 10000; i++) { n = n + 1; }",
    ] {
        let src=format!("{prefix} pub susp fnc main(): int {{ val payload = new Payload(); val view = borrow! payload; let n = 0; {loop_src} return view.value; }}");
        let err=compile(&src).expect_err("implicit cooperation must reject live lexical loan");
        assert_eq!(err.code,"E_LOAN_SUSPEND","{loop_src}: {err:?}");
        // Ordinary functions do not get an implicit task yield.
        let sync=src.replace("pub susp fnc","pub fnc");
        assert!(compile(&sync).is_ok(),"ordinary loop with same lexical loan");
    }
    let closed=format!("{prefix} pub susp fnc main(): int {{ val payload = new Payload(); let n = 0; block {{ val view = borrow! payload; n = view.value; }} while n < 10000 do n = n + 1; done return n; }}");
    assert_eq!(run(&closed),r#"{"value":"10000","stdout":"","now":0}"#);
    let local=format!("{prefix} pub susp fnc main(): int {{ val payload = new Payload(); let n = 0; while n < 10000 do block {{ val view = borrow! payload; n = n + view.value; }} done return n; }}");
    assert_eq!(run(&local),r#"{"value":"10038","stdout":"","now":0}"#);
}


#[test]
fn persistent_scalar_defer_normal_close_and_reuse() {
    let src = r#"pub susp fnc main(): int {
        val captured = 11;
        defer (|int x| -> _ -> { stdio.println(x); })(captured);
        await sleeper(1ms);
        defer (|int x| -> _ -> { stdio.println(x); })(22);
        await sleeper(2ms);
        return 42;
    }"#;
    let wasm=compile(src).expect("persistent scalar cleanup slice");
    assert_eq!(wasm,compile(src).unwrap());
    let driver=r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
let log=[], fail=false;
const x=new WebAssembly.Instance(mod,{atto:{
  print_i64:v=>{if(fail)throw Error('observer failed');log.push(Number(v));},
  print_newline:()=>{}
}}).exports;
const ptr=h=>Number(h&0xffffffffn);
const stride=(()=>{const p=new WebAssembly.Instance(mod,{atto:{print_i64:()=>{},
  print_newline:()=>{}}}).exports;p.atto_task_main();
  return Number(p.atto_task_main()&0xffffffffn)-8;})();
const bytes=h=>new Uint8Array(x.memory.buffer,ptr(h),stride).slice();
const scrubbed=h=>assert.ok(bytes(h).slice(40).every(v=>v===0));
const bits=()=>new Uint8Array(x.memory.buffer,0xfc000,16384).reduce((count,b)=>{
  for(let n=b;n;n>>>=1)count+=n&1;return count;
},0);
const never=x.atto_task_main();x.atto_task_close(never);assert.deepEqual(log,[]);scrubbed(never);
const a=x.atto_task_main(),b=x.atto_task_main();
assert.equal(ptr(a),ptr(never));assert.notEqual(a,never);
assert.equal(x.atto_task_resume(a,0n),5);
assert.equal(x.atto_task_resume(b,0n),5);
assert.equal(bits(),2);
const savedB=bytes(b);
x.atto_task_close(a);
assert.deepEqual(log,[11]);scrubbed(a);assert.deepEqual(bytes(b),savedB);
const c=x.atto_task_main();assert.equal(ptr(c),ptr(a));assert.notEqual(c,a);scrubbed(c);
assert.equal(x.atto_task_resume(c,0n),5);
assert.equal(x.atto_task_resume(c,0n),5);
x.atto_task_close(c);assert.deepEqual(log,[11,22,11]);scrubbed(c);
assert.equal(x.atto_task_resume(b,0n),5);
assert.equal(x.atto_task_resume(b,0n),0);
assert.equal(x.atto_task_result(b),42n);
assert.deepEqual(log,[11,22,11,22,11]);
x.atto_task_close(b);scrubbed(b);
assert.deepEqual(log,[11,22,11,22,11]);assert.equal(bits(),2);
const d=x.atto_task_main();
assert.equal(x.atto_task_resume(d,0n),5);
fail=true;
assert.throws(()=>x.atto_task_close(d),/observer failed/);
assert.throws(()=>x.atto_task_close(d),WebAssembly.RuntimeError);
const e=x.atto_task_main();assert.notEqual(ptr(e),ptr(d),'failed cleanup must not recycle running frame');
console.log('PERSISTENT_SCALAR_DEFER_ACTUAL_PASS');
"#;
    let mut child=Command::new("node").args(["-e",driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out=child.wait_with_output().unwrap();
    assert!(out.status.success(),"persistent defer: {}",String::from_utf8_lossy(&out.stderr));
    println!("{}",String::from_utf8_lossy(&out.stdout));
}

#[test]
fn persistent_scalar_defer_profile_denies_unlowered_effects() {
    let cases=[
      "pub susp fnc main(): int { defer { stdio.println(1); }; await sleeper(1ms); return 42; }",
      "pub susp fnc main(): int { defer (|int x| -> _ -> { stdio.println(x + 1); })(1); await sleeper(1ms); return 42; }",
      "pub susp fnc main(): int { defer (|int x| -> _ -> { stdio.println(x); })(1); await sleeper(1ms); return 40 + 2; }",
      "pub susp fnc main(): int { defer (|int x| -> _ -> { stdio.println(x); })(1); recover |err, cursor| -> { return 42; }; await sleeper(1ms); return 42; }",
      "pub susp fnc main(): int { defer (|int x| -> _ -> { stdio.println(x); })(1); await sleeper(60001ms); return 42; }"
    ];
    for src in cases { assert!(compile(src).is_err(),"unexpected admission: {src}"); }
}


#[test]
fn final_task_generation_remains_usable_but_never_reissues() {
    // The only fault injection is a closed frame's generation frontier.
    // Each negative probe uses a fresh instance; a real fatal trap is not
    // a recoverable scheduling event. The last two handles are minted by
    // RT_NEW itself, not synthesized by the host.
    let wasm = compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }")
        .expect("compile task for final-generation lifecycle");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
const ptr = h => Number(h & 0xffffffffn);
const generation = h => BigInt.asUintN(64, h) >> 32n;
const frameBytes = (() => {
  const p = new WebAssembly.Instance(mod, {}).exports;
  p.atto_task_main();
  return Number(p.atto_task_main() & 0xffffffffn) - 8;
})();
const snapshot = x => new Uint8Array(x.memory.buffer).slice();
function prepare() {
  const x = new WebAssembly.Instance(mod, {}).exports;
  const sibling = x.atto_task_main(), seed = x.atto_task_main();
  assert.notEqual(ptr(sibling), ptr(seed));
  x.atto_task_close(sibling);
  x.atto_task_close(seed);
  new DataView(x.memory.buffer).setUint32(ptr(seed)+12, 0xfffffffd, true);
  const previous = x.atto_task_main();
  assert.equal(ptr(previous), ptr(seed));
  assert.equal(generation(previous), 0xfffffffen);
  x.atto_task_close(previous);
  const last = x.atto_task_main();
  assert.equal(ptr(last), ptr(previous));
  assert.equal(generation(last), 0xffffffffn);
  assert.notEqual(last, previous);
  assert.equal(x.panic_code.value, 0);
  return {x, previous, last, sibling};
}
function complete(x, h) {
  assert.equal(x.atto_task_resume(h, 0n), 5);
  assert.equal(x.atto_task_request(h), 1n);
  assert.equal(x.atto_task_resume(h, 0n), 0);
  assert.equal(x.atto_task_result(h), 42n);
}
function denied(x, operation, label) {
  const before = snapshot(x);
  assert.throws(operation, WebAssembly.RuntimeError, label);
  assert.equal(x.panic_code.value, 7, label);
  assert.deepEqual(snapshot(x), before, label + ': mutated frame memory');
}
for (const op of ['resume','request','result','close']) {
  const {x, previous, last} = prepare();
  if (op === 'result') complete(x, last);
  else if (op === 'request') assert.equal(x.atto_task_resume(last, 0n), 5);
  denied(x, () => op === 'resume'
    ? x.atto_task_resume(previous, 0n) : x['atto_task_'+op](previous),
    'previous generation '+op);
}
for (const op of ['resume','request','result','close']) {
  const {x, last} = prepare();
  complete(x, last);
  x.atto_task_close(last);
  denied(x, () => op === 'resume'
    ? x.atto_task_resume(last, 0n) : x['atto_task_'+op](last),
    'closed final generation '+op);
}
{
  const {x, last, sibling} = prepare();
  const beforeSibling = new Uint8Array(x.memory.buffer, ptr(sibling), frameBytes).slice();
  complete(x, last);
  x.atto_task_close(last);
  const bytes = new Uint8Array(x.memory.buffer, ptr(last), frameBytes);
  assert(bytes.slice(16,32).every(v => v === 0));
  assert(bytes.slice(40).every(v => v === 0));
  assert.deepEqual(new Uint8Array(x.memory.buffer, ptr(sibling), frameBytes), beforeSibling);
  assert.equal(x.panic_code.value, 0);
  denied(x, () => x.atto_task_main(), 'exhausted closed head');
}
console.log('FINAL_TASK_GENERATION_PASS stale_denials=4 closed_denials=4 exhaustion_denials=1');
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for emitted Wasm generation test");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "final generation regression: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(),
        "FINAL_TASK_GENERATION_PASS stale_denials=4 closed_denials=4 exhaustion_denials=1");
}

#[test]
fn task_frame_class_size_is_exactly_header_plus_visible_slots() {
    // main has no parameters, so its class is exactly 40 + 8 * declared locals.
    // k = 0 is the minimum admitted class: a 40-byte header-only frame.
    for (locals, bytes, result) in [(0usize, 40usize, 42), (1, 48, 1), (4, 72, 4)] {
        let mut body = String::new();
        for i in 0..locals {
            body.push_str(&format!("  let v{i} = {};\n", i + 1));
        }
        body.push_str("  await sleeper(1ms);\n");
        body.push_str(&format!("  return {result};\n"));
        let src = format!("pub susp fnc main(): int {{\n{body}}}");
        let wasm = compile(&src).expect("admitted compact task class");
        assert_eq!(wasm, compile(&src).unwrap(), "deterministic output");
        let got = run(&src);
        assert_eq!(got, format!(r#"{{"value":"{result}","stdout":"","now":1}}"#));
        let driver = format!(r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
const p=new WebAssembly.Instance(mod,{{}}).exports;
const ptr=h=>Number(h&0xffffffffn);
const first=ptr(p.atto_task_main()), second=ptr(p.atto_task_main());
assert.equal(first,8);
assert.equal(second-first,{bytes});
console.log('TASK_CLASS_SIZE_PASS {bytes}');
"#);
        let mut child = Command::new("node").args(["-e", &driver])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("Node required for compact task class test");
        child.stdin.take().unwrap().write_all(&wasm).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "task class size k={locals}: {}",
            String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(),
            format!("TASK_CLASS_SIZE_PASS {bytes}"));
    }
}

#[test]
fn task_frame_classes_allocate_and_recycle_independently() {
    // root: 6 locals -> 88 B; zero: no slots -> 40 B; work: 3 slots -> 64 B;
    // wide: 7 slots -> 96 B. Bump order is root @8, zero @96, work @136,
    // wide @200. A second zero call must recycle 96 from the 40-byte free
    // list (never the freed work frame), a second work call must recycle 136
    // from the 64-byte list, and a later root must recycle 8.
    let source = r#"susp fnc zero(): int {
  return 11;
}

susp fnc work(int a, int b): int {
  let c = a + b;
  await sleeper(1ms);
  return c;
}

susp fnc wide(int a, int b, int c, int d, int e, int f): int {
  let g = a;
  await sleeper(1ms);
  return g;
}

pub susp fnc main(): int {
  let n = 1;
  let x = await zero();
  let y = await work(n, 2);
  let z = await zero();
  let w = await wide(n, 2, 3, 4, 5, 6);
  let v = await work(n, 2);
  return x + y + z + w + v;
}"#;
    let wasm = compile(source).expect("mixed task frame classes");
    assert_eq!(wasm, compile(source).unwrap(), "deterministic output");
    let driver = r#"
const assert=require('node:assert/strict');
const mod=new WebAssembly.Module(require('node:fs').readFileSync(0));
const ptr=h=>Number(h&0xffffffffn);
const inst=()=>new WebAssembly.Instance(mod,{}).exports;
const probe=inst();
const p0=ptr(probe.atto_task_main()), p1=ptr(probe.atto_task_main());
const rootStride=p1-p0;
assert.equal(rootStride,88,'root class size');
const x=inst();
const root=x.atto_task_main();
assert.equal(ptr(root),8);
assert.equal(x.atto_task_resume(root,0n),1);
const zero1=x.atto_task_request(root);
assert.equal(ptr(zero1),8+rootStride,'first 40-byte class after the root');
assert.equal(x.atto_task_resume(zero1,0n),0);
assert.equal(x.atto_task_result(zero1),11n);
x.atto_task_close(zero1);
assert.equal(x.atto_task_resume(root,11n),1);
const work1=x.atto_task_request(root);
assert.equal(ptr(work1)-ptr(zero1),40,'zero class size');
assert.equal(x.atto_task_resume(work1,0n),5);
assert.equal(x.atto_task_request(work1),1n);
assert.equal(x.atto_task_resume(work1,0n),0);
assert.equal(x.atto_task_result(work1),3n);
x.atto_task_close(work1);
assert.equal(x.atto_task_resume(root,3n),1);
const zero2=x.atto_task_request(root);
assert.equal(ptr(zero2),ptr(zero1),'zero class recycles its own frame');
assert.notEqual(ptr(zero2),ptr(work1),'must not recycle the larger work frame');
assert.equal(x.atto_task_resume(zero2,0n),0);
assert.equal(x.atto_task_result(zero2),11n);
x.atto_task_close(zero2);
assert.equal(x.atto_task_resume(root,11n),1);
const wide=x.atto_task_request(root);
assert.equal(ptr(wide)-ptr(work1),64,'3-slot class size');
assert.equal(x.atto_task_resume(wide,0n),5);
assert.equal(x.atto_task_request(wide),1n);
assert.equal(x.atto_task_resume(wide,0n),0);
assert.equal(x.atto_task_result(wide),1n);
x.atto_task_close(wide);
assert.equal(x.atto_task_resume(root,1n),1);
const work2=x.atto_task_request(root);
assert.equal(ptr(work2),ptr(work1),'work class recycles its own frame');
assert.equal(x.atto_task_resume(work2,0n),5);
assert.equal(x.atto_task_request(work2),1n);
assert.equal(x.atto_task_resume(work2,0n),0);
assert.equal(x.atto_task_result(work2),3n);
x.atto_task_close(work2);
assert.equal(x.atto_task_resume(root,3n),0);
assert.equal(x.atto_task_result(root),29n);
x.atto_task_close(root);
const root2=x.atto_task_main();
assert.equal(ptr(root2),ptr(root),'root class recycles the root frame');
assert.notEqual(root2,root,'generation advanced');
assert.equal(x.panic_code.value,0);
console.log('TASK_CLASS_ISOLATION_PASS 88 40 64 96');
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for task frame class isolation test");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "task class isolation: {}",
        String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(),
        "TASK_CLASS_ISOLATION_PASS 88 40 64 96");
}
