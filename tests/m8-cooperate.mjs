// Executes the actual wasm32-built Atto compiler AND its generated M8 guest
// without interpreter shims. Also compares to the native Rust compiler binary.
import assert from 'node:assert/strict';
import {readFileSync, mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {execFileSync} from 'node:child_process';
const path = process.argv[2] || 'target/wasm32-unknown-unknown/release/atto_compiler.wasm';
const compilerBytes = readFileSync(path);
const compilerModule = new WebAssembly.Module(compilerBytes);
assert.deepEqual(WebAssembly.Module.imports(compilerModule), []);
const {exports: comp} = new WebAssembly.Instance(compilerModule);
assert.equal(comp.abi_version(), 2);
const text = new TextEncoder();
const source = readFileSync('tests/fixtures/m8/cooperative_sum.atto', 'utf8');
function compile(input) {
  const src = text.encode(input);
  assert.ok(src.length <= comp.input_capacity());
  new Uint8Array(comp.memory.buffer, comp.input_ptr(), src.length).set(src);
  const rc = comp.compile(src.length);
  if (rc !== 0) {
    assert.equal(comp.result_length(), 0);
    const mem = new Uint8Array(comp.memory.buffer);
    let end = comp.error_ptr();
    while (mem[end]) end++;
    return {err: new TextDecoder().decode(mem.subarray(comp.error_ptr(),end))};
  }
  return {bytes: new Uint8Array(comp.memory.buffer, comp.result_ptr(), comp.result_length()).slice()};
}
const one = compile(source);
assert.ok(one.bytes);
assert.ok(WebAssembly.validate(one.bytes), 'emitted guest not valid Wasm');
assert.deepEqual(compile(source).bytes, one.bytes, 'nondeterministic guest bytes');
if (process.env.ATTOC) {
  const tmp = mkdtempSync(join(tmpdir(), 'm8-'));
  try {
    const src = join(tmp, 'fixture.atto');
    const fs = await import('node:fs');
    fs.writeFileSync(src, source);
    const native = execFileSync(process.env.ATTOC, [src]);
    assert.ok(Buffer.from(one.bytes).equals(native), 'host Rust and wasm32 compiler bytes differ');
  } finally {rmSync(tmp,{recursive:true,force:true});}
}
const wasm = new WebAssembly.Module(one.bytes);
assert.deepEqual(WebAssembly.Module.imports(wasm), []);
assert.deepEqual(WebAssembly.Module.exports(wasm).map(x=>x.name).sort(),
  ['m8_close','m8_fault','m8_index','m8_new','m8_pc','m8_result','m8_resume'].sort());
assert.equal(WebAssembly.Module.customSections(wasm,'atto.m8.cooperate').length, 1);
const {exports: a} = new WebAssembly.Instance(wasm);
const h = a.m8_new(100_000n);
assert.equal(h,1n);
assert.equal(a.m8_pc(h),0);
assert.equal(a.m8_fault(h),0);
assert.throws(()=>a.m8_new(7n),WebAssembly.RuntimeError,'cannot start second in-flight frame');
assert.throws(()=>a.m8_resume(h,0),WebAssembly.RuntimeError);
assert.throws(()=>a.m8_resume(h,65537),WebAssembly.RuntimeError);
assert.throws(()=>a.m8_result(h),WebAssembly.RuntimeError,'result before done');
let yields=0, lastIndex=0n, rc;
do {
  rc=a.m8_resume(h,4);
  assert.ok(rc===0||rc===1);
  const i=a.m8_index(h);
  assert.ok(i>=lastIndex && i-lastIndex<=4n,'duplicated/skipped loop slice');
  lastIndex=i;
  if(rc===1) {yields++;assert.equal(a.m8_pc(h),1);}
} while(rc===1 && yields<100_000);
assert.equal(rc,0);
assert.ok(yields>=24_999,'expected reduction-budget yields');
assert.equal(a.m8_index(h),100_000n);
assert.equal(a.m8_result(h),4_999_950_000n);
assert.equal(a.m8_pc(h),4);
assert.equal(a.m8_fault(h),0);
assert.equal(a.m8_resume(h,1),0,'DONE must be idempotent');
a.m8_close(h);
assert.throws(()=>a.m8_resume(h,1),WebAssembly.RuntimeError);
assert.throws(()=>a.m8_result(h),WebAssembly.RuntimeError);
assert.throws(()=>a.m8_close(h),WebAssembly.RuntimeError);
const newHandle = a.m8_new(10n);
assert.ok(newHandle>h);
assert.throws(()=>a.m8_resume(h,1),WebAssembly.RuntimeError,'stale generation');
assert.equal(a.m8_resume(newHandle,65536),0);
assert.equal(a.m8_result(newHandle),45n);
a.m8_close(newHandle);
console.log('M8_CANONICAL_RUST_WASM_COMPILED_GUEST=PASS');
console.log('M8_WASM_COOPERATIVE_YIELDS='+yields);
console.log('M8_WASM_GENERATION_FENCE=PASS');
console.log('M8_WASM_EXACT_SUM=4999950000');
const b = new WebAssembly.Instance(wasm).exports;
const bh=b.m8_new(5n);
assert.equal(b.m8_resume(bh,1),1);
assert.equal(b.m8_pc(bh),1);
assert.equal(b.m8_resume(bh,65536),0);
assert.equal(b.m8_result(bh),10n);
b.m8_close(bh);
// This admitted profile checks positive overflow BEFORE mutating state.
const overflow = source.replace('let total: int = 0;','let total: int = 9223372036854775807;')
  .replace('let i: int = 0;','let i: int = 1;');
const ov=compile(overflow);
assert.ok(ov.bytes && WebAssembly.validate(ov.bytes));
const o=new WebAssembly.Instance(new WebAssembly.Module(ov.bytes)).exports;
const oh=o.m8_new(3n);
assert.throws(()=>o.m8_resume(oh,1),WebAssembly.RuntimeError,'overflow must trap');
assert.equal(o.m8_fault(oh),1,'arithmetic fault must be durable and inspectable');
assert.throws(()=>o.m8_resume(oh,1),WebAssembly.RuntimeError,'trapped frame must not resume');
assert.throws(()=>o.m8_result(oh),WebAssembly.RuntimeError,'faulted result must not leak');
assert.throws(()=>o.m8_pc(oh),WebAssembly.RuntimeError,'faulted PC must not report suspended');
assert.throws(()=>o.m8_new(0n),WebAssembly.RuntimeError,'faulted actor cannot admit a new frame');
o.m8_close(oh);
assert.throws(()=>o.m8_fault(oh),WebAssembly.RuntimeError,'closed frame must not reveal old fault');
assert.throws(()=>o.m8_resume(oh,1),WebAssembly.RuntimeError,'old fault incarnation cannot resume');
const recovered=o.m8_new(1n); // loop skipped: original source has initial index=1
assert.ok(recovered>oh,'actor incarnation must increase after fault cleanup');
assert.equal(o.m8_fault(recovered),0,'old failure code leaked into new incarnation');
assert.equal(o.m8_resume(recovered,1),0);
assert.equal(o.m8_result(recovered),9223372036854775807n);
o.m8_close(recovered);
console.log('M8_WASM_I64_OVERFLOW_FAILS_CLOSED=PASS');
console.log('M8_WASM_FAULT_INSPECT_CLOSE_REINCARNATE=PASS');
for (const bad of [
  source.replace('rt cooperate;','rt borrow total; rt cooperate;'),
  source.replace('rt cooperate;','critical-write total; rt cooperate;'),
  source.replace('rt cooperate;','await job; rt cooperate;'),
  source.replace('set i <- i + 1;','set i <- i + 2;'),
]) {
  assert.notEqual(bad, source, 'the edit must change the fixture');
  const outcome=compile(bad);
  assert.ok(outcome.err?.includes('E_UNSUPPORTED'), 'unsafe extension compiled');
}
console.log('M8_WASM_UNSUPPORTED_EFFECTS_REJECTED=PASS');
// The maximum legal reduction slice must be honored. Exactly 65,536
// committed iterations must precede the next YIELD, without early replay.
const c=new WebAssembly.Instance(wasm).exports;
const ch=c.m8_new(65537n);
assert.equal(c.m8_resume(ch,65536),1);
assert.equal(c.m8_index(ch),65536n,'maximal legal slice miscounted reductions');
assert.equal(c.m8_pc(ch),1);
assert.equal(c.m8_resume(ch,1),0);
assert.equal(c.m8_index(ch),65537n);
assert.equal(c.m8_result(ch),(65537n*65536n)/2n);
c.m8_close(ch);
// STOP-like host cancellation of a suspended frame must invalidate handle,
// without running any remaining statement.
const cancel=new WebAssembly.Instance(wasm).exports;
const cancelHandle=cancel.m8_new(100000n);
assert.equal(cancel.m8_resume(cancelHandle,1),1);
assert.equal(cancel.m8_index(cancelHandle),1n);
cancel.m8_close(cancelHandle);
assert.throws(()=>cancel.m8_resume(cancelHandle,1),WebAssembly.RuntimeError);
assert.throws(()=>cancel.m8_close(cancelHandle),WebAssembly.RuntimeError);
assert.equal(cancel.m8_fault(cancel.m8_new(0n)),0);
console.log('M8_WASM_MAX_BUDGET_AND_SUSPENDED_CLOSE=PASS');
console.log('M8_SCOPE=ONE_FRAME_PER_WASM_INSTANCE_NOT_FULL_ACTOR_MAILBOX_SELECT_OR_HARD_RT');

// Restricted M8 guest differential: multiple separate Wasm frames, all
// invoked synchronously by the same JS execution thread. This is not an
// implementation of the general Atto actor scheduler or OS-thread count proof.
function runM8Domains(inputs, budget, roundRobin) {
  const domains = inputs.map(n => {
    const guest = new WebAssembly.Instance(wasm).exports;
    return {guest, handle: guest.m8_new(n), n, index: 0n, done: false, turns: 0};
  });
  const order = [];
  function turn(d, id) {
    assert.ok(!d.done);
    const rc = d.guest.m8_resume(d.handle, budget);
    assert.ok(rc === 0 || rc === 1);
    const index = d.guest.m8_index(d.handle);
    assert.ok(index >= d.index && index - d.index <= BigInt(budget));
    if (rc === 1) assert.ok(index > d.index, 'yield without progress');
    d.index = index;
    d.turns++;
    assert.ok(d.turns <= 1024, 'bounded fixture exceeded turn budget');
    order.push(id);
    if (rc === 0) {
      assert.equal(index, d.n);
      assert.equal(d.guest.m8_result(d.handle), d.n * (d.n - 1n) / 2n);
      d.result = d.guest.m8_result(d.handle);
      d.guest.m8_close(d.handle);
      assert.throws(() => d.guest.m8_resume(d.handle, 1), WebAssembly.RuntimeError);
      d.done = true;
    }
  }
  if (roundRobin) {
    while (domains.some(d => !d.done)) {
      domains.forEach((d, id) => { if (!d.done) turn(d, id); });
    }
  } else {
    domains.forEach((d, id) => { while (!d.done) turn(d, id); });
  }
  assert.ok(domains.every(d => d.done));
  return {results: domains.map(d => d.result), order};
}
const inputs = [17n, 23n, 0n, 1n, 65n];
const expectedDomains = [136n, 253n, 0n, 0n, 2080n];
for (const budget of [1, 4, 16, 65536]) {
  const serial = runM8Domains(inputs, budget, false);
  const interleaved = runM8Domains(inputs, budget, true);
  assert.deepEqual(serial.results, expectedDomains);
  assert.deepEqual(interleaved.results, expectedDomains);
  assert.deepEqual(interleaved.order.slice(0, inputs.length), [0, 1, 2, 3, 4]);
  if (budget === 1) assert.notDeepEqual(serial.order, interleaved.order);
}
// Closing one suspended guest must not invalidate another guest's handle.
const cancelled = new WebAssembly.Instance(wasm).exports;
const survivor = new WebAssembly.Instance(wasm).exports;
const xh = cancelled.m8_new(17n);
const yh = survivor.m8_new(23n);
assert.equal(cancelled.m8_resume(xh, 1), 1);
assert.equal(survivor.m8_resume(yh, 1), 1);
cancelled.m8_close(xh);
assert.throws(() => cancelled.m8_resume(xh, 1), WebAssembly.RuntimeError);
assert.equal(survivor.m8_resume(yh, 65536), 0);
assert.equal(survivor.m8_result(yh), 253n);
survivor.m8_close(yh);
const fresh = cancelled.m8_new(3n);
assert.ok(fresh > xh);
assert.throws(() => cancelled.m8_resume(xh, 1), WebAssembly.RuntimeError);
assert.equal(cancelled.m8_resume(fresh, 65536), 0);
assert.equal(cancelled.m8_result(fresh), 3n);
cancelled.m8_close(fresh);
console.log('M8_SINGLE_JS_THREAD_INTERLEAVED_GUESTS=PASS');
console.log('M8_MULTI_INSTANCE_CLOSE_ISOLATION=PASS');
console.log('M8_DIFFERENTIAL_SCOPE=RESTRICTED_GUEST_FRAMES_NOT_GENERAL_SCHEDULER');

// Compare the existing single-thread interleaving with real Node worker
// threads executing the exact same compiler-emitted module.
const {Worker} = await import('node:worker_threads');
async function runParallelM8(budget) {
  const workers = [];
  const tasks = [];
  try {
    for (const [id, n] of inputs.entries()) {
      const worker = new Worker(new URL('./m8-parallel-worker.mjs', import.meta.url),
        {workerData: {module: wasm, n, budget, id}});
      workers.push(worker);
      tasks.push(new Promise((resolve, reject) => {
        let receipt;
        let count = 0;
        const timer = setTimeout(() => reject(new Error('M8 worker timeout')), 15000);
        worker.on('message', value => { count++; receipt = value; });
        worker.once('error', error => { clearTimeout(timer); reject(error); });
        worker.once('exit', code => {
          clearTimeout(timer);
          if (code !== 0 || count !== 1 || !receipt) {
            reject(new Error('M8 worker must exit successfully with one receipt'));
          } else resolve(receipt);
        });
      }));
    }
    const receipts = await Promise.all(tasks);
    assert.equal(new Set(receipts.map(r => r.threadId)).size, inputs.length);
    for (const [id, receipt] of receipts.entries()) {
      assert.equal(receipt.id, id);
      assert.ok(receipt.threadId > 0);
      assert.equal(receipt.index, inputs[id]);
      assert.equal(receipt.closed, true);
      assert.ok(receipt.turns >= 1 && receipt.turns <= 1024);
    }
    return receipts.map(r => r.result);
  } finally {
    await Promise.allSettled(workers.map(w => w.terminate()));
  }
}
for (const budget of [1, 4, 16, 65536]) {
  const single = runM8Domains(inputs, budget, true);
  const parallel = await runParallelM8(budget);
  assert.deepEqual(parallel, expectedDomains);
  assert.deepEqual(parallel, single.results);
}
console.log('M8_NODE_WORKER_VS_SINGLE_THREAD_GUEST_DIFFERENTIAL=PASS');
