import assert from 'node:assert/strict';
import {mkdtemp,writeFile,readFile,rm} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
const cli=process.env.ATTOC||fileURLToPath(new URL('../target/debug/attoc',import.meta.url));
const work=await mkdtemp(join(tmpdir(),'atto-dynamic-array-'));
const src=join(work,'guest.atto'),out=join(work,'guest.wasm');
async function run(index,values,tail,expected) {
  const source='fnc selector(): int { return '+index+'; } pub fnc main(): int { val Array<int> slots = ['+values.join(',')+']; val int i = selector(); '+tail+' }';
  await writeFile(src,source);await rm(out,{force:true});
  const r=spawnSync(cli,[src,'-o',out],{encoding:'utf8',timeout:30000});
  assert.ifError(r.error);assert.equal(r.status,0,r.stderr);
  const bytes=await readFile(out);assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const guest=new WebAssembly.Instance(mod,{});
  if(expected===null){
    assert.throws(()=>guest.exports.main(),WebAssembly.Exception);
    assert.equal(guest.exports.panic_code.value,0);
  }else{
    assert.equal(guest.exports.main(),expected);
    assert.equal(guest.exports.panic_code.value,0);
  }
}
try{
  let read=0,write=0,rejected=0;
  for(let n=1;n<=8;n++){
    const values=Array.from({length:n},(_,i)=>BigInt(i*17+3));
    for(let i=0;i<n;i++){
      await run(i,values,'return slots[i];',values[i]);read++;
      for(let j=0;j<n;j++){
        await run(i,values,'slots[i] = 1; slots[i] = -9007199254740993; return slots['+j+'];',i===j?-9007199254740993n:values[j]);write++;
      }
    }
  }
  for(const index of ['-1','3','2147483648','4294967296','-4294967296','-9223372036854775808','9223372036854775807']){
    for(const tail of ['return slots[i];','slots[i] = 42; return 0;']){
      await run(index,[11,22,33],tail,null);rejected++;
    }
  }
  for(const tail of ['return slots[i];','slots[i] = 42; return 0;']){
    await run(0,[],tail,null);rejected++;
  }
  assert.equal(read,36);assert.equal(write,204);assert.equal(rejected,16);
  console.log('RUST_DYNAMIC_ARRAY_GUEST_PASS read='+read+' write='+write+' ordinary_throw='+rejected);
}finally{await rm(work,{recursive:true,force:true});}
