import test from 'node:test';
import assert from 'node:assert/strict';
import { ActorSession } from './actor-lifecycle.mjs';

class WorkerDouble {
  messages = [];
  terminated = 0;
  postMessage(msg) { this.messages.push(msg); }
  terminate() { this.terminated++; }
  emit(kind, fields = {}) {
    this.onmessage({data:{kind,incarnation:this.messages[0].incarnation,...fields}});
  }
}

for (const id of [1025, Number.MAX_SAFE_INTEGER, 2**53, -1, 1.5]) {
  test(`reject actor identity ${id} before worker initialization`, () => {
    const worker = new WorkerDouble();
    let actor;
    try {
      assert.throws(() => { actor = new ActorSession(worker,id,new Uint8Array()); }, /E_ACTOR_SESSION_ARGS/);
      assert.equal(worker.messages.length,0);
    } finally { actor?.cancel(); }
  });
}
for (const timeout_ms of [0,-1,1.5,2**31,Number.MAX_SAFE_INTEGER]) {
  test(`reject timer outside supported range ${timeout_ms}`, () => {
    const worker = new WorkerDouble();
    let actor;
    try {
      assert.throws(() => { actor = new ActorSession(worker,0,new Uint8Array(),{timeout_ms}); }, /E_ACTOR_SESSION_ARGS/);
      assert.equal(worker.messages.length,0);
    } finally { actor?.cancel(); }
  });
}
test('successful completion is an immutable shared terminal receipt', async () => {
  const worker = new WorkerDouble();
  const actor = new ActorSession(worker,1024,new Uint8Array(),{timeout_ms:2**31-1});
  try {
    const drain = actor.drain_and_close();
    worker.emit('ready');
    await Promise.resolve();
    worker.emit('done',{processed:0});
    const receipt = await drain;
    assert.strictEqual(receipt,await actor.get_done());
    assert.ok(Object.isFrozen(receipt));
    assert.throws(() => { receipt.processed = 42; },TypeError);
    assert.deepEqual(await actor.get_done(),{kind:'completed',actor_id:1024,processed:0});
    assert.equal(worker.terminated,1);
  } finally { actor.cancel(); }
});
test('terminal observer cannot mutate authoritative fault classification', async () => {
  const worker = new WorkerDouble();
  const actor = new ActorSession(worker,0,new Uint8Array());
  actor.cancel();
  const [first,second] = await Promise.allSettled([actor.get_done(),actor.drain_and_close()]);
  assert.equal(first.status,'rejected');
  assert.strictEqual(first.reason,second.reason);
  assert.ok(Object.isFrozen(first.reason));
  assert.throws(() => { first.reason.message = 'different'; },TypeError);
  assert.equal(second.reason.message,'E_ACTOR_CANCELLED');
});
