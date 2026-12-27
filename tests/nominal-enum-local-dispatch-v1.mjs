import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const module=new WebAssembly.Module(readFileSync(process.argv[2]));
assert.deepEqual(WebAssembly.Module.imports(module),[]);
const sections=WebAssembly.Module.customSections(module,'atto.enum.local.dispatch.v1');
assert.equal(sections.length,1);
const descriptor=new TextDecoder().decode(sections[0]);
assert.equal(descriptor,'atto.enum.local.v1:Work:Ready=1:Run:int=2');
const {nominal_main,nominal_receive}=new WebAssembly.Instance(module).exports;
assert.throws(()=>nominal_receive(1,1,0n),WebAssembly.RuntimeError);
assert.equal(nominal_main(),0n);assert.throws(()=>nominal_main(),WebAssembly.RuntimeError);
for(let tag=0;tag<256;tag++)for(let len=0;len<=10;len++){
 if(tag===1&&len===1)assert.equal(nominal_receive(tag,len,42n),-7n);
 else if(tag===2&&len===9)assert.equal(nominal_receive(tag,len,42n),42n);
 else assert.throws(()=>nominal_receive(tag,len,42n),WebAssembly.RuntimeError);
}
for(const n of [-(1n<<63n),-1n,0n,42n,(1n<<63n)-1n])assert.equal(nominal_receive(2,9,n),n);
assert.throws(()=>nominal_receive(257,1,0n),WebAssembly.RuntimeError);
assert.throws(()=>nominal_receive(1,-1,0n),WebAssembly.RuntimeError);
assert.equal(nominal_receive(1,1,0n),-7n);
console.log('NOMINAL_LOCAL_WASM_PASS|tag_length=2816|guest_kernel=yes|scheduler=no');
