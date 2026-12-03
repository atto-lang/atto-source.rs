import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'match-defer-'));
async function compile(source,id){
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
}
const choose=`fnc choose(bool outer,bool inner): int {
 val int result = match outer over
 on true -> {
   defer stdio.stdout.write("O");
   val int nested = match inner over
     on true -> { defer stdio.stdout.write("I"); return 4; }
     on false -> { defer stdio.stdout.write("F"); return 7; }
   end;
   defer process.stdout.write("J");
   return nested * 10 + 2;
 }
 on false -> { return 3; }
 end;
 stdio.stdout.write("K");
 return result;
}`;
const positives=[
 [choose+' pub fnc main(): int { return choose(true,true); }',42n,'IJOK'],
 [choose+' pub fnc main(): int { return choose(true,false); }',72n,'FJOK'],
 [choose+' pub fnc main(): int { return choose(false,true); }',3n,'K'],
 [`pub fnc main(): int {
 val int x = match true over on true -> {
   defer stdio.stdout.write("A");
   defer stdio.stdout.write("B");
   val int y = match true over on true -> { defer stdio.stdout.write("C"); return 40; } on false -> 0 end;
   defer stdio.stdout.write("D");
   return y+2;
 } on false -> 0 end;
 stdio.stdout.write("K"); return x;
 }`,42n,'CDBAK'],
 [`fnc fail(): int { throw Error("failure"); }
 pub fnc main(): int {
 try {
 val int x = match true over on true -> {
   defer stdio.stdout.write("A");
   val int y = match true over on true -> { defer stdio.stdout.write("B"); return fail(); } on false -> 0 end;
   defer stdio.stdout.write("X");
   return y;
 } on false -> 0 end;
 return x;
 } catch (Error e) { stdio.stdout.write("C"); return 42; }
 }`,42n,'BAC']
];
const wrap=body=>'pub fnc main(): int { val int x = match true over on true -> { '+body+' } on false -> { return 3; } end; return x; }';
const negatives=[
 [wrap('defer { return 42; }; return 7;'),'E_MATCH_VALUE'],
 [wrap('defer { stdio.print(7); }; return 7;'),'E_MATCH_VALUE'],
 [wrap('val int stdio = 1; defer stdio.stdout.write("A"); return 7;'),'E_IO_SHADOW'],
 [wrap('defer stdio.stdout.write("A"); val int y = match true over on true -> 7 end; return y;'),'E_MATCH'],
 [wrap('defer stdio.stdout.write("A"); return false;'),'E_TYPE'],
 [wrap('defer stdio.stdout.write("A"); '.repeat(9)+'return 7;'),'E_MATCH_VALUE']
];
try {
 for(const [i,[source,expected,trace]] of positives.entries()){
   const {r,out}=await compile(source,'p'+i);
   assert.equal(r.status,0,r.stderr);
   const bytes=await readFile(out);
   assert.ok(WebAssembly.validate(bytes));
   const mod=await WebAssembly.compile(bytes);
   assert.deepEqual(WebAssembly.Module.imports(mod),[{module:'atto',name:'print_str',kind:'function'}]);
   let instance,actual='';
   instance=await WebAssembly.instantiate(mod,{atto:{print_str:(ptr,len)=>{
     actual+=new TextDecoder('utf-8',{fatal:true}).decode(new Uint8Array(instance.exports.memory.buffer,ptr,len));
   }}});
   assert.equal(instance.exports.main(),expected,source);
   assert.equal(actual,trace,source);
   assert.equal(instance.exports.panic_code.value,0);
 }
 for(const [i,[source,diagnostic]] of negatives.entries()){
   const {r,out}=await compile(source,'n'+i);
   assert.equal(r.status,1,r.stderr);
   assert.ok(r.stderr.includes(diagnostic),r.stderr);
   await assert.rejects(access(out));
 }
 console.log('CLOSED_MATCH_LITERAL_DEFER_PASS positives=5 negatives=6');
} finally {await rm(dir,{recursive:true,force:true});}
