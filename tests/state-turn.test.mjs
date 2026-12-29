import assert from 'node:assert/strict';
import test from 'node:test';
import {createStateRuntime} from './browser/state-runtime.mjs';
import {instantiateStateGuest, runStateGuestMain} from './browser/state-turn.mjs';

// Hand-assembled Wasm boundary controls (not compiler-generated Atto guests).
const str=s=>[s.length,...Buffer.from(s)];
const sec=(id,bytes)=>{assert.ok(bytes.length<128);return [id,bytes.length,...bytes];};
const type=(params,results)=>[0x60,params.length,...params,results.length,...results];
const imp=(name,t)=>[...str('atto'),...str(name),0,t];
const i32=0x7f,i64=0x7e;
function moduleFor(mode){
  const start=mode==='start-trap';
  const acquire=[0x41,0,0x10,0,0x41,0,0x41,1,0x10,1];
  const body=[0,...acquire,...(mode==='success'?[0x10,2,0x42,42]:mode==='leak'?[0x1a,0x42,42]:[0x1a,0x00]),0x0b];
  const bytes=Uint8Array.from([0,97,115,109,1,0,0,0,
    ...sec(1,[4,...type([i32],[]),...type([i32,i32],[i64]),...type([i64],[]),...type([],start?[]:[i64])]),
    ...sec(2,[3,...imp('state_register',0),...imp('state_enter',1),...imp('state_leave',2)]),
    ...sec(3,[1,3]),...sec(7,[1,...str('main'),0,3]),
    ...(start?sec(8,[3]):[]),...sec(10,[1,body.length,...body])]);
  assert.ok(WebAssembly.validate(bytes));return new WebAssembly.Module(bytes);
}
function setup(){const events=[];const state=createStateRuntime({onEvent:e=>events.push(e.kind)});return {state,events};}
function retired(state){assert.equal(state.snapshot().active,0);assert.equal(state.snapshot().quiescent,true);assert.equal(state.quiescent(0),true);assert.throws(()=>state.imports.state_enter(0,0),/retired/);}
test('Wasm success publishes only after ticket leave',()=>{
  const {state,events}=setup();const instance=instantiateStateGuest(state,moduleFor('success'),{atto:state.imports});
  assert.deepEqual(runStateGuestMain(state,instance),{ok:true,value:42n});retired(state);
  assert.deepEqual(events,['register','enter','leave','complete']);
});
test('Wasm execution trap retires leaked writer after unwind',()=>{
  const {state,events}=setup();const instance=instantiateStateGuest(state,moduleFor('trap'),{atto:state.imports});
  const result=runStateGuestMain(state,instance);assert.equal(result.ok,false);assert.ok(result.error instanceof WebAssembly.RuntimeError);retired(state);
  assert.deepEqual(events,['register','enter','abort']);
});
test('Wasm normal return with live ticket rejects and aborts',()=>{
  const {state,events}=setup();const instance=instantiateStateGuest(state,moduleFor('leak'),{atto:state.imports});
  assert.throws(()=>runStateGuestMain(state,instance),/unreleased state tickets/);retired(state);
  assert.deepEqual(events,['register','enter','abort']);
});
test('Wasm start function trap retires authority after instantiation unwinds',()=>{
  const {state,events}=setup();assert.throws(()=>instantiateStateGuest(state,moduleFor('start-trap'),{atto:state.imports}),WebAssembly.RuntimeError);retired(state);
  assert.deepEqual(events,['register','enter','abort']);
});
