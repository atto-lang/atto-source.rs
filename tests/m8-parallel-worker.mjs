// Test-only worker executing a compiler-emitted M8 module.
// No runtime scheduler implementation or production worker ABI is implied.
import assert from 'node:assert/strict';
import {parentPort, workerData, threadId} from 'node:worker_threads';

const {module, n, budget, id} = workerData;
assert.ok(parentPort && threadId > 0);
assert.ok(module instanceof WebAssembly.Module);
assert.ok(Number.isInteger(budget) && budget >= 1 && budget <= 65536);
const guest = new WebAssembly.Instance(module).exports;
const handle = guest.m8_new(n);
let index = 0n;
let turns = 0;
for (;;) {
  assert.ok(++turns <= 1024, 'guest exceeded turn limit');
  const rc = guest.m8_resume(handle, budget);
  assert.ok(rc === 0 || rc === 1);
  const next = guest.m8_index(handle);
  assert.ok(next >= index && next - index <= BigInt(budget));
  if (rc === 1) assert.ok(next > index, 'yield without progress');
  index = next;
  if (rc === 0) break;
}
assert.equal(index, n);
const result = guest.m8_result(handle);
assert.equal(result, n * (n - 1n) / 2n);
guest.m8_close(handle);
assert.throws(() => guest.m8_resume(handle, 1), WebAssembly.RuntimeError);
assert.throws(() => guest.m8_close(handle), WebAssembly.RuntimeError);
parentPort.postMessage({id, threadId, result, index, turns, closed: true});
