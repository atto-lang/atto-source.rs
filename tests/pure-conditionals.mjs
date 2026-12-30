import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {existsSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const data=JSON.parse(readFileSync(new URL('./fixtures/pure-conditionals-scalar-v1.json',import.meta.url)));
const work=mkdtempSync(join(tmpdir(),'atto-conditional-'));
const file=join(work,'input.atto'), out=join(work,'guest.wasm');
function compile(source, error){
  rmSync(out,{force:true});
  writeFileSync(file,source);
  const r=spawnSync(process.argv[2],[file,'-o',out],{encoding:'utf8',timeout:10000});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  if(error){
    assert.notEqual(r.status,0,source);
    assert.equal(existsSync(out),false);
    assert.match(r.stderr,error);
    return;
  }
  assert.equal(r.status,0,source+' '+r.stderr);
  const bytes=readFileSync(out);
  assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  return new WebAssembly.Instance(mod).exports;
}
try{
  let count=0;
  for(const {source,expected} of data.cases){
    for(const [i,x] of data.inputs.entries()){
      const guest=compile(source.replace('pub fnc main(', 'fnc probe(')+
        ' pub fnc main():int{return probe('+x+');}');
      if(expected[i]==='checked_overflow'){
        assert.throws(()=>guest.main(),WebAssembly.RuntimeError);
        assert.equal(guest.panic_code.value,1);
      }else assert.equal(guest.main(),BigInt(expected[i]));
      count++;
    }
  }
  assert.equal(count,396);
  for(const body of ['if false do return 0; elif true do return 42; else do return 3; fi',
      'if false do else do ifnot false then return 42; else return 1; fi fi return 0;',
      'if false do else do\nif true do return 42; else return 0; fi fi return 1;']){
    assert.equal(compile('pub fnc main():int{'+body+'}').main(),42n);
  }
  const defs='fnc unknown(int x):int{return x;} ';
  for(const expr of ['if true then 1 else unknown(3) fi',
      'if true then 1 elif unknown(2) eq 2 then 2 else 0 fi',
      'if false then unknown(3); 2 else 1 fi']){
    compile(defs+'pub fnc main():int{return '+expr+';}',/E_IF_EFFECT/);
  }
  console.log('396 Wasm results, 3 imperative branches and 3 effect controls passed');
}finally{rmSync(work,{recursive:true,force:true});}
