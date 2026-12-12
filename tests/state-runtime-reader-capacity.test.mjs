import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createStateRuntime} from './browser/state-runtime.mjs';

// Exact host implementation; no threads or compiled guest claim.
// Exercise nontrivial reader populations and shared ticket capacity.
test('reader capacity, retirement debt, independent writer and event conservation',()=>{
  const sizes=[1,2,3,31,256,4096];
  let comparisons=0,denials=0,readers=0,events=0;
  for(const n of sizes){
    const trace=[];
    const rt=createStateRuntime({maxContainers:2,maxTickets:n+1,onEvent:e=>trace.push(e)});
    const {state_register:reg,state_enter:enter,state_leave:leave}=rt.imports;
    const check=(ok)=>{assert.ok(ok);comparisons++;};
    const deny=fn=>{
      const before=rt.snapshot(),count=trace.length;
      assert.throws(fn,/E_STATE_RUNTIME/);denials++;
      assert.deepEqual(rt.snapshot(),before);assert.equal(trace.length,count);
    };
    reg(0);reg(8);
    const tokens=[];
    for(let i=0;i<n;i++){
      tokens.push(enter(0,0));readers++;
      check(rt.snapshot().active===i+1);
    }
    check(new Set(tokens).size===n);
    deny(()=>enter(0,1));
    const independent=enter(8,1);
    deny(()=>enter(0,0));deny(()=>enter(8,0));deny(()=>enter(8,1));
    rt.beginRetire(0);check(!rt.quiescent(0));
    deny(()=>enter(0,0));deny(()=>rt.complete());
    for(let i=n-1;i>=0;i--){
      leave(tokens[i]);check(rt.snapshot().active===i+1);
      deny(()=>leave(tokens[i]));
      check(rt.quiescent(0)===(i===0));
    }
    check(!rt.quiescent(8));
    leave(independent);rt.beginRetire(8);check(rt.quiescent(8));
    rt.complete();check(rt.snapshot().quiescent);
    deny(()=>enter(8,1));deny(()=>leave(independent));
    assert.deepEqual(trace.map(e=>e.kind),[
      'register','register',...Array(n+1).fill('enter'),'retire',
      ...Array(n+1).fill('leave'),'retire','complete']);
    assert.equal(trace.filter(e=>e.kind==='enter'&&e.mode===0).length,n);
    assert.equal(trace.filter(e=>e.kind==='leave'&&e.mode===0).length,n);
    events+=trace.length;
  }
  assert.deepEqual({readers,comparisons,denials,events},
    {readers:4389,comparisons:13197,denials:4437,events:8820});
  console.log(`STATE_READER_CAPACITY_PASS readers=${readers} comparisons=${comparisons} denials=${denials} events=${events}`);
});
