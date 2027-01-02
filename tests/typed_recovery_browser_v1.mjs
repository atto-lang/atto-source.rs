import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
const [wasm,fixture]=process.argv.slice(2);
const bytes=readFileSync(wasm);
assert(WebAssembly.validate(bytes));
const {instance}=await WebAssembly.instantiate(bytes,{});
const api=instance.exports;
assert.equal(api.abi_version(),2);
assert.equal(typeof api.compile_typed_recovery_browser_v1,'function');
function compile(source,mode='compile_typed_recovery_browser_v1'){
  const data=new TextEncoder().encode(source);
  assert(data.length<=api.input_capacity());
  new Uint8Array(api.memory.buffer,api.input_ptr(),data.length).set(data);
  const status=api[mode](data.length);
  if(status===1){
    assert.equal(api.result_length(),0);
    assert(api.error_line_number()>=1&&api.error_column_number()>=1);
    const buf=new Uint8Array(api.memory.buffer,api.error_ptr(),512);
    const end=buf.indexOf(0);assert(end>0);
    return {error:new TextDecoder().decode(buf.subarray(0,end))};
  }
  assert.equal(status,0);
  assert.equal(api.error_line_number(),0);
  const b=new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length()).slice();
  assert(WebAssembly.validate(b));
  const mod=new WebAssembly.Module(b);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  return {b,guest:new WebAssembly.Instance(mod,{}).exports};
}
let rows=readFileSync(join(fixture,'expected.tsv'),'utf8').trimEnd().split('\n');
assert.equal(rows.shift(),'case\tcategory\tvalue');assert.equal(rows.length,10);
let count=0,values=0,zero=0;
for(const line of rows){
  const [name,category,value]=line.split('\t');
  assert(/^[a-z-]+$/.test(name));
  const source=readFileSync(join(fixture,name+'.atto'),'utf8');
  const r=compile(source);assert(r.guest,name+': '+r.error);
  assert.deepEqual(r.b,compile(source).b);
  const g=r.guest;
  assert.deepEqual(Object.keys(g).sort(),['main','panic_code']);
  assert.equal(g.main.length,0);
  assert.equal(g.panic_code.value,0);
  for(let i=0;i<3;i++){
    g.panic_code.value=99; // verify reset on every invocation
    if(category==='ok'){assert.equal(g.main(),BigInt(value));assert.equal(g.panic_code.value,0);values++;}
    else{assert.equal(category,'divide-zero');assert.throws(()=>g.main(),WebAssembly.RuntimeError);assert.equal(g.panic_code.value,2);zero++;}
    count++;
  }
}
const invalid=[
  readFileSync(join(fixture,'nested.atto'),'utf8'),
  'pub fnc main():int{throw 42;}',
  'pub fnc main():int{try{return Integer.div_trunc(1, 0);}catch(e){if e is type Error{return 73;}else{throw e;}}finally{}}',
  'pub fnc main():int{try{return Integer.div_trunc(1, 0);}catch(e){if e is type ArithmeticOverflowError{return 73;}else{throw other;}}finally{}}',
  'pub fnc main():int{try{return Integer.div_trunc(1, 0);}catch(e){if e is type ArithmeticOverflowError{return 73;}else{return 99;}}finally{}}',
];
for(const source of invalid){assert.match(compile(source).error,/^E_TYPED_OVERFLOW_V1:/);const normal=compile('pub fnc main(): int { return 42; }','compile');assert.equal(normal.guest.main(),42n);}
assert.deepEqual([count,values,zero],[30,24,6]);
console.log('RUST_BROWSER_TYPED_RECOVERY_PASS values=24 divide_zero=6 denied=5 ordinary_reuse=5');
