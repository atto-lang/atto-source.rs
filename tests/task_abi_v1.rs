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
  const p = Math.min(low(first), low(second)) + 40; // interior with room before memory end
  // Populate only ordinary frame payload slots, never allocation metadata.
  // A matching header in payload bytes must not make it an allocated frame.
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
fn task_arena_has_fixed_stride_and_bounded_capacity() {
    let wasm = compile("pub susp fnc main(): int { await sleeper(1ms); return 42; }")
        .expect("compile pending task");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
const x = new WebAssembly.Instance(mod, {}).exports;
const low = h => Number(h & 0xffffffffn);
const limit = x.memory.buffer.byteLength, stride = 552;
const count = Math.floor((limit-8)/stride);
const handles = [];
for(let i=0;i<count;i++){
  const h = x.atto_task_main();
  assert.equal(low(h),limit-stride*(i+1));
  handles.push(h);
}
assert.throws(()=>x.atto_task_main(),WebAssembly.RuntimeError);
// Failure must not move the frontier or damage existing frames.
for(const i of [0,Math.floor(count/2),count-1]){
  const h=handles[i];
  assert.equal(x.atto_task_resume(h,0n),5);
  assert.equal(x.atto_task_request(h),1n);
  assert.equal(x.atto_task_resume(h,0n),0);
  assert.equal(x.atto_task_result(h),42n);
  x.atto_task_close(h);
  const next=x.atto_task_main();
  assert.equal(low(next),low(h)); assert.notEqual(next,h);
  assert.equal(x.atto_task_resume(next,0n),5);
}
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for actual Wasm arena capacity regression");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "frame arena capacity regression: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn ready_integer_await_is_a_real_cooperative_turn_and_preserves_value() {
    let src = "pub susp fnc main(): int { val n=40; val a=await n; await 7; return await (a + 2); }";
    let wasm = compile(src).expect("compile ready-int await");
    let driver = r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const x = new WebAssembly.Instance(mod, {}).exports;
const h = x.atto_task_main();
const statuses = [];
for (let i=0;i<4;i++) statuses.push(x.atto_task_resume(h, 0n));
assert.deepEqual(statuses, [6,6,6,0]);
assert.equal(x.atto_task_result(h),42n);
assert.equal(x.panic_code.value,0);
x.atto_task_close(h);
"#;
    let mut child = Command::new("node").args(["-e", driver])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required for real cooperative guest test");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output=child.wait_with_output().unwrap();
    assert!(output.status.success(), "cooperative guest: {}", String::from_utf8_lossy(&output.stderr));
    assert!(compile("pub fnc main(): int { return await 42; }").is_err());
    assert!(compile("pub susp fnc main(): int { await true; return 42; }").is_err());
}

#[test]
fn plain_scalar_task_loop_cooperates_on_existing_fuel_boundaries() {
    let src = "pub susp fnc main(): int { let n=0; while n < 10000 do n=n+1; done return n; }";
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
const next=x.atto_task_main();
// Only root h occupied a slot: argument failure must not allocate a child.
a.equal(Number(h & 0xffffffffn)-Number(next & 0xffffffffn),552);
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
    let source="pub susp fnc main(): int { await select<int> { default: -> 1 / 0 }; return 42; }";
    let reference="pub susp fnc main(): int { 1 / 0; return 42; }";
    // A static rejection of the invalid scalar is also acceptable, but a
    // successful compilation may never erase the observable trap.
    match compile(reference) {
        Err(_) => assert!(compile(source).is_err()),
        Ok(_) => {
            let wasm=compile(source).expect("same checked operation");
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
