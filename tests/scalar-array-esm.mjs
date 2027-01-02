// Execute ordinary checked source on both targets and compare complete
// memories, including capacity changes, relocated buffers and failure paths.
import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,writeFileSync,rmSync,existsSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {tmpdir} from 'node:os';
import {pathToFileURL} from 'node:url';
import {spawnSync} from 'node:child_process';

const dir=mkdtempSync(join(tmpdir(),'atto-array-targets-'));
const compiler=resolve(process.argv[2] || 'target/debug/attoc');
let programs=0;
function compile(source,esm,reject){
  const input=join(dir,'array.atto'), file=join(dir,programs+(esm?'.mjs':'.wasm'));
  writeFileSync(input,source);
  rmSync(file,{force:true});
  const p=spawnSync(compiler,[input,'-o',file,...(esm?['--emit=js']:[])],{encoding:'utf8',timeout:30000});
  assert.ifError(p.error);
  assert.equal(p.signal,null);
  if(reject){
    assert.notEqual(p.status,0);
    assert.match(p.stderr,reject);
    assert.ok(!existsSync(file));
    return;
  }
  assert.equal(p.status,0,p.stderr);
  return file;
}
async function check(source,want,code=0){
  programs++;
  const wasm=compile(source,false);
  const esm=compile(source,true);
  const js=await import(pathToFileURL(esm).href);
  const mod=new WebAssembly.Module(readFileSync(wasm));
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const a=new WebAssembly.Instance(mod).exports,b=js.instantiate().exports;
  if(code){
    assert.throws(()=>a.main(),WebAssembly.RuntimeError);
    assert.throws(()=>b.main(),new RegExp('E_PANIC:'+code+'$'));
  }else{
    assert.equal(a.main(),want);
    assert.equal(b.main(),want);
  }
  assert.equal(a.panic_code.value,code);
  assert.equal(b.panic_code.value,code);
  assert.ok(Buffer.from(a.memory.buffer).equals(Buffer.from(b.memory.buffer)), 'heap mismatch in case '+programs);
}
try{
  await check(`pub fnc main(): int {
    val Array<float> a = [-0.0, 1.25];
    val Array<float> b = new Array<float>();
    for (let int i = 0; i < 100; set i <- i + 1) { b.add(a[1]); a.add(0.5); }
    val c = copy! a;
    c[1] = -7.0;
    if c[1] neq -7.0 || a[1] neq 1.25 || b[99] neq 1.25 do return 0; fi
    return a.size + c.size + b.size;
  }`,304n);
  await check(`pub fnc main(): int {
    val Array<float> f = [2.0, -3.0]; f[1] = f[0] * f[1];
    if f[1] eq -6.0 do return 42; fi return 0;
  }`,42n);
  await check(`pub fnc main(): int {
    val Array<bool> flags = [false, true];
    val Array<string> labels = ["left", "right"];
    flags[0] = flags[1];
    if flags[0] && labels[1] eq "right" do return 42; fi return 1;
  }`,42n);
  await check(`fnc unwrap(Option<int> o): int {
    return match<int> o over on Some(x) -> x, on None -> -1 end;
  }
  pub fnc main(): int {
    val Array<int> v = [43]; return unwrap(v.get_copy(0)) + unwrap(v.get_copy(-1));
  }`,42n);
  for(const i of ['-1','1','4294967296','9223372036854775807','(-9223372036854775807 - 1)']){
    for(const operation of ['a[i] = 3.0;','if a[i] eq 1.0 do return 1; fi','if a.get(i) eq 1.0 do return 1; fi'])
      await check('pub fnc main(): int { let int i = '+i+'; val Array<float> a = [1.0]; '+operation+' return 0; }',null,10);
  }
  await check(`pub fnc main(): int {
    val x = new Array<float>();
    for (let int i = 0; i < 131073; set i <- i + 1) { x.add(2.0); }
    return x.size;
  }`,null,3);
  for(const esm of [false,true]){
    compile('pub fnc main(): int { let a = [1.0]; let b = a; return a.size + b.size; }',esm,/E_MOVED/);
    compile('fnc f(mut Array<float> a, Array<float> b): void { a[0] = b[0]; } pub fnc main(): int { val a = [1.0]; f(borrow! a,a); return 0; }',esm,/E_BORROW/);
  }
  console.log('ARRAY_ESM_PASS programs='+programs+' diagnostics=4');
}finally{rmSync(dir,{recursive:true,force:true});}
