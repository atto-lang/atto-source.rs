// Independent executable bytecode model of the checked ADT discriminant read.
// Not compiler-generated Wasm or proof of heap ownership/provenance.
import assert from 'node:assert/strict';
const uleb = n => { const b=[]; do {const x=n&127;n>>>=7;b.push(x|(n?128:0));}while(n);return b; };
const section=(id,bytes)=>[id,...uleb(bytes.length),...bytes];
const name=s=>[...uleb(s.length),...Buffer.from(s)];
// (ptr:i32, expected:i32)->i32, local 2 holds exactly one i32 tag load.
const body=[1,1,0x7f,0x20,0,0x28,2,0,0x21,2,0x20,2,0x41,1,0x4b,0x04,0x40,0x00,0x0b,0x20,2,0x20,1,0x46,0x0b];
const bytes=Uint8Array.from([0,97,115,109,1,0,0,0,
  ...section(1,[1,0x60,2,0x7f,0x7f,1,0x7f]),
  ...section(3,[1,0]),...section(5,[1,1,1,1]),
  ...section(7,[2,...name('status'),0,0,...name('memory'),2,0]),
  ...section(10,[1,...uleb(body.length),...body])]);
assert.ok(WebAssembly.validate(bytes));
const {exports:{status,memory}}=new WebAssembly.Instance(new WebAssembly.Module(bytes));
const view=new DataView(memory.buffer);
let admitted=0,rejected=0,oob=0;
const tags=[...Array.from({length:65536},(_,i)=>i),0x10000,0x7fffffff,0x80000000,0xfffffffe,0xffffffff];
for (const tag of tags) {
  view.setUint32(8,tag,true);
  for(const expected of [0,1]) {
    if(tag<=1) {assert.equal(status(8,expected),Number(tag===expected));++admitted;}
    else {assert.throws(()=>status(8,expected),WebAssembly.RuntimeError);++rejected;}
  }
  assert.equal(view.getUint32(8,true),tag);
}
for(const address of [65533,65534,65535,65536,0xfffffffe,0xffffffff]) {
  assert.throws(()=>status(address,0),WebAssembly.RuntimeError);++oob;
}
console.log(JSON.stringify({admitted,rejected,oob,cases:admitted+rejected+oob,failures:0,kind:'INDEPENDENT_WASM_BYTECODE_MODEL'}));
