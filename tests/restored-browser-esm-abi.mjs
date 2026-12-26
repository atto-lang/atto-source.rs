import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
const artifact=process.argv[2];assert.ok(artifact);
const module=new WebAssembly.Module(readFileSync(artifact));
assert.deepEqual(WebAssembly.Module.imports(module),[]);
const a=new WebAssembly.Instance(module,{}).exports;
assert.equal(a.abi_version(),2);assert.equal(typeof a.compile_js,'function');
const stage=s=>{const b=typeof s==='string'?Buffer.from(s):s;assert.ok(b.length<=a.input_capacity());new Uint8Array(a.memory.buffer,a.input_ptr(),b.length).set(b);return b.length};
const result=()=>Buffer.from(new Uint8Array(a.memory.buffer,a.result_ptr(),a.result_length()).slice());
const good='pub fnc main(): int { return 40+2; }';
let positive=0,negative=0;
for(const source of [good,'fnc f(int x):int{return x*2;} pub fnc main():int{return f(21);}','// fake /*\r\npub fnc main():int{return 42;}']){
  assert.equal(a.compile_js(stage(source)),0);const bytes=result();
  assert.ok(bytes.length>8&&bytes.length<=1048576);
  const esm=await import('data:text/javascript;base64,'+bytes.toString('base64'));
  assert.equal(esm.instantiate().exports.main(),42n);
  assert.equal(a.compile(stage(source)),0);
  assert.equal(new WebAssembly.Instance(new WebAssembly.Module(result()),{}).exports.main(),42n);
  assert.equal(a.compile_js(stage(source)),0);assert.deepEqual(result(),bytes);
  positive++;
}
// Parked: 'pub susp fnc main():int{return await 42;}' is the open ready-await
// decision (conformance pipeline-match-await vs explicit-suspension ESP-C05).
for(const source of ['pub fnc main():int{return missing;}','pub fnc main():int{return await 42;}',Buffer.from([255])]){
  assert.equal(a.compile_js(stage(good)),0);
  assert.equal(a.compile_js(stage(source)),1);assert.equal(a.result_length(),0);
  assert.ok(a.error_line_number()>0&&a.error_column_number()>0);
  assert.equal(a.compile(stage(good)),0);
  assert.equal(new WebAssembly.Instance(new WebAssembly.Module(result()),{}).exports.main(),42n);
  negative++;
}
for(const n of [-1,a.input_capacity()+1,2147483647]){
  assert.equal(a.compile_js(stage(good)),0);assert.equal(a.compile_js(n),1);assert.equal(a.result_length(),0);negative++;
}
console.log('RESTORED_BROWSER_ESM_ABI_PASS dual_target='+positive+' rejected='+negative);
