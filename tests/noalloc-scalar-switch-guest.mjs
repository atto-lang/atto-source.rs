// Actual attoc -> memoryless Wasm -> repeated guest dispatch. Not host GC evidence.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtemp,writeFile,readFile,stat,rm} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const dir=await mkdtemp(join(tmpdir(),'atto-noalloc-switch-'));
const compiler=process.env.ATTOC??'target/debug/attoc';
const src=`@noalloc
@nocopy
fnc classify(int v): int {
  do switch v over
    case 7, 8: return 2;
    case v < 5: return 8;
    default: return 32;
  end;
}
pub fnc main(): int { return classify(7) | classify(4) | classify(5); }`;
function sections(bytes){
  assert.deepEqual([...bytes.subarray(0,8)],[0,97,115,109,1,0,0,0]);
  let p=8;const ids=[];
  while(p<bytes.length){
    const id=bytes[p++];ids.push(id);
    let size=0,shift=0,b;
    do{assert(p<bytes.length&&shift<=28);b=bytes[p++];size+=(b&127)*2**shift;shift+=7;}while(b&128);
    assert(size<=bytes.length-p);p+=size;
  }
  assert.equal(p,bytes.length);
  return ids;
}
try{
  const input=join(dir,'input.atto'), output=join(dir,'guest.wasm');
  await writeFile(input,src);
  let r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
  assert.equal(r.status,0,r.stderr);
  const bytes=await readFile(output);
  const ids=sections(bytes);
  assert(ids.every(id=>[0,1,3,6,7,10].includes(id)),ids.join(','));
  assert(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  assert(!WebAssembly.Module.exports(mod).some(x=>x.kind==='memory'||x.kind==='table'));
  const guest=new WebAssembly.Instance(mod,{});
  let checksum=0n;
  for(let i=0;i<1000000;i++) checksum+=guest.exports.main();
  assert.equal(checksum,42000000n);
  assert.equal(guest.exports.panic_code.value,0);
  console.log('WASM_SWITCH_MEMORYLESS_PASS calls=1000000 dispatches=3000000 checksum='+checksum+' sections='+ids.join(','));
  for(const [bad,diagnostic] of [
    ['@noalloc\nfnc f(int x):int { do switch x over case 1: return Integer.div_trunc(x, 2); default: return 42; end; } pub fnc main():int { return f(1); }',/E_NOALLOC/],
    ['@noalloc\nfnc f(int x):int { do switch x over case 1: return f(x); default: return 42; end; } pub fnc main():int { return f(1); }',/E_NOALLOC/],
    ['@noalloc\npub fnc main():int { do switch 1 over case 1: return 42; default: return Integer.div_trunc(1, 0); end; }',/E_NOALLOC/]
  ]){
    await writeFile(input,bad);
    const out=join(dir,'rejected.wasm');
    r=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:30000});
    assert.equal(r.status,1,r.stderr);assert.match(r.stderr,diagnostic);
    await assert.rejects(stat(out),{code:'ENOENT'});
  }
  console.log('WASM_SWITCH_NOALLOC_NEGATIVES=3');
}finally{await rm(dir,{recursive:true,force:true});}
