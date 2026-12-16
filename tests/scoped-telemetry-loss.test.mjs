import assert from 'node:assert/strict';
import { createScopedTelemetry } from '../runtime/scoped-telemetry.mjs';
import { recordLoss } from '../runtime/telemetry-loss.mjs';

const c = { count: Number.MAX_SAFE_INTEGER - 1, lowerBound: false };
recordLoss(c);
assert.deepEqual(c, { count: Number.MAX_SAFE_INTEGER, lowerBound: false });
recordLoss(c);
assert.deepEqual(c, { count: Number.MAX_SAFE_INTEGER, lowerBound: true });
recordLoss(c);
assert.deepEqual(c, { count: Number.MAX_SAFE_INTEGER, lowerBound: true });

const t = createScopedTelemetry();
const m = new WebAssembly.Memory({initial: 1});
t.bindMemory(m);
new Uint8Array(m.buffer).set([65, 66, 67]);
assert.equal(t.imports.trace_span_begin(0, 3), 0n);
assert.deepEqual(t.drainWithLoss(), { completed: [], active: 0, loss: {kind:'Exact', count:0} });
t.setEnabled(true);
for (const [off, len] of [[0, 0], [0, 1.5], [0.5, 1], [NaN, 1], [0, NaN], [65536, 1]]) {
  assert.equal(t.imports.trace_span_begin(off, len), 0n);
}
const token = t.imports.trace_span_begin(0, 3);
assert.notEqual(token, 0n);
t.setEnabled(false);
t.imports.trace_span_end(token);
const receipt = t.drainWithLoss();
assert.deepEqual(receipt.loss, {kind:'Exact', count:6});
assert.equal(receipt.completed.length, 1);
assert.equal(receipt.completed[0].operation, 'ABC');
assert.equal(receipt.active, 0);
assert.deepEqual(t.drain(), {completed:[], active:0, dropped:0});
console.log('PASS scoped telemetry host loss and integer bounds');

// Bound active scopes and preserve LIFO order without overwriting receipts.
const bounded = createScopedTelemetry();
bounded.bindMemory(m);
bounded.setEnabled(true);
const tokens = Array.from({length:64}, () => bounded.imports.trace_span_begin(0,3));
assert.equal(new Set(tokens).size,64);
assert.ok(tokens.every(token => token !== 0n));
assert.equal(bounded.imports.trace_span_begin(0,3),0n);
for (const token of tokens.slice().reverse()) bounded.imports.trace_span_end(token);
let batch = bounded.drainWithLoss();
assert.deepEqual(batch.completed.map(s => s.id),tokens.slice().reverse());
assert.deepEqual(batch.completed.map(s => s.parentId),[0n,...tokens.slice(0,-1)].reverse());
assert.deepEqual(batch.loss,{kind:'Exact',count:1});
assert.equal(batch.active,0);

// Retain the completed prefix when the receipt budget is exhausted.
const expected = [];
for (let i=0;i<1025;i++) {
  const id = bounded.imports.trace_span_begin(0,3);
  assert.notEqual(id,0n);
  bounded.imports.trace_span_end(id);
  if (i<1024) expected.push(id);
}
batch = bounded.drainWithLoss();
assert.deepEqual(batch.completed.map(s => s.id),expected);
assert.deepEqual(batch.loss,{kind:'Exact',count:1});
assert.equal(batch.active,0);

// An interrupted trusted-host invocation retires its own active frames;
// the original exception is preserved and later invocations start clean.
const interruption = new Error('synthetic host interruption');
assert.throws(() => bounded.invoke(() => {
  assert.notEqual(bounded.imports.trace_span_begin(0,3),0n);
  assert.notEqual(bounded.imports.trace_span_begin(0,3),0n);
  throw interruption;
}), error => error === interruption);
batch = bounded.drainWithLoss();
assert.equal(batch.completed.length,2);
assert.equal(batch.completed[0].parentId,batch.completed[1].id);
assert.equal(batch.completed[1].parentId,0n);
assert.ok(batch.completed.every(s => s.disposition === 'abandoned'));
assert.deepEqual(batch.loss,{kind:'Exact',count:0});
assert.equal(batch.active,0);
assert.equal(bounded.invoke(() => {
  const id = bounded.imports.trace_span_begin(0,3);
  bounded.imports.trace_span_end(id);
  return 42;
}),42);
batch = bounded.drainWithLoss();
assert.equal(batch.completed.length,1);
assert.equal(batch.completed[0].parentId,0n);
assert.equal(batch.completed[0].disposition,'closed');
assert.deepEqual(batch.loss,{kind:'Exact',count:0});
assert.equal(batch.active,0);
console.log('PASS depth, receipt budget, FIFO retention and invocation cleanup');

// Reentrant host calls may not consume a caller's active span. Each invocation
// has an independent root and unwind floor, but shares the recorder budget.
const reentrant = createScopedTelemetry();
reentrant.bindMemory(m);
reentrant.setEnabled(true);
const begin = () => reentrant.imports.trace_span_begin(0,3);
const end = id => reentrant.imports.trace_span_end(id);
let outer, inner, abandoned, child;
assert.equal(reentrant.invoke(() => {
  outer = begin();
  assert.equal(reentrant.invoke(() => {
    end(outer); // must not consume the caller frame, even before inner begin
    inner = begin();
    end(inner);
    return 7;
  }),7);
  end(inner); // stale inner token must not pop outer
  assert.throws(() => reentrant.invoke(() => {
    abandoned = begin();
    throw interruption;
  }), error => error === interruption);
  child = begin();
  end(child);
  end(outer);
  return 42;
}),42);
batch = reentrant.drainWithLoss();
assert.deepEqual(batch.completed.map(s => [s.id,s.parentId,s.disposition]), [
  [inner,0n,'closed'], [abandoned,0n,'abandoned'],
  [child,outer,'closed'], [outer,0n,'closed'],
]);
assert.equal(batch.active,0);
assert.deepEqual(batch.loss,{kind:'Exact',count:2});
console.log('PASS nested invocation root, close isolation and exception restoration');
