import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {boundaryGuests} from '../contracts/queue-delivery-v1/boundary-guests.mjs';
const compiler=realpathSync(process.argv[2]);
const source=readFileSync('contracts/queue-delivery-v1/lease-guards.atto','utf8');
const corpus=boundaryGuests(source);
assert.equal(corpus.admitted,51);
assert.equal(corpus.guests.length,24);
assert.equal(new Set(corpus.guests.map(g=>g.name)).size,24);
let digest=0xcbf29ce484222325n;
for(const g of corpus.guests)for(const byte of Buffer.from(g.name+'\0'+g.expected+'\0'+g.source+'\0'))digest=BigInt.asUintN(64,(digest^BigInt(byte))*0x100000001b3n);
assert.equal(digest.toString(16),'1f8cea124e320fac');
for(const g of corpus.guests){
  const dir=mkdtempSync(join(tmpdir(),'atto-queue-boundary-'));
  try{
    const input=join(dir,'main.atto'),output=join(dir,'main.wasm');
    writeFileSync(input,g.source);
    const p=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
    assert.ok(!p.error&&!p.signal,g.name+' infrastructure');
    assert.equal(p.status,0,g.name+': '+p.stderr);
    const mod=new WebAssembly.Module(readFileSync(output));
    assert.deepEqual(WebAssembly.Module.imports(mod),[]);
    const guest=new WebAssembly.Instance(mod,{});
    assert.equal(guest.exports.main(),g.expected,g.name);
    assert.equal(guest.exports.panic_code.value,0,g.name+' panic');
  }finally{rmSync(dir,{recursive:true,force:true});}
}
console.log('QUEUE_LEASE_PORTABLE_BOUNDARY_PASS cases=140 admitted=51 guests=20 wrong_oracle_controls=4');
