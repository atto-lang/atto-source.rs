import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,existsSync,mkdtempSync,rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
const api=new WebAssembly.Instance(new WebAssembly.Module(readFileSync('target/wasm32-unknown-unknown/release/atto_compiler.wasm')),{}).exports;
const tmp=mkdtempSync(join(tmpdir(),'rust-dead-guard-'));
const good=[
  'pub fnc main():int{let int zero=0;guard false,Integer.div_trunc(42, zero) eq 0 else return 42; end return 1;}',
  'pub fnc main():int{guard false,Integer.div_trunc(42, 0) eq 0{return 42;}return 1;}',
  'pub fnc main():int{guard false,Integer.div_trunc(-9223372036854775808, -1) eq 0{return 42;}return 1;}',
  'pub fnc main():int{let int zero=0;return true ? 42 : (false ? 0 : Integer.div_trunc(42, zero));}'
];
// A division that runs fails only when it is reached: the number is the panic code.
const live=[
  ['pub fnc main():int{let int zero=0;guard true,Integer.div_trunc(42, zero) eq 0{return 42;}return 1;}',2],
  ['pub fnc main():int{let int zero=0;val int n=true ? 42 : Integer.div_trunc(42, zero);return Integer.div_trunc(n, zero);}',2],
  ['fnc choose(bool b,int d):int{return b ? 42 : Integer.div_trunc(42, d);} pub fnc main():int{return choose(true,0);}',0],
];
const bad=[
  ['pub fnc main():int{return true ? 42 : Integer.div_trunc(false, 0);}','E_TYPE'],
  ['pub fnc main():int{return true ? 42 : Integer.div_trunc(missing, 0);}','E_UNBOUND'],
  ['pub fnc main():int{return true ? 42 : (Integer.div_trunc(42, 0) eq 0);}','E_TYPE']
];
try{
 for(const [i,[source,code]] of [...good.map(s=>[s,0]),...live,...bad].entries()){
   const path=join(tmp,i+'.atto'),out=join(tmp,i+'.wasm');
   const bytes=Buffer.from(source);writeFileSync(path,bytes);
   assert.ok(bytes.length<api.input_capacity());
   new Uint8Array(api.memory.buffer,api.input_ptr(),bytes.length).set(bytes);
   const rc=api.compile(bytes.length);
   const n=spawnSync('target/release/attoc',[path,'-o',out],{encoding:'utf8',timeout:30000});
   if(typeof code==='number'){
     assert.equal(n.status,0,n.stderr);assert.equal(rc,0);
     const guest=readFileSync(out);
     assert.deepEqual(guest,Buffer.from(new Uint8Array(api.memory.buffer,api.result_ptr(),api.result_length())));
     const g=new WebAssembly.Instance(new WebAssembly.Module(guest),{}).exports;
     if(code===0)assert.equal(g.main(),42n);else assert.throws(()=>g.main(),WebAssembly.RuntimeError);
     assert.equal(g.panic_code.value,code);
   }else{
     assert.equal(n.status,1,n.stderr);assert.notEqual(rc,0);
     assert.equal(api.result_length(),0);assert.equal(existsSync(out),false);
     assert.match(n.stderr,new RegExp(code));
   }
   console.log('DEAD_GUARD_DUAL_PASS',i);
 }
}finally{rmSync(tmp,{recursive:true,force:true});}
