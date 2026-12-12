// Independent capability census, NOT a substitute for unchanged recovery corpus parity.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const cli = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const cases = [
  ['void-main', 'pub fnc main(): void { return; }', '', undefined],
  ['scalar-selector', 'fnc selector(): int { return -1; } pub fnc main(): int { return selector(); }', '', -1n],
  ['scalar-catch-finally', 'pub fnc main(): int { try { throw Error("x"); } catch (Error e) { stdio.println("caught"); } finally { stdio.println("finally"); } return 42; }', 'caught\nfinally\n', 42n],
  ['untyped-literal', 'pub fnc main(): int { val slots = [11,22,33]; return 42; }', '', 42n],
  ['typed-literal', 'pub fnc main(): int { val Array<int> slots = [11,22,33]; return 42; }', '', 42n],
  ['static-read', 'pub fnc main(): int { val Array<int> slots = [11,22,33]; return slots[1]; }', '', 22n],
  ['dynamic-read', 'fnc selector(): int { return 1; } pub fnc main(): int { val Array<int> slots = [11,22,33]; val int i = selector(); return slots[i]; }', '', 22n],
  ['static-write', 'pub fnc main(): int { val Array<int> slots = [11,22,33]; slots[1] = 42; return slots[1]; }', '', 42n],
  ['dynamic-write', 'fnc selector(): int { return 1; } pub fnc main(): int { val Array<int> slots = [11,22,33]; val int i = selector(); slots[i] = 42; return slots[1]; }', '', 42n],
];
function invoke(args) {
  const r = spawnSync(cli,args,{encoding:'utf8',timeout:30000,maxBuffer:1048576});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  return r;
}
function execute(bytes) {
  assert.ok(WebAssembly.validate(bytes));
  const module = new WebAssembly.Module(bytes);
  let stdout='', memory;
  const decoder=new TextDecoder('utf-8',{fatal:true});
  const imports={print_i64:v=>{stdout+=String(v)},print_bool:v=>{stdout+=v?'true':'false'},
    print_f64:v=>{stdout+=String(v)},print_str:(p,n)=>{stdout+=decoder.decode(new Uint8Array(memory.buffer,p,n))},
    print_newline:()=>{stdout+='\n'}};
  for(const entry of WebAssembly.Module.imports(module)){
    assert.equal(entry.module,'atto');
    assert.equal(entry.kind,'function');
    assert.ok(Object.hasOwn(imports,entry.name));
  }
  const instance=new WebAssembly.Instance(module,{atto:imports});
  memory=instance.exports.memory;
  const result=instance.exports.main();
  if(instance.exports.panic_code) assert.equal(instance.exports.panic_code.value,0);
  return {result,stdout};
}
const work=await mkdtemp(join(tmpdir(),'atto-index-census-'));
try{
  let pass=0,admission=0,codegen=0,runtime=0;
  for(const [name,source,stdout,result] of cases){
    const input=join(work,name+'.atto'), output=join(work,name+'.wasm');
    await writeFile(input,source);
    const checked=invoke(['--check',input]);
    if(checked.status!==0){
      assert.equal(checked.status,1);
      assert.ok(checked.stderr.trim());
      admission++;
      console.log(JSON.stringify({name,status:'ADMISSION_REJECTED',diagnostic:checked.stderr.trim()}));
      continue;
    }
    const built=invoke([input,'-o',output]);
    if(built.status!==0){
      codegen++;
      console.log(JSON.stringify({name,status:'CODEGEN_FAILURE',diagnostic:built.stderr.trim()}));
      continue;
    }
    try{
      const actual=execute(await readFile(output));
      assert.equal(actual.stdout,stdout);
      // Some existing Wasm profiles encode void as an i64 zero; this
      // probe checks termination/stdout only for the void-main case.
      if(result!==undefined) assert.equal(actual.result,result);
      pass++;
      console.log(JSON.stringify({name,status:'EXECUTED_PASS'}));
    }catch(e){
      runtime++;
      console.log(JSON.stringify({name,status:'RUNTIME_OR_TRACE_FAILURE',diagnostic:String(e)}));
    }
  }
  assert.equal(pass+admission+codegen+runtime,cases.length);
  console.log('RUST_INDEX_CAPABILITY_CENSUS total=9 pass='+pass+' admission_rejected='+admission+' codegen_failure='+codegen+' runtime_failure='+runtime);
  // Inventory completion does not mean semantic parity; separate strict gate remains mandatory.
}finally{await rm(work,{recursive:true,force:true});}
