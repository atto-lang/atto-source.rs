import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'typed-switch-'));
async function compile(source,id){
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
}
const positives = [
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> 42, default -> 7 end; }',42n],
 ['pub fnc main(): int { return switch<int> 2 over case 1 -> 7, default -> { return 42; } end; }',42n],
 ['pub fnc main(): int { return switch<int> true over case true -> { return 42; } case false -> 7 end; }',42n],
 ['pub fnc main(): int { return switch<int> -1 over case -1 -> 42, default -> 7 end; }',42n],
 ['pub fnc main(): int { return switch<int> -9223372036854775808 over case -9223372036854775808 -> 42, default -> 7 end; }',42n],
 ['pub fnc main(): int { return switch<int> 1 over case 1 when false -> 7, default -> 42 end; }',42n],
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> { if true { return 42; } else { return 7; } } default -> 8 end; }',42n]
];
const negatives = [
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> 7, case 1 -> 8, default -> 42 end; }','E_MATCH'],
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> 7 end; }','E_MATCH'],
 ['pub fnc main(): int { return switch<int> true over case true when false -> 7, case false -> 42 end; }','E_MATCH'],
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> { return false; } default -> 42 end; }','E_TYPE'],
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> {} default -> 42 end; }','E_RETURN'],
 ['pub fnc main(): int { return switch<int> 1 over case 1 -> { return; } default -> 42 end; }','E_RETURN'],
 ['pub fnc main(): int { return switch<int> 1 over case name -> 7, default -> 42 end; }','E_UNSUPPORTED'],
 ['pub fnc main(): int { return switch 1 over case 1 -> 42, default -> 7 end; }','E_UNSUPPORTED']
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
 console.log('TYPED_SWITCH_GUEST_PASS positives=7 negatives=8');
} finally {await rm(dir,{recursive:true,force:true});}
