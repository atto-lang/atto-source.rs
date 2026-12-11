import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'closed-match-'));
const compile=async (source,id)=>{
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
};
try {
 const positives=[
 ['pub fnc main(): int { val int chosen = match true over on true -> { val int local = 42; return local; } on false -> { return 7; } end; return chosen; }',42n],
 ['pub fnc main(): int { val chosen: int = match false over on true -> 7, on false -> 42 end; return chosen; }',42n],
 ['fnc choose(bool flag): int { val int local = 9; val int chosen = match flag over on true -> { val int local = 21; return local; } on false -> { val int local = 22; return local; } end; return chosen + local; } pub fnc main(): int { return choose(true) + choose(false); }',61n],
 ['fnc overflow(int n): int { return n + 1; } pub fnc main(): int { val int result = match false over on true -> { val int local = overflow(9223372036854775807); return local; } on false -> { return 42; } end; return result; }',42n],
 ['pub fnc main(): int { val int result = match 3 over on 3 when false -> 99, on 3 -> 42, on _ -> 0 end; return result; }',42n]
 ];
 for(const [i,[source,expected]] of positives.entries()){
  const {r,out}=await compile(source,'p'+i);
  assert.equal(r.status,0,r.stderr);
  const bytes=await readFile(out);
  assert.ok(WebAssembly.validate(bytes));
  const mod=await WebAssembly.compile(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const instance=await WebAssembly.instantiate(mod,{});
  assert.equal(instance.exports.main(),expected);
  assert.equal(instance.exports.panic_code.value,0);
 }
 const negatives=[
 ['pub fnc main(): int { val int chosen = match true over on true -> { return 42; } end; return chosen; }','E_MATCH'],
 ['pub fnc main(): int { val int chosen = match true over on true -> { return false; } on false -> { return 7; } end; return chosen; }','E_TYPE'],
 ['pub fnc main(): int { val int chosen = match true over on true -> { return 1; return 42; } on false -> { return 7; } end; return chosen; }','E_MATCH_VALUE'],
 ['pub fnc main(): int { val int chosen = match true over on true -> { let int local = 42; return local; } on false -> { return 7; } end; return chosen; }','E_MATCH_VALUE'],
 ['pub fnc main(): int { val int chosen = match true over on true -> { val int local = 42; } on false -> { return 7; } end; return chosen; }','E_RETURN'],
 ['pub fnc main(): int { val int chosen = match true over on true -> { val int local = 42; return local; } on false -> { return 7; } end; return local; }','E_UNBOUND']
 ];
 for(const [i,[source,diagnostic]] of negatives.entries()){
  const {r,out}=await compile(source,'n'+i);
  assert.equal(r.status,1,r.stderr);
  assert.ok(r.stderr.includes(diagnostic),r.stderr);
  await assert.rejects(access(out));
 }
 console.log('CLOSED_INT_MATCH_GUEST_PASS positives=5 negatives=6');
} finally {await rm(dir,{recursive:true,force:true});}
