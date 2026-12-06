import test from 'node:test';
import assert from 'node:assert/strict';
import { ActorSession, ACTOR_ADMISSION } from './actor-lifecycle.mjs';

class ControlledWorker {
  messages = [];
  terminated = 0;
  postMessage(msg) { this.messages.push(msg); }
  terminate() { this.terminated++; }
  emit(kind, fields = {}) {
    this.onmessage({data:{kind,incarnation:this.messages[0].incarnation,...fields}});
  }
}

for (const cancelled of [true,false]) {
  for (const phase of ['ready-resume','reply-resume','reply-callback']) {
    for (const count of [1,2]) {
      test(`${cancelled?'cancel':'fault'} ${phase} queue=${count}`, async () => {
        const worker = new ControlledWorker();
        const actor = new ActorSession(worker, 1, new Uint8Array(), {timeout_ms:100});
        const code = cancelled ? 'E_ACTOR_CANCELLED' : 'E_ACTOR_TEST_FAULT';
        const stop = () => cancelled ? actor.cancel() : worker.emit('error',{message:code});
        for(let i=0;i<count;i++) assert.equal(actor.admit(BigInt(i)),ACTOR_ADMISSION.OK);
        let callbacks = 0;
        const drain = actor.drain_and_close(() => {
          callbacks++;
          if(phase==='reply-callback') stop();
        });
        worker.emit('ready');
        if(phase==='ready-resume') stop();
        else {
          await Promise.resolve();
          assert.equal(worker.messages.at(-1).kind,'message');
          worker.emit('reply',{value:1n});
          if(phase==='reply-resume') stop();
        }
        await assert.rejects(drain,new RegExp(code));
        await assert.rejects(actor.get_done(),new RegExp(code));
        assert.equal(actor.state,cancelled?'cancelled':'failed');
        assert.equal(worker.terminated,1);
        assert.equal(actor.admit(9n),ACTOR_ADMISSION.CLOSED);
        assert.equal(callbacks,phase==='reply-callback'?1:0);
        assert.deepEqual(worker.messages.map(m=>m.kind),phase==='ready-resume'?['init']:['init','message']);
        worker.emit('done',{processed:actor.processed});
        assert.equal(actor.state,cancelled?'cancelled':'failed');
        assert.equal(worker.terminated,1);
      });
    }
  }
}


test('terminal fault wins over subsequent reply observer exception', async () => {
  const worker = new ControlledWorker();
  const actor = new ActorSession(worker, 1, new Uint8Array(), {timeout_ms:100});
  actor.admit(1n);
  const drain = actor.drain_and_close(() => {
    actor.cancel();
    throw new Error('observer exception');
  });
  worker.emit('ready');
  await Promise.resolve();
  worker.emit('reply',{value:2n});
  await assert.rejects(drain,/E_ACTOR_CANCELLED/);
  await assert.rejects(actor.get_done(),/E_ACTOR_CANCELLED/);
  assert.equal(actor.state,'cancelled');
  assert.equal(worker.terminated,1);
  assert.deepEqual(worker.messages.map(m=>m.kind),['init','message']);
});

test('ordinary drain waits for explicit DONE and completes exactly once', async () => {
  const worker = new ControlledWorker();
  const actor = new ActorSession(worker, 1, new Uint8Array(), {timeout_ms:100});
  actor.admit(1n);
  const replies = [];
  const drain = actor.drain_and_close((v,r)=>replies.push([v,r]));
  worker.emit('ready');
  await Promise.resolve();
  worker.emit('reply',{value:2n});
  await Promise.resolve();
  assert.equal(actor.state,'closing');
  let settled = false;
  actor.get_done().then(()=>{settled=true;});
  await Promise.resolve();
  assert.equal(settled,false);
  worker.emit('done',{processed:1});
  assert.deepEqual(await drain,{kind:'completed',actor_id:1,processed:1});
  assert.deepEqual(replies,[[1n,2n]]);
  assert.equal(worker.terminated,1);
  worker.emit('done',{processed:1});
  assert.equal(worker.terminated,1);
});
