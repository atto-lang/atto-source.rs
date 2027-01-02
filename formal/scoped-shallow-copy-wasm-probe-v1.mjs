// Independent Wasm memory-op reference, not the Rust emitter.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const uleb = n => { const out=[]; do { const b=n&127; n>>>=7; out.push(b|(n?128:0)); } while(n); return out; };
const section=(id,payload)=>[id,...uleb(payload.length),...payload];
const vec=(bytes)=>[...uleb(bytes.length),...bytes];
const fields=[[0x29,0x37,3,8],[0x2b,0x39,3,8],[0x28,0x36,2,4],[0x28,0x36,2,4],[0x28,0x36,2,4],[0x29,0x37,3,8]];
const body=[0];
for(let i=0;i<fields.length;i++) {
  const [load,store,align]=fields[i]; const offset=8*i;
  body.push(0x20,1,0x20,0,load,align,...uleb(offset),store,align,...uleb(offset));
}
body.push(0x0b);
const moduleBytes=Uint8Array.from([0,97,115,109,1,0,0,0,
  ...section(1,[1,0x60,2,0x7f,0x7f,0]),...section(3,[1,0]),...section(5,[1,0,2]),
  ...section(7,[2,4,99,111,112,121,0,0,6,109,101,109,111,114,121,2,0]),
  ...section(10,[1,...vec(body)])]);
const {exports:e}=new WebAssembly.Instance(new WebAssembly.Module(moduleBytes));
const memory=new Uint8Array(e.memory.buffer);
let checks=0;
for(let round=0;round<4096;round++) {
  const src=64+(round%128)*64, dst=65536+64+(round%128)*64;
  memory.fill(0xa5,src-8,src+56); memory.fill(0x5a,dst-8,dst+56);
  for(let i=0;i<48;i++) memory[src+i]=(round*17+i*31)&255;
  const original=memory.slice(src-8,src+56), expected=memory.slice(dst-8,dst+56);
  for(let i=0;i<fields.length;i++) {const width=fields[i][3];expected.set(memory.slice(src+8*i,src+8*i+width),8+8*i);}
  e.copy(src,dst);
  assert.deepEqual(memory.slice(src-8,src+56),original);
  assert.deepEqual(memory.slice(dst-8,dst+56),expected);
  checks+=128;
}
console.log(`REFERENCE_WASM_PASS rounds=4096 byte_checks=${checks}`);
// Optional exact Rust-emitter artifact produced by the Rust unit test in CI.
if(process.argv[2]) {
  const bytes=readFileSync(process.argv[2]);
  const {exports:guest}=new WebAssembly.Instance(new WebAssembly.Module(bytes),{});
  for(let i=0;i<256;i++) {assert.equal(guest.main(),42n);assert.equal(guest.panic_code.value,0);}
  console.log('ACTUAL_EMITTER_FIXTURE_PASS invocations=256');
}
