// Independently authored synthetic arithmetic fixture; no private ML tree transfer.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const cli=fileURLToPath(new URL('../target/debug/attoc',import.meta.url));
const work=await mkdtemp(join(tmpdir(),'atto-fed-scalar-'));
try {
 let count=0;
 const cases=[[1,4,3,-4,2,2],[16,32767,16,32767,16,32767],[16,-32767,16,-32767,16,-32767],[1,0,8,0,16,0],[2,-1,3,4,5,-2]];
 for(const [a,x,b,y,c,z] of cases){
  const source='pub fnc main(): int { val int a = '+a+'; val int x = '+x+'; val int b = '+b+'; val int y = '+y+'; val int c = '+c+'; val int z = '+z+'; return a * x + b * y + c * z; }';
  const input=join(work,'guest.atto'), output=join(work,'guest.wasm');
  await writeFile(input,source);await rm(output,{force:true});
  const r=spawnSync(cli,[input,'-o',output],{encoding:'utf8',timeout:30000});
  assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,0,r.stderr);
  const bytes=await readFile(output);assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const instance=new WebAssembly.Instance(mod,{});
  assert.equal(instance.exports.main(),BigInt(a)*BigInt(x)+BigInt(b)*BigInt(y)+BigInt(c)*BigInt(z));
  if(instance.exports.panic_code)assert.equal(instance.exports.panic_code.value,0);
  count++;
 }
 console.log('FEDERATED_SCALAR_RUST_WASM_EXECUTED='+count);
}finally{await rm(work,{recursive:true,force:true})}
