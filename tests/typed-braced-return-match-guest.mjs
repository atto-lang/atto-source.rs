import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'typed-braced-match-'));
async function compile(source,id){
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
}
const choose = `fnc choose(bool outer, bool inner): int {
 return match<int> outer over
 on true -> { val int base = 40; if inner { return base+2; } else { return base+3; } }
 on false -> 7 end;
}`;
const positives = [
 [choose+' pub fnc main(): int { return choose(true, true); }',42n],
 [choose+' pub fnc main(): int { return choose(true, false); }',43n],
 [choose+' pub fnc main(): int { return choose(false, true); }',7n],
 [`pub fnc main(): int { return match<int> true over on true -> { return 42; } on false -> { return 7; } end; }`,42n],
 [`pub fnc main(): int { return match<int> 1 over on 1 -> { return 42; } on _ -> 7 end; }`,42n],
 [`fnc explode(int n): int { return n+1; } pub fnc main(): int { return match<int> false over on true -> { return explode(9223372036854775807); } on false -> 42 end; }`,42n]
];
const wrap = body => 'pub fnc main(): int { return match<int> true over on true -> { '+body+' } on false -> 7 end; }';
const negatives = [
 [wrap(''),'E_RETURN'],
 [wrap('return;'),'E_RETURN'],
 [wrap('val int x = 4;'),'E_RETURN'],
 [wrap('if true { return 42; }'),'E_RETURN'],
 [wrap('return 1; return 42;'),'E_RETURN'],
 [wrap('return false;'),'E_TYPE'],
 [wrap('if true { return 42; } else { return false; }'),'E_TYPE'],
 [wrap('let int x = 42; return x;'),'E_RETURN'],
 ['pub fnc main(): int { return match<int> true over on true -> { return 42; } end; }','E_MATCH']
];
try {
 for(const [i,[source,expected]] of positives.entries()){
   const {r,out}=await compile(source,'p'+i);
   assert.equal(r.status,0,r.stderr);
   const bytes=await readFile(out);
   assert.ok(WebAssembly.validate(bytes));
   const mod=await WebAssembly.compile(bytes);
   assert.deepEqual(WebAssembly.Module.imports(mod),[]);
   const instance=await WebAssembly.instantiate(mod,{});
   assert.equal(instance.exports.main(),expected,source);
   assert.equal(instance.exports.panic_code.value,0);
 }
 for(const [i,[source,diagnostic]] of negatives.entries()){
   const {r,out}=await compile(source,'n'+i);
   assert.equal(r.status,1,r.stderr);
   assert.ok(r.stderr.includes(diagnostic),r.stderr);
   await assert.rejects(access(out));
 }
 console.log('TYPED_BRACED_MATCH_GUEST_PASS positives=6 negatives=9');
} finally {await rm(dir,{recursive:true,force:true});}
