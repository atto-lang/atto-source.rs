// Actual Rust attoc -> guest Wasm; test every observed slot independently.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const cli=process.env.ATTOC||fileURLToPath(new URL('../target/debug/attoc',import.meta.url));
const work=await mkdtemp(join(tmpdir(),'atto-static-array-'));
const input=join(work,'guest.atto'), output=join(work,'guest.wasm');
function invoke(args) {
  const r=spawnSync(cli,args,{encoding:'utf8',timeout:30000});
  assert.ifError(r.error); assert.equal(r.signal,null); return r;
}
async function pass(source,expected) {
  await writeFile(input,source); await rm(output,{force:true});
  const r=invoke([input,'-o',output]); assert.equal(r.status,0,r.stderr);
  const bytes=await readFile(output); assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const instance=new WebAssembly.Instance(mod,{});
  assert.equal(instance.exports.main(),expected);
  if(instance.exports.panic_code) assert.equal(instance.exports.panic_code.value,0);
}
async function reject(source,diagnostic) {
  await writeFile(input,source); await rm(output,{force:true});
  const r=invoke([input,'-o',output]); assert.equal(r.status,1,r.stderr);
  assert.ok(r.stderr.includes(diagnostic),r.stderr);
  await assert.rejects(readFile(output),{code:'ENOENT'});
}
try {
  let positive=0,negative=0;
  for(let length=1;length<=8;length++){
    const initial=Array.from({length},(_,i)=>BigInt(i*17+3));
    for(let target=0;target<length;target++){
      const values=initial.slice();values[target]=-9007199254740993n;
      for(let observed=0;observed<length;observed++){
        await pass('pub fnc main(): int { val Array<int> slots = ['+initial.join(',')+']; slots['+target+'] = 1; slots['+target+'] = -9007199254740993; return slots['+observed+']; }',values[observed]);
        positive++;
      }
    }
  }
  await pass('pub fnc main(): int { val Array<int> slots = []; return 42; }',42n);positive++;
  await pass('pub fnc main(): int { val Array<int> slots = [-9223372036854775808]; return slots[0]; }',-9223372036854775808n);positive++;
  for(const i of ['-1','3','2147483648','4294967296','-4294967296','-9223372036854775808','9223372036854775807']){
    for(const tail of ['slots['+i+'] = 42; return 0;', 'return slots['+i+'];']){
      await reject('pub fnc main(): int { val Array<int> slots = [11,22,33]; '+tail+' }','E_LAYOUT_BOUNDS');negative++;
    }
  }
  assert.equal(positive,206);assert.equal(negative,14);
  console.log('RUST_STATIC_ARRAY_GUEST_PASS positive='+positive+' negative_no_artifact='+negative);
}finally{await rm(work,{recursive:true,force:true});}
