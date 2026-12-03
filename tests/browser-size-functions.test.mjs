import test from 'node:test';
import assert from 'node:assert/strict';
import {attribute} from './browser-size-functions.mjs';
const header=[0,97,115,109,1,0,0,0];
const core=[1,4,1,96,0,0,3,3,2,0,0,10,8,2,2,0,11,3,0,1,11];
const str=s=>[Buffer.byteLength(s),...Buffer.from(s)];
function named(entries){
 const body=[entries.length,...entries.flatMap(([i,s])=>[i,...str(s)])];
 const payload=[...str('name'),1,body.length,...body];
 return Uint8Array.from([...header,...core,0,payload.length,...payload]);
}
test('stripped inventory and accounting',()=>{
 const b=Uint8Array.from([...header,...core]),r=attribute(b);
 assert.equal(r.bytes,b.length);assert.equal(r.functions,2);
 assert.equal(r.bodyBytes,5);assert.equal(r.nonBodyBytes,b.length-5);
 assert.deepEqual(r.largest.map(x=>[x.index,x.bytes,x.name]),[[1,3,null],[0,2,null]]);
});
test('named inventory retains exact function body digests',()=>{
 const a=attribute(Uint8Array.from([...header,...core])),b=attribute(named([[0,'small'],[1,'larger']]));
 assert.equal(b.namedFunctions,2);
 assert.deepEqual(b.bodyDigests,a.bodyDigests);
 assert.equal(b.standardSectionsSha256,a.standardSectionsSha256);
 assert.deepEqual(b.largest.map(x=>x.name),['larger','small']);
});
test('same length modified valid body changes digest',()=>{
 const other=[...core];other[other.length-2]=15; // return instead of nop
 const a=attribute(Uint8Array.from([...header,...core])),b=attribute(Uint8Array.from([...header,...other]));
 assert.equal(a.bodyBytes,b.bodyBytes);assert.notDeepEqual(a.bodyDigests,b.bodyDigests);
});
test('ambiguous names and out-of-range index rejected',()=>{
 assert.throws(()=>attribute(named([[0,'a'],[0,'b']])),/duplicate function name index/);
 assert.throws(()=>attribute(named([[2,'not defined']])),/name index outside/);
});
test('truncated module rejected',()=>{
 assert.throws(()=>attribute(Uint8Array.from([...header,...core.slice(0,-1)])),/invalid Wasm module/);
});
test('identical function bodies do not establish identical standard sections',()=>{
 const baseline=Uint8Array.from([...header,...core]);
 // Same two bodies; first type now has an unused i32 parameter.
 const changed=Uint8Array.from([...header,1,5,1,96,1,127,0,...core.slice(6)]);
 const a=attribute(baseline),b=attribute(changed);
 assert.deepEqual(b.bodyDigests,a.bodyDigests);
 assert.notEqual(b.standardSectionsSha256,a.standardSectionsSha256);
});
