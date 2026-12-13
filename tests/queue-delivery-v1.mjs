import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=realpathSync(process.argv[2]);
const source=readFileSync('contracts/queue-delivery-v1/lease-guards.atto','utf8');
const pairs=[["if now < watermark { return 0; }","if now < 0 - 1 { return 0; }"],["if deadline > now { return 0; }","if deadline > now + 1 { return 0; }"],["if now < deadline {","if now < deadline + 1 {"],["if token eq epoch {","if token > 0 {"],["if deadline < proposed { return 1; }","if deadline < proposed + 1 { return 1; }"]];
const cases=[['base',source,42n]];
for(const [i,[needle,replacement]] of pairs.entries()){
 assert.equal(source.split(needle).length,2);
 cases.push(['mutant-'+i,source.replace(needle,replacement),1n]);
}
for(const [name,text,expected] of cases){
 const dir=mkdtempSync(join(tmpdir(),'atto-queue-'));
 try{
  const input=join(dir,'main.atto'),output=join(dir,'main.wasm');
  writeFileSync(input,text);
  const p=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
  assert.ok(!p.error&&!p.signal,name+' infrastructure');
  assert.equal(p.status,0,p.stderr);
  const mod=new WebAssembly.Module(readFileSync(output));
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const guest=new WebAssembly.Instance(mod,{});
  assert.equal(guest.exports.main(),expected,name);
  assert.equal(guest.exports.panic_code.value,0);
 }finally{rmSync(dir,{recursive:true,force:true});}
}
console.log('QUEUE_DELIVERY_SCALAR_PASS cases=27 mutants=5');
