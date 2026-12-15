// Real native attoc and release compiler WASM required.
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const [wasm,bin]=process.argv.slice(2);
const {instance}=await WebAssembly.instantiate(readFileSync(wasm),{});
const a=instance.exports,enc=new TextEncoder();
assert.equal(typeof a.compile_index_facts_v1,'function');
const d=mkdtempSync(join(tmpdir(),'atto-index-abi-'));
function stage(src,unit){const s=enc.encode(src),u=enc.encode(unit);new Uint8Array(a.memory.buffer,a.input_ptr(),s.length).set(s);new Uint8Array(a.memory.buffer,a.input_ptr()+s.length,u.length).set(u);return [s.length,u.length];}
const bytes=()=>Buffer.from(new Uint8Array(a.memory.buffer,a.result_ptr(),a.result_length()).slice());
try{
 let good=0,negative=0;
 for(const source of ['fnc main():int{return 42;}','fnc f(int a,int b):int{return a+b+a;} fnc main():int{return f(2,3);}']){
  const unit='logical/日本😀/'+good,input=join(d,'fixture.atto'),out=join(d,'facts.jsonl');
  writeFileSync(input,source);
  const r=spawnSync(resolve(bin),['--check',input,'--index',out,'--index-unit',unit],{encoding:'utf8',timeout:30000});assert.equal(r.status,0,r.stderr);
  assert.equal(a.compile(stage(source,'')[0]),0);const before=bytes();
  assert.equal(a.compile_index_facts_v1(...stage(source,unit)),0);assert.deepEqual(bytes(),readFileSync(out));
  assert.equal(a.compile(stage(source,'')[0]),0);assert.deepEqual(bytes(),before);good++;
  for(const [s,u] of [[source,'../bad'],[source,''],['fnc main():int{return missing;}',unit],['\uFEFF'+source,unit],[source+'\0',unit]]){
   assert.equal(a.compile_index_facts_v1(...stage(source,unit)),0);
   assert.equal(a.compile_index_facts_v1(...stage(s,u)),1);assert.equal(a.result_length(),0);negative++;
  }
 }
 for(const lengths of [[-1,0],[0,-1],[65536,1],[2147483647,1]]){assert.equal(a.compile_index_facts_v1(...lengths),1);assert.equal(a.result_length(),0);negative++;}
 console.log('RESTORED_BROWSER_INDEX_PASS '+good+' '+negative);
}finally{rmSync(d,{recursive:true,force:true});}
