import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'nominal-switch-'));
async function compile(source,id){
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
}
const declarations='define enum Color as Red Green Blue end define enum Other as Red Green Blue end ';
const wrap=(body)=>declarations+'pub fnc main(): int { '+body+' }';
const select=(value,arms)=>wrap('return switch<int> Color.'+value+' over '+arms+' end;');
const positives=[
 [select('Red','case Color.Red -> 42, case Color.Green -> 7, case Color.Blue -> 8'),42n],
 [select('Green','case Color.Red -> 7, case Color.Green -> { return 42; } case Color.Blue -> 8'),42n],
 [select('Blue','case Color.Red -> 7, case Color.Green -> 8, case Color.Blue -> 42'),42n],
 [select('Green','case Color.Green when false -> 7, case Color.Green -> 42, default -> 0'),42n],
 [select('Blue','case Color.Red -> 7, default -> 42'),42n],
 [wrap('return match<int> Color.Green over on Color.Red -> 7, on Color.Green -> { return 42; } on Color.Blue -> 8 end;'),42n]
];
const negatives=[
 [select('Red','case Other.Red -> 42, default -> 7'),'E_TYPE'],
 [select('Red','case Color.Red -> 42, case Color.Green -> 7'),'E_MATCH'],
 [select('Red','case Color.Red when true -> 42, case Color.Green -> 7, case Color.Blue -> 8'),'E_MATCH'],
 [select('Red','case Color.Red -> 42, case Color.Red -> 7, default -> 8'),'E_MATCH'],
 [select('Red','case Color.Red -> { return false; } default -> 42'),'E_TYPE'],
 [select('Red','case 0 -> 42, default -> 7'),'E_TYPE'],
 [select('Red','case Color.Missing -> 42, default -> 7'),'E_UNBOUND']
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
 console.log('NOMINAL_TYPED_DISPATCH_PASS positives=6 negatives=7');
} finally {await rm(dir,{recursive:true,force:true});}
