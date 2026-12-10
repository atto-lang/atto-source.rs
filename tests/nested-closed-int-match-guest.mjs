import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm,access} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC;
assert.ok(compiler,'explicit compiler path required');
const dir=await mkdtemp(join(tmpdir(),'nested-closed-match-'));
async function compile(source,id){
 const src=join(dir,id+'.atto'),out=join(dir,id+'.wasm');
 await writeFile(src,source+'\n');
 const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000});
 assert.equal(r.error,undefined);
 return {r,out};
}
const choose=`fnc choose(bool outer, bool inner): int {
 val int result = match outer over
   on true -> {
     val int nested = match inner over
       on true -> { val int local = 4; return local; }
       on false -> { return 7; }
     end;
     val int after = nested * 10;
     return after + 2;
   }
   on false -> { return 3; }
 end;
 return result + 100;
}`;
const shadow=`fnc choose(bool flag): int {
 val int number = 8;
 val int result = match flag over
 on true -> {
   val int number = 4;
   val number2: int = match flag over
     on true -> { val int number = 2; return number; }
     on false -> { return 9; }
   end;
   return number * 10 + number2;
 }
 on false -> { return 7; }
 end;
 return number * 100 + result;
}`;
const positives=[
 [choose+' pub fnc main(): int { return choose(true, true); }',142n],
 [choose+' pub fnc main(): int { return choose(true, false); }',172n],
 [choose+' pub fnc main(): int { return choose(false, true); }',103n],
 [choose+' pub fnc main(): int { return choose(false, false); }',103n],
 [shadow+' pub fnc main(): int { return choose(true); }',842n],
 [shadow+' pub fnc main(): int { return choose(false); }',807n],
 [`pub fnc main(): int {
 val int x = match true over on true -> {
   val int a = match 1 over on 1 -> {
     val int b = match false over on true -> 99, on false -> 2 end;
     return b+1;
   } on _ -> { return 8; } end;
   val int c = match false over on true -> 9, on false -> 4 end;
   return a*10+c;
 } on false -> { return 0; } end;
 return x+100;
 }`,134n],
 [`fnc explode(int n): int { return n+1; }
 pub fnc main(): int {
 val int x = match false over on true -> {
   val int a = match true over on true -> explode(9223372036854775807), on false -> 0 end;
   return a;
 } on false -> { return 42; } end;
 return x;
 }`,42n]
];
const wrap=body=>'pub fnc main(): int { val int x = match true over on true -> { '+body+' } on false -> { return 3; } end; return x; }';
const negatives=[
 [wrap('val int y = match true over on true -> { return 42; } end; return y;'),'E_MATCH'],
 [wrap('val int y = match true over on true -> { return false; } on false -> { return 7; } end; return y;'),'E_TYPE'],
 [wrap('val int y = match true over on true -> { return 1; return 42; } on false -> { return 7; } end; return y;'),'E_MATCH_VALUE'],
 [wrap('match true over on true -> { return 42; } on false -> { return 7; } end return 9;'),'E_MATCH_VALUE'],
 [wrap('val int y = match true over on true -> { val int secret = 4; return secret; } on false -> { return 7; } end; return secret;'),'E_UNBOUND'],
 [wrap('val int y = match true over on true -> { let int local = 42; return local; } on false -> { return 7; } end; return y;'),'E_MATCH_VALUE'],
 [wrap('val int y = match true over on true -> { val int local = 42; } on false -> { return 7; } end; return y;'),'E_RETURN']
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
 console.log('NESTED_CLOSED_INT_MATCH_GUEST_PASS positives=8 negatives=7');
} finally {await rm(dir,{recursive:true,force:true});}
