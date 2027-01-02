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
    let wasm = compile("pub susp fnc main(): int { let int n = 40; await sleeper(1ms); set n <- 41; await sleeper(2ms); return n + 1; }").expect("compile pending scalar task");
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
                set n <- n + 1;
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
        "while n < 10000 do set n <- n + 1; done",
        "loop { set n <- n + 1; if n eq 10000 then break; fi }",
        "for (let i = 0; i < 10000; i++) { set n <- n + 1; }",
    ] {
        let src=format!("{prefix} pub susp fnc main(): int {{ val payload = new Payload(); val view = borrow! payload; let n = 0; {loop_src} return view.value; }}");
        let err=compile(&src).expect_err("implicit cooperation must reject live lexical loan");
        assert_eq!(err.code,"E_LOAN_SUSPEND","{loop_src}: {err:?}");
        // Ordinary functions do not get an implicit task yield.
        let sync=src.replace("pub susp fnc","pub fnc");
        assert!(compile(&sync).is_ok(),"ordinary loop with same lexical loan");
    }
    let closed=format!("{prefix} pub susp fnc main(): int {{ val payload = new Payload(); let n = 0; block {{ val view = borrow! payload; set n <- view.value; }} while n < 10000 do set n <- n + 1; done return n; }}");
    assert_eq!(run(&closed),r#"{"value":"10000","stdout":"","now":0}"#);
    let local=format!("{prefix} pub susp fnc main(): int {{ val payload = new Payload(); let n = 0; while n < 10000 do block {{ val view = borrow! payload; set n <- n + view.value; }} done return n; }}");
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
fn checked_wake_epoch_rejects_replay_without_consuming_authority() {
    let source = "pub susp fnc main(): int { await sleeper(1ms); await sleeper(2ms); return 42; }";
    let wasm = atto_compiler::compile_checked_task_wakes(source).expect("compile checked wake profile");
    assert_eq!(wasm, atto_compiler::compile_checked_task_wakes(source).unwrap());
    assert!(atto_compiler::compile_checked_task_wakes("pub fnc main(): int { return 42; }").is_err());
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
assert.deepEqual(new Uint8Array(WebAssembly.Module.customSections(mod,'atto.task.checked_wake.v1')[0]),new Uint8Array([1]));
const x = new WebAssembly.Instance(mod, {}).exports, h = x.atto_task_main();
assert.equal(x.atto_task_resume, undefined);
assert.equal(x.atto_task_wake_epoch(h), 0);
assert.equal(x.atto_task_resume_checked(h,0n,0),5);
assert.equal(x.atto_task_request(h),1n);
assert.equal(x.atto_task_wake_epoch(h),1);
for(const ticket of [0,2,-1,2147483647]){
  assert.throws(()=>x.atto_task_resume_checked(h,0n,ticket),WebAssembly.RuntimeError);
  assert.equal(x.atto_task_wake_epoch(h),1);
  assert.equal(x.atto_task_request(h),1n);
}
assert.equal(x.atto_task_resume_checked(h,0n,1),5);
assert.equal(x.atto_task_wake_epoch(h),2);
assert.equal(x.atto_task_request(h),2n);
assert.equal(x.atto_task_resume_checked(h,0n,2),0);
assert.equal(x.atto_task_result(h),42n);
assert.throws(()=>x.atto_task_resume_checked(h,0n,3),WebAssembly.RuntimeError);
x.atto_task_close(h);
const next=x.atto_task_main();
assert.equal(next & 0xffffffffn,h & 0xffffffffn);
assert.notEqual(next,h);
assert.equal(x.atto_task_wake_epoch(next),0);
assert.throws(()=>x.atto_task_resume_checked(h,0n,0),WebAssembly.RuntimeError);
assert.equal(x.atto_task_resume_checked(next,0n,0),5);
x.atto_task_close(next);
"#;
    let mut child = Command::new("node").args(["-e",driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for checked wake guest");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output=child.wait_with_output().unwrap();
    assert!(output.status.success(), "checked wake guest: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn exhausted_generation_cannot_silently_unlink_closed_frame() {
    let wasm=compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }").unwrap();
    let driver=r#"
const assert=require('node:assert/strict');
const x=new WebAssembly.Instance(new WebAssembly.Module(require('node:fs').readFileSync(0)),{}).exports;
const h=x.atto_task_main();
x.atto_task_close(h);
// Trusted-host fault injection to reach the generation boundary without billions of cycles.
const ptr=Number(h & 0xffffffffn);
new DataView(x.memory.buffer).setUint32(ptr+12,0xffffffff,true);
for(let i=0;i<2;i++) assert.throws(()=>x.atto_task_main(),WebAssembly.RuntimeError);
assert.equal(x.panic_code.value,7);
"#;
    let mut child=Command::new("node").args(["-e",driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for generation boundary guest");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output=child.wait_with_output().unwrap();
    assert!(output.status.success(),"generation boundary guest: {}",String::from_utf8_lossy(&output.stderr));
}

#[test]
fn trapping_child_argument_never_admits_an_unpublished_frame() {
    let source = "fnc bad(int z): int { return Integer.rem(1,z); } susp fnc child(int n): int { await sleeper(1ms); return n; } pub susp fnc main(): int { return await child(bad(0)); }";
    let wasm=compile(source).expect("compile actual child argument");
    let driver=r#"
const a=require('node:assert/strict');
const x=new WebAssembly.Instance(new WebAssembly.Module(require('node:fs').readFileSync(0)),{}).exports;
const h=x.atto_task_main();
a.throws(()=>x.atto_task_resume(h,0n),WebAssembly.RuntimeError);
const next=x.atto_task_main(), after=x.atto_task_main();
const at=h=>Number(h & 0xffffffffn);
// Only root h occupied a frame: argument failure must not allocate a child.
a.equal(at(next)-at(h),at(after)-at(next));
"#;
    let mut c=Command::new("node").args(["-e",driver]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(&wasm).unwrap();
    let o=c.wait_with_output().unwrap();
    assert!(o.status.success(),"{}",String::from_utf8_lossy(&o.stderr));
}

#[test]
fn child_argument_values_preserve_scalar_bits_and_order() {
    let source = r#"fnc mark(int n): int { stdio.println(n); return n; }
      susp fnc child(int a, bool yes, float f, int b): int {
        await sleeper(1ms);
        if yes && f eq 1.5 then return a+b; fi return 0;
      }
      pub susp fnc main(): int { return await child(mark(40),true,1.5,mark(2)); }"#;
    let got=run(source);
    assert_eq!(got,r#"{"value":"42","stdout":"40\n2\n","now":1}"#);
}


#[test]
fn ready_default_select_value_and_discard_execute_as_scalar() {
    for source in [
        "pub susp fnc main(): int { val v: int = await select<int> { default: -> 7 }; return v + 35; }",
        "pub susp fnc main(): int { await select<int> { default: -> 7 }; return 42; }",
        "pub susp fnc main(): int { return (await select<int> { default: -> 7 }) + 35; }",
    ] {
        assert_eq!(run(source), r#"{"value":"42","stdout":"","now":0}"#, "{source}");
    }
    let a=compile("pub susp fnc main(): int { return await select<int> { default: -> 42 }; }").unwrap();
    let b=compile("pub susp fnc main(): int { return 42; }").unwrap();
    assert_eq!(a,b,"closed immediate scalar await must not introduce a Future or result slot");
}

#[test]
fn ready_default_select_fails_closed_for_unlowered_modes() {
    for source in [
        "pub fnc main(): int { return await select<int> { default: -> 42 }; }",
        "pub susp fnc main(): int { return await select<int> { default: -> true }; }",
        "pub susp fnc main(): int { await select<int> { default: -> true }; return 42; }",
        "pub susp fnc main(): int { return await select<int> { default: -> 1 default: -> 42 }; }",
        "pub susp fnc main(): int { return await select<int> { when readch ch: int n -> n }; }",
        "pub susp fnc main(): int { val x = 42; return await select<int> { default: -> x }; }",
        "pub susp fnc main(): int { await select<bool> { default: -> 42 }; return 0; }",
        "pub susp fnc main(): int { select<int> { default: -> 42 }; return 0; }",
        "pub susp fnc main(): int { return nb select<int> { default: -> 42 }; }",
    ] { assert!(compile(source).is_err(), "unsupported select emitted guest: {source}"); }
}


#[test]
fn ready_default_select_closed_scalar_expressions_and_types() {
    for source in [
        "pub susp fnc main(): int { return await select<int> { default: -> 40 + 2 }; }",
        "pub susp fnc main(): int { return await select<int> { default: -> -(-42) }; }",
        "pub susp fnc main(): int { val b: bool = await select<bool> { default: -> 21 + 21 eq 42 }; if b then return 42; fi return 0; }",
        "pub susp fnc main(): int { await select<bool> { default: -> true }; return 42; }",
        "pub susp fnc main(): int { await select<int> { default: -> 6 * 7 }; return 42; }",
    ] { assert_eq!(run(source), r#"{"value":"42","stdout":"","now":0}"#, "{source}"); }
    for source in [
        "pub susp fnc main(): int { await select<int> { default: -> true eq false }; return 42; }",
        "pub susp fnc main(): int { await select<bool> { default: -> 40+2 }; return 42; }",
        "pub susp fnc main(): int { await select<int> { default: -> 1 + true }; return 42; }",
        "fnc mark(): int { return 42; } pub susp fnc main(): int { return await select<int> { default: -> mark() }; }",
        "pub susp fnc main(): int { return await select<int> { default: -> await 42 }; }",
    ] { assert!(compile(source).is_err(), "{source}"); }
}

#[test]
fn ready_default_select_discard_preserves_checked_trap() {
    let source="pub susp fnc main(): int { await select<int> { default: -> Integer.div_trunc(1, 0) }; return 42; }";
    let reference="pub susp fnc main(): int { Integer.div_trunc(1, 0); return 42; }";
    // A static rejection of the invalid scalar is also acceptable, but a
    // successful compilation may never erase the observable trap.
    assert!(compile(reference).is_ok());
    match compile(source) {
        Err(e) => assert_eq!(e.code,"E_UNSUPPORTED","{e}"),
        Ok(wasm) => {
            let mut child=Command::new("node").args(["-e",DRIVER]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(&wasm).unwrap();
            let output=child.wait_with_output().unwrap();
            assert!(!output.status.success(),"discard erased a trapping operation");
            assert!(String::from_utf8_lossy(&output.stderr).contains("RuntimeError"),"{}",String::from_utf8_lossy(&output.stderr));
        }
    }
}


#[test]
fn ready_void_select_executes_ordered_effects_without_result_carrier() {
    let sources=[
        "pub susp fnc main(): int { await select<void> { default: -> {} }; return 42; }",
        "pub susp fnc main(): int { await select<void> { default: -> { 6 * 7; } }; return 42; }",
    ];
    for source in sources {
        assert_eq!(run(source),r#"{"value":"42","stdout":"","now":0}"#);
    }
    let source="pub susp fnc main(): int { stdio.println(1); await select<void> { default: -> { stdio.println(40+2); stdio.println(7); } }; stdio.println(99); return 42; }";
    assert_eq!(run(source),r#"{"value":"42","stdout":"1\n42\n7\n99\n","now":0}"#);
    let a=compile("pub susp fnc main(): int { await select<void> { default: -> {} }; return 42; }").unwrap();
    let b=compile("pub susp fnc main(): int { return 42; }").unwrap();
    assert_eq!(a,b,"empty closed completion requires neither a task nor result carrier");
}

#[test]
fn ready_void_select_rejects_unlowered_control_capture_and_events() {
    for source in [
        "pub fnc main(): int { await select<void> { default: -> {} }; return 42; }",
        "pub susp fnc main(): int { await select<void> { default: -> { return 7; } }; return 42; }",
        "pub susp fnc main(): int { loop { await select<void> { default: -> { break; } }; } return 42; }",
        "pub susp fnc main(): int { await select<void> { default: -> { await sleeper(1ms); } }; return 42; }",
        "pub susp fnc main(): int { val x = 42; await select<void> { default: -> { stdio.println(x); } }; return 42; }",
        "pub susp fnc main(): int { await select<void> { default: -> {} default: -> {} }; return 42; }",
        "pub susp fnc main(): int { val v = await select<void> { default: -> {} }; return 42; }",
        "pub susp fnc main(): int { select<void> { default: -> {} }; return 42; }",
    ] { assert!(compile(source).is_err(),"unsupported void select emitted guest: {source}"); }
}


#[test]
fn ready_select_delimiters_produce_identical_guests() {
    for (braces,words) in [
        ("pub susp fnc main(): int { return await select<int> { default: -> 40+2 }; }",
         "pub susp fnc main(): int { return await select<int> over default: -> 40+2 end; }"),
        ("pub susp fnc main(): int { await select<bool> { default: -> true }; return 42; }",
         "pub susp fnc main(): int { await select<bool> over default: -> true end; return 42; }"),
        ("pub susp fnc main(): int { await select<void> { default: -> { stdio.println(42); } }; return 42; }",
         "pub susp fnc main(): int { await select<void> over default: -> { stdio.println(42); } end; return 42; }"),
    ] {
        assert_eq!(compile(braces).unwrap(),compile(words).unwrap(),"{words}");
        assert_eq!(run(braces),run(words));
    }
    for source in [
        "pub susp fnc main(): int { return await select<int> over default: -> 42 };",
        "pub susp fnc main(): int { return await select<int> { default: -> 42 end; }",
        "pub susp fnc main(): int { await select<void> over default: -> {} }; return 42; }",
        "pub susp fnc main(): int { return await select<int> over default: -> 1 default: -> 42 end; }",
        "pub susp fnc main(): int { select<int> over default: -> 42 end; return 42; }",
    ] { assert!(compile(source).is_err(),"{source}"); }
}


#[test]
fn ready_select_nested_effect_cannot_disappear_into_closed_literal() {
    for source in [
        "pub susp fnc main(): int { return await select<int> { default: -> await select<int> { default: -> 42 } }; }",
        "pub susp fnc main(): int { return await select<int> over default: -> (await select<int> over default: -> 40 end) + 2 end; }",
        "pub susp fnc main(): int { await select<void> { default: -> { stdio.println(await select<int> { default: -> 42 }); } }; return 42; }",
        "pub susp fnc main(): int { await select<void> over default: -> { await select<int> over default: -> 42 end; } end; return 42; }",
    ] {
        assert!(compile(source).is_err(),"nested effect bypass: {source}");
    }
    let control="pub susp fnc main(): int { await select<void> { default: -> { stdio.println(\"await select task\"); } }; return 42; }";
    assert_eq!(run(control),r#"{"value":"42","stdout":"await select task\n","now":0}"#);
}
#[test]
fn plain_scalar_task_loop_cooperates_on_existing_fuel_boundaries() {
    let src = "pub susp fnc main(): int { let n=0; while n < 10000 do set n <- n+1; done return n; }";
    let (wasm, bounds) = atto_compiler::compile_with_task_turn_bound(src)
        .expect("bounded scalar loop");
    assert_eq!(wasm, compile(src).unwrap());
    assert_eq!(bounds.len(), 1);
    let driver = r#"
const assert = require('node:assert/strict');
const moduleBytes = require('node:fs').readFileSync(0);
const mod = new WebAssembly.Module(moduleBytes);
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const x = new WebAssembly.Instance(mod, {}).exports;
const h = x.atto_task_main();
assert.deepEqual(Array.from({length:3}, () => x.atto_task_resume(h, 0n)), [6,6,0]);
assert.equal(x.atto_task_result(h), 10000n);
assert.equal(x.panic_code.value, 0);
x.atto_task_close(h);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for real loop cooperation test");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "loop cooperation guest: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn an_ordinary_function_starts_a_task_and_returns_its_future() {
    let start = "fnc start(int n): Future<int> { return task { return n * 2; }; }
        fnc twice(int n): Future<int> { return task { await sleeper(5ms); return await start(n); }; }\n";
    for (body, want) in [
        ("val int n = await start(21); return n;", "42"),
        ("return await start(21);", "42"),
        ("val Future<int> f = start(20); return 2 + await f;", "42"),
        // Both start before either is awaited, in any order.
        ("val a = start(20); val b = start(1); val y = await b; return y + await a;", "42"),
        ("return await start(20) + await start(1);", "42"),
        ("return await start(await start(10) + 1);", "42"),
        ("let int sum = 0; for (let int i = 0; i < 7; set i <- i + 1) { val f = start(i); set sum <- sum + await f; } return sum;", "42"),
        ("val t = task { return await start(21); }; return await t;", "42"),
        ("val f = start(1); return 42;", "42"),
        // The body of a task may wait, also inside an ordinary function.
        ("return await twice(21);", "42"),
    ] {
        let out = run(&format!("{start}pub susp fnc main(): int {{ {body} }}"));
        assert!(out.contains(&format!("\"value\":\"{want}\"")), "{body}: {out}");
    }
}

#[test]
fn a_task_starter_runs_to_its_return_before_any_task() {
    // Through a second ordinary function, with the Future held in a local.
    let out = run(r#"
fnc start(int n): Future<int> {
  stdio.println("a"); val f = task { stdio.println("task"); return n; }; stdio.println("b"); return f;
}
fnc outer(int n): Future<int> { stdio.println("<"); val f = start(n + 1); stdio.println(">"); return f; }
fnc fire(): void { do task { stdio.println("detached"); }; stdio.println("fired"); }
pub susp fnc main(): int { fire(); val f = outer(41); stdio.println("main"); return await f; }
"#);
    assert_eq!(out, r#"{"value":"42","stdout":"fired\n<\na\nb\n>\nmain\ndetached\ntask\n","now":0}"#);
}

#[test]
fn a_task_starter_keeps_ordinary_control_flow_and_scalar_results() {
    for (source, want) in [
        ("fnc pick(bool b): Future<int> { if b { return task { return 42; }; } return task { return 1; }; }
          pub susp fnc main(): int { return await pick(true); }", "42"),
        ("fnc pick(bool b): Future<int> { val f = task { return 42; }; if b { return f; } return f; }
          pub susp fnc main(): int { return await pick(false); }", "42"),
        ("fnc count(int n): int { do task { stdio.println(n); }; return n + 1; }
          pub susp fnc main(): int { return count(40) + 1; }", "42"),
        ("fnc ok(): bool { do task { stdio.println(1); }; return true; }
          pub susp fnc main(): int { if ok() { return 42; } return 0; }", "42"),
        ("fnc down(int n): Future<int> { if n == 0 { return task { return 42; }; } return down(n - 1); }
          pub susp fnc main(): int { return await down(5); }", "42"),
    ] {
        let out = run(source);
        assert!(out.contains(&format!("\"value\":\"{want}\"")), "{source}: {out}");
    }
}

#[test]
fn every_admitted_call_form_of_a_task_starter_waits_for_its_result() {
    let fire = "fnc fire(int n): int { do task { stdio.println(n); }; return n; }
        fnc start(int n): Future<int> { return task { return n; }; }
        fnc other(int x): int { return x + 41; }
        fnc hidden(fnc(int) => int fire): int { return fire(1); }\n";
    for (body, out) in [
        ("return fire::call(42);", "42\\n"),
        ("return 42 |> fire;", "42\\n"),
        ("let int s = 1; s += fire(41); return s;", "41\\n"),
        ("let int i = 0; while fire(i) < 2 do set i <- i + 1; done return i + 40;", "0\\n1\\n2\\n"),
        ("val f = start(42); return fire(await f);", "42\\n"),
        // The value is printed before the detached task runs.
        ("stdio.println(fire(7) + 1); return 42;", "8\\n7\\n"),
        // A parameter hides the function of the same name.
        ("return hidden(other);", ""),
    ] {
        let got = run(&format!("{fire}pub susp fnc main(): int {{ {body} }}"));
        assert_eq!(got, format!(r#"{{"value":"42","stdout":"{out}","now":0}}"#), "{body}");
    }
}

#[test]
fn a_task_starter_may_not_wait_and_hidden_waits_are_refused() {
    let start = "fnc start(int n): Future<int> { return task { return n; }; }\n";
    let fire = "fnc fire(int n): int { do task { stdio.println(n); }; return n; }\nfnc side(): int { stdio.println(0); return 1; }\n";
    let susp = "susp fnc ready(): int { return 41; }\n";
    let mut wrong = Vec::new();
    for (code, source) in [
        // An ordinary function still cannot wait.
        ("E_SUSPEND", format!("{start}fnc bad(): int {{ return await start(1); }} pub susp fnc main(): int {{ return bad(); }}")),
        ("E_SUSPEND", format!("{susp}fnc bad(): Future<int> {{ val n = ready(); return task {{ return n; }}; }} pub susp fnc main(): int {{ return await bad(); }}")),
        ("E_SUSPEND", format!("{susp}fnc bad(): Future<int> {{ val n = await ready(); return task {{ return n; }}; }} pub susp fnc main(): int {{ return await bad(); }}")),
        // The task ABI needs a susp main.
        ("E_SUSPEND", format!("{fire}{susp}pub fnc main(): int {{ return fire(1); }}")),
        ("E_SUSPEND", format!("{fire}{susp}pub fnc main(): int {{ do task {{ stdio.println(1); }}; return 1; }}")),
        // Callers that cannot be resumed.
        ("E_SUSPEND", format!("{fire}define class C as\n  pub mtd go(): int {{ return fire(1); }}\nend\npub susp fnc main(): int {{ val c = new C(); return c.go(); }}")),
        ("E_UNSUPPORTED", format!("{fire}pub susp fnc main(): int {{ try {{ val n = fire(1); }} catch (Error e) {{ return 1; }} return 0; }}")),
        ("E_UNSUPPORTED", format!("{fire}pub susp fnc main(): int {{ val r = trap fire(1); return 0; }}")),
        ("E_UNSUPPORTED", format!("{fire}pub susp fnc main(): int {{ val r = trap! fire(1); return 0; }}")),
        ("E_UNSUPPORTED", format!("{fire}fnc use(fnc(int) => int f): int {{ return f(1); }} pub susp fnc main(): int {{ return use(fire); }}").replace("use(", "apply(")),
        // Waiting early would change what runs, or in which order.
        ("E_UNSUPPORTED", format!("{fire}pub susp fnc main(): int {{ return side() + fire(1); }}")),
        ("E_UNSUPPORTED", format!("{fire}pub susp fnc main(): int {{ val b = false; return b ? fire(1) : 0; }}")),
        ("E_UNSUPPORTED", format!("{fire}pub susp fnc main(): int {{ val b = false; if b && fire(1) == 1 {{ return 1; }} return 0; }}")),
        // A Future is used once, and a susp callable still yields a plain value.
        ("E_MOVED", format!("{start}pub susp fnc main(): int {{ val f = start(1); val a = await f; return a + await f; }}")),
        ("E_TYPE", format!("{start}pub susp fnc main(): int {{ val int n = start(1); return n; }}")),
        ("E_UNSUPPORTED", "susp fnc later(): Future<int> { return task { return 1; }; } pub susp fnc main(): int { return 0; }".into()),
    ] {
        match compile(&source) {
            Ok(_) => wrong.push(format!("accepted: {source}")),
            Err(d) if d.code != code => wrong.push(format!("{d} instead of {code}: {source}")),
            Err(_) => {}
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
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

/// An await is hoisted in front of its statement, so a trap around it would
/// not catch the error and the guest would die with an uncaught exception.
#[test]
fn a_trap_around_an_await_is_refused_instead_of_losing_the_error() {
    let fns = "fnc plain(int n): int { if n > 0 { throw new Error(\"x\"); } return 1; }
        susp fnc bad(int n): int { if n > 0 { throw new Error(\"x\"); } return 1; }\n";
    let mut wrong = Vec::new();
    for body in [
        "val r = trap! await bad(1); return r.is_err() ? 42 : 0;",
        "val r = trap await bad(1); return r.is_err() ? 42 : 0;",
        "val r = trap! (await bad(1)); return r.is_err() ? 42 : 0;",
        "val r = trap! (1 + await bad(1)); return r.is_err() ? 42 : 0;",
        "val r = trap! plain(await bad(1)); return r.is_err() ? 42 : 0;",
        "val r = trap! await plain(1); return r.is_err() ? 42 : 0;",
        "val r = trap! (plain(1) |> await); return r.is_err() ? 42 : 0;",
        "val r = trap! await task { return plain(1); }; return r.is_err() ? 42 : 0;",
        "val f = task { return plain(1); }; val r = trap! await f; return r.is_err() ? 42 : 0;",
        "if (trap! await bad(1)).is_err() { return 42; } return 0;",
        "val t = task { val r = trap! await bad(1); return r.is_err() ? 42 : 0; }; return await t;",
        "val g = susp |int n|: int -> { val r = trap! await bad(n); return r.is_err() ? 42 : 0; }; return await g(1);",
    ] {
        match compile(&format!("{fns}pub susp fnc main(): int {{ {body} }}")) {
            Ok(_) => wrong.push(format!("accepted: {body}")),
            Err(d) if d.code == "E_UNSUPPORTED" && d.message.contains("trap cannot catch") => {}
            Err(d) => wrong.push(format!("{d}: {body}")),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // What the message suggests: trap inside the awaited function, or wait first.
    for main in [
        "susp fnc safe(int n): int { await sleeper(1ms); val r = trap! plain(n); return r.is_err() ? 42 : 0; }
         pub susp fnc main(): int { return await safe(1); }",
        "pub susp fnc main(): int { val n = await bad(0); val r = trap! plain(n); return r.is_err() ? 42 : 0; }",
    ] {
        let out = run(&format!("{fns}{main}"));
        assert!(out.contains(r#""value":"42""#), "{main}: {out}");
    }
}
