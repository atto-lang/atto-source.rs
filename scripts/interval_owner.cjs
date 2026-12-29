// Test-only serialized owner. Workers propose against the same empty revision.
// The host stages signed changes, the AOT guest decides range conflicts.
'use strict';
const assert = require('node:assert/strict');
const { Worker } = require('node:worker_threads');
const { once } = require('node:events');
const [key, range] = process.argv.slice(1).map(Number);
const moduleBytes = require('node:fs').readFileSync(0);
const guest = new WebAssembly.Instance(new WebAssembly.Module(moduleBytes)).exports;
const row = (id, lo, hi, car = 42n) => [[lo, hi], id, car];
const project = r => [r[key], ...r[range]];
const valid = x => typeof x === 'bigint' && BigInt.asIntN(64, x) === x;
let state = { rev: 0n, rows: new Map(), index: new Map() };

function apply(rev, changes) {
  if (rev !== state.rev) return 'stale';
  const rows = new Map(state.rows);
  const index = new Map(state.index);
  const touched = new Set();
  function group(k) {
    if (!touched.has(k)) {
      index.set(k, [...(index.get(k) ?? [])]);
      touched.add(k);
    }
    return index.get(k);
  }
  // Remove before insert so a batch may swap two occupied slots.
  for (const [weight, r] of changes) {
    if (weight !== -1 && weight !== 1) return 'invalid';
    if (!valid(r[1]) || !project(r).every(valid) || r[range].length !== 2) return 'invalid';
    if (weight !== -1) continue;
    const prior = rows.get(r[1]);
    if (!prior || !project(prior).every((x, i) => x === project(r)[i])) return 'missing';
    const list = group(r[key]);
    const i = list.indexOf(prior);
    assert.ok(i >= 0);
    list.splice(i, 1);
    rows.delete(r[1]);
  }
  for (const [weight, input] of changes) {
    if (weight !== 1) continue;
    const r = structuredClone(input);
    if (rows.has(r[1])) return 'duplicate';
    const args = project(r);
    // Self comparison validates the first row even in an empty partition.
    if (guest.atto_interval_pair_v1(...args, ...args) !== 1n) return 'invalid';
    const list = group(r[key]);
    let lo = 0, hi = list.length;
    while (lo < hi) {
      const mid = Math.floor((lo + hi) / 2);
      if (list[mid][range][0] < args[1]) lo = mid + 1;
      else hi = mid;
    }
    // Previously committed intervals are disjoint and sorted by start.
    for (const other of [list[lo - 1], list[lo]]) {
      if (other && guest.atto_interval_pair_v1(...args, ...project(other)) !== 0n) return 'conflict';
    }
    list.splice(lo, 0, r);
    rows.set(r[1], r);
  }
  for (const k of touched) if (!index.get(k).length) index.delete(k);
  assert.equal(guest.panic_code.value, 0);
  state = { rev: rev + 1n, rows, index };
  return 'ok';
}

async function race() {
  const candidates = [row(1n,1n,5n), row(2n,3n,7n)];
  const outcomes = await Promise.all(candidates.map(async r => {
    const worker = new Worker(
      "const {parentPort,workerData}=require('node:worker_threads'); parentPort.postMessage(workerData)",
      {eval:true, workerData:[state.rev, [[1,r]]]}
    );
    const [request] = await once(worker, 'message');
    return apply(...request);
  }));
  assert.deepEqual([...outcomes].sort(), ['ok','stale']);
  assert.equal(apply(state.rev, [[1,candidates[outcomes.indexOf('stale')]]]), 'conflict');
  const winner = candidates[outcomes.indexOf('ok')];
  const adjacent = row(3n,7n,9n);
  assert.equal(apply(state.rev, [[1,adjacent],[1,row(4n,1n,9n,43n)]]), 'ok');
  adjacent[0][0] = -9n;
  const before = structuredClone(state);
  for (const [changes, reason] of [
    [[[-1,winner],[1,row(5n,0n,2n)],[1,row(6n,1n,4n)]], 'conflict'],
    [[[1,row(5n,-1n,8n)]], 'conflict'],
    [[[1,row(5n,2n,2n,99n)]], 'invalid'],
    [[[1,row(5n,2n,1n<<64n)]], 'invalid'],
    [[[1,row(3n,10n,11n)]], 'duplicate'],
    [[[-1,adjacent]], 'missing'],
  ]) {
    assert.equal(apply(state.rev, changes), reason);
    assert.deepEqual(state, before);
  }
  assert.equal(apply(state.rev, [[1,row(winner[1],7n,9n)],[-1,winner],
    [1,row(3n,...winner[0])],[-1,row(3n,7n,9n)]]), 'ok');
  assert.equal(state.rev,3n);
  assert.equal(state.rows.size,3);
  assert.deepEqual(state.index.get(42n).map(r => r[1]), [3n,winner[1]]);
}
race().catch(err => { console.error(err); process.exitCode = 1; });
