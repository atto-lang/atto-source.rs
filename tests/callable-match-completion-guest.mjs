import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'untyped-result-path-'));
async function compile(source,id){
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
}
const positives = [
 ['pub fnc main(): int { return match 1 over on 1 -> { return 42; } on _ -> 0 end; }',42n],
 ['pub fnc main(): int { return match 1 over on 1 -> { val int n = 40; return n+2; } on _ -> 0 end; }',42n],
 ['pub fnc main(): int { return match true over on true -> { if true { return 42; } else { return 7; } } on false -> 0 end; }',42n],
 ['pub fnc main(): int { do match 1 over on 1 -> {} on _ -> { return 7; } end return 42; }',42n],
 ['pub fnc main(): int { do select { default: -> { return 42; } } return 99; }',42n]
];
const wrap=body=>'pub fnc main(): int { loop { return match 1 over on 1 -> { '+body+' } on _ -> { return 8; } end; } return 99; }';
const negatives = [
 [wrap(''),'E_RETURN'], [wrap('return;'),'E_RETURN'],
 [wrap('val int x = 42;'),'E_RETURN'],
 [wrap('break; return 42;'),'E_RETURN'],
 [wrap('continue; return 42;'),'E_RETURN'],
 [wrap('if true { break; } return 42;'),'E_RETURN'],
 [wrap('if true { return 42; }'),'E_RETURN'],
 [wrap('return 1; return 42;'),'E_RETURN']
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
 console.log('CALLABLE_MATCH_COMPLETION_PASS positives=5 negatives=8');
} finally {await rm(dir,{recursive:true,force:true});}
