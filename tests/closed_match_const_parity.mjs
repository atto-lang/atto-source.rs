import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler required');
const dir=await mkdtemp(join(tmpdir(),'match-const-'));
const wrap=(left,right,flag)=>`fnc choose(bool flag): int {
 val int result = match flag over
 on true -> { ${left} }
 on false -> { ${right} }
 end;
 return result;
 } pub fnc main(): int { return choose(${flag}); }`;
const positives=[
 [wrap('val int local = 7; return local;','const int local = 9; return local;',true),7n],
 [wrap('val int local = 7; return local;','const int local = 9; return local;',false),9n],
 [wrap('const int local = 40; return local + 2;','return 0;',true),42n],
 [wrap('int local = 42; return local;','return 0;',true),42n]
];
const negatives=[
 [wrap('let int local = 7; return local;','return 0;',true),'E_MATCH_VALUE'],
 [wrap('const bool local = true; return local;','return 0;',true),'E_MATCH_VALUE'],
 [wrap('const local = 7; return local;','return 0;',true),'E_MATCH_VALUE'],
 [wrap('const int local = true; return local;','return 0;',true),'E_TYPE']
];
try {
 for(const [i,[source,expected]] of positives.entries()){
  const src=join(dir,'p'+i+'.atto'),out=join(dir,'p'+i+'.wasm');
  await writeFile(src,source);
  const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
  assert.ifError(r.error);assert.equal(r.status,0,r.stderr);
  const bytes=await readFile(out);assert.ok(WebAssembly.validate(bytes));
  const mod=await WebAssembly.compile(bytes);
  const imports={};
  for(const item of WebAssembly.Module.imports(mod)){
   assert.equal(item.kind,'function');(imports[item.module]??={})[item.name]=()=>{throw Error('unexpected host call')};
  }
  const guest=await WebAssembly.instantiate(mod,imports);
  assert.equal(guest.exports.main(),expected);assert.equal(guest.exports.panic_code.value,0);
 }
 for(const [i,[source,diagnostic]] of negatives.entries()){
  const src=join(dir,'n'+i+'.atto'),out=join(dir,'n'+i+'.wasm');
  await writeFile(src,source);
  const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
  assert.ifError(r.error);assert.equal(r.status,1,r.stderr);assert.ok(r.stderr.includes(diagnostic),r.stderr);
  await assert.rejects(access(out),{code:'ENOENT'});
 }
 console.log('CLOSED_MATCH_CONST_PARITY_PASS positives=4 negatives=4');
} finally {await rm(dir,{recursive:true,force:true});}
