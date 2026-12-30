// Trusted driver for a fixed A -> B -> C route. The guest cannot choose its
// own actor ID. This synchronous test transport is outside the scheduler.
import assert from 'node:assert/strict';
import {readFileSync, readSync, writeSync} from 'node:fs';
const module = new WebAssembly.Module(readFileSync(process.argv[2]));
let N;
const output = [];
const actors = [];
function request(op, id, seq, arg) {
  const command = Buffer.from([op, id, seq, arg].join(' ')+'\n');
  assert.equal(writeSync(1,command),command.length);
  const byte = Buffer.alloc(1);
  let reply = '';
  for (;;) {
    assert.equal(readSync(0,byte,0,1,null),1);
    if (byte[0]===10) break;
    assert.ok(reply.length < 24);
    reply += String.fromCharCode(byte[0]);
  }
  return BigInt(reply);
}
function invoke(op,id,seq,arg) {
  const value=request(op,id,seq,arg);
  if (value < 0n) throw new WebAssembly.RuntimeError('rejected '+op);
  return value;
}
function instantiate(id) {
  return new WebAssembly.Instance(module,{atto:{
    actor_spawn(type) {
      assert.equal(id,-1);
      assert.equal(type,actors.length);
      const actor=instantiate(type);
      actor.exports.actor_init(type);
      actors.push(actor);
      return type;
    },
    actor_try_send_buffer_v1(ref,word) {
      assert.equal(id,-1);
      assert.equal(ref,0);
      if (N!==undefined) assert.equal(N,word);
      N=word;
      return Number(invoke('allocate',ref,0n,word));
    },
    mail_buffer_byte_v1:(seq,index)=>invoke('byte',id,seq,index),
    mail_buffer_xor_v1:(seq,mask)=>invoke('xor',id,seq,mask),
    mail_buffer_forward_v1:(seq,word)=>invoke('forward',id,seq,word),
    print_i64:value=>output.push(value),
    print_newline() {},
  }});
}
function retire(instance) {
  assert.equal(instance.exports.panic_code.value,0);
  new Uint8Array(instance.exports.memory.buffer).fill(0);
}
let main=instantiate(-1);
const status=main.exports.main();
assert.equal(typeof N,'bigint');
if(N<=0n || N>104857600n) {
  assert.equal(status,1n);
  retire(main);
  process.exit(0);
}
assert.equal(status,0n);
assert.equal(actors.length,3);
assert.equal(new Set([main,...actors].map(x=>x.exports.memory)).size,4);
retire(main);
main=null;
assert.equal(request('allocate',0,0,N),0n);
assert.equal(request('accept',1,0,0),-1n);
for(let id=0;id<3;id++){
  const word=invoke('accept',id,0,0);
  assert.equal(word,N);
  assert.equal(request('accept',id,0,0),-1n);
  assert.equal(request('byte',id,1,0),-1n);
  assert.equal(request('byte',(id+1)%3,0,0),-1n);
  assert.equal(request('byte',id,0,-1),-1n);
  assert.equal(request('byte',id,0,N),-1n);
  assert.equal(request('xor',id,0,256),-1n);
  actors[id].exports.actor_receive(id,word,0n);
  retire(actors[id]);
  actors[id]=null;
  if (id===2) invoke('finish',id,0,0);
  if (process.argv[3]==='--scheduled') invoke('retired',id,0,0);
  assert.equal(request('forward',id,0,N),-1n);
  assert.equal(request('byte',id,0,0),-1n);
}
assert.deepEqual(output,[0n,0n,165n,165n]);
