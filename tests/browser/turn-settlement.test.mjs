import assert from 'node:assert/strict';
import test from 'node:test';
import {settleSynchronousTurn,createStateRuntime} from './state-runtime.mjs';

// Hand-encoded Wasm: import env.acquire: () -> (), export main: () -> i32.
// Each fixture invokes a real Wasm function; this is not compiler emission.
function guest(acquire, trap=false) {
  const body=[0,0x10,0, ...(trap?[0x00]:[0x41,42]),0x0b];
  const bytes=Uint8Array.from([0,97,115,109,1,0,0,0,
    1,8,2,0x60,0,0,0x60,0,1,0x7f,
    2,15,1,3,101,110,118,7,97,99,113,117,105,114,101,0,0,
    3,2,1,1,7,8,1,4,109,97,105,110,0,1,
    10,body.length+2,1,body.length,...body]);
  assert(WebAssembly.validate(bytes));
  return new WebAssembly.Instance(new WebAssembly.Module(bytes),{env:{acquire}}).exports.main;
}
function ledger() {
  let active=0, running=false, terminal=null;
  const events=[];
  return {events,enter(){assert(running);active++},release(){assert(running&&active>0);active--},
    invoke(fn){running=true;try{return fn()}finally{running=false}},
    complete(){assert(!running);events.push('complete');if(active)throw Error('unreleased');terminal='complete'},
    abort(){assert(!running);events.push('abort');active=0;terminal='abort'},
    snapshot(){return {active,running,terminal}}};
}
for(const mode of ['clean','leaked','trap','import-throw'])test(mode,()=>{
  for(let i=0;i<128;i++){
    const state=ledger();
    const fn=guest(()=>{state.enter();if(mode==='clean')state.release();if(mode==='import-throw')throw Error('host import failed')},mode==='trap');
    const result=settleSynchronousTurn(state,()=>state.invoke(fn));
    if(mode==='clean'){
      assert.deepEqual(result,{ok:true,value:42});
      assert.deepEqual(state.events,['complete']);
      assert.deepEqual(state.snapshot(),{active:0,running:false,terminal:'complete'});
    }else{
      assert.equal(result.ok,false);assert.equal(result.phase,mode==='leaked'?'complete':'invoke');
      if(mode==='trap')assert(result.error instanceof WebAssembly.RuntimeError);
      if(mode==='leaked')assert.match(result.error.message,/unreleased/);
      if(mode==='import-throw')assert.match(result.error.message,/host import failed/);
      assert.deepEqual(state.events,mode==='leaked'?['complete','abort']:['abort']);
      assert.deepEqual(state.snapshot(),{active:0,running:false,terminal:'abort'});
    }
  }
});

for(const mode of ['clean','leaked','trap','import-throw'])test('repository ledger: '+mode,()=>{
  for(let i=0;i<128;i++){
    const events=[];
    const state=createStateRuntime({maxContainers:2,maxTickets:2,onEvent:e=>events.push(e.kind)});
    const {state_register:register,state_enter:enter,state_leave:leave}=state.imports;
    register(0);register(8);let a,b;
    const fn=guest(()=>{
      a=enter(0,0);b=enter(8,1);
      if(mode==='clean'){leave(a);leave(b)}
      if(mode==='import-throw')throw Error('host import failed');
    },mode==='trap');
    const result=settleSynchronousTurn(state,fn);
    if(mode==='clean'){
      assert.deepEqual(result,{ok:true,value:42});
      assert.deepEqual(events,['register','register','enter','enter','leave','leave','complete']);
      assert.doesNotThrow(()=>state.complete());
    }else{
      assert.equal(result.ok,false);assert.equal(result.phase,mode==='leaked'?'complete':'invoke');
      assert.deepEqual(events,['register','register','enter','enter','abort']);
      assert.throws(()=>state.complete(),/aborted/);
    }
    assert.equal(state.snapshot().active,0);
    assert.equal(state.snapshot().quiescent,true);
    for(const p of [0,8])assert.equal(state.quiescent(p),true);
    for(const t of [a,b])assert.throws(()=>leave(t),/replayed/);
    assert.throws(()=>enter(0,0),/retired/);
  }
});
