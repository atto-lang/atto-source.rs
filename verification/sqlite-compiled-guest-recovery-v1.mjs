// Actual compiler-generated Wasm and Node SQLite host recovery witness.
// No private source export, production durable-actor or power-loss claim.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {pathToFileURL,fileURLToPath} from 'node:url';
import {DatabaseSync} from 'node:sqlite';

const self=fileURLToPath(import.meta.url);
const config=(path,incarnation=1n)=>({path,owner:{tenant:1n,actor:2n,incarnation,issuer:incarnation+2n},maxOperations:4,maxBytes:64});
async function admission(provider){
  return (await import(pathToFileURL(join(provider,'runtime/sqlite-guest-admission-v1.node.mjs')).href)).admitSqliteGuest;
}
function inspect(path){
  const db=new DatabaseSync(path,{readOnly:true});
  try{
    db.exec('BEGIN');
    const records=db.prepare('SELECT k,v,hex(b) AS payload FROM records ORDER BY k').all().map(r=>[r.k,r.v,r.payload]);
    const receipts=db.prepare('SELECT seq,id,k,expected,hex(d) AS digest,hex(b) AS payload FROM receipts ORDER BY seq').all().map(r=>[r.seq,r.id,r.k,r.expected,r.digest,r.payload]);
    const integrity=db.prepare('PRAGMA integrity_check').get().integrity_check;
    return {records,receipts,integrity};
  }finally{db.close();}
}
function ddl(path,sql){const db=new DatabaseSync(path);try{db.exec(sql);}finally{db.close();}}

if(process.argv[2]==='child'){
  const [, , ,provider,wasm,path,phase]=process.argv;
  assert.ok(phase==='before-call'||phase==='after-return');
  const admit=await admission(provider), cap={};
  const g=admit(readFileSync(wasm),cap,cap,config(path));
  if(phase==='after-return') assert.equal(g.instance.exports.main(),0);
  // SIGKILL cannot run revoke/close or JS cleanup; parent checks durable state.
  process.kill(process.pid,'SIGKILL');
  throw new Error('SIGKILL unexpectedly returned');
}else{
  assert.equal(process.argv.length,5,'usage: node witness.mjs attoc provider fixture');
  const [compiler,provider,fixture]=process.argv.slice(2).map(p=>resolve(p));
  const admit=await admission(provider), cap={};
  const tmp=mkdtempSync(join(tmpdir(),'atto-guest-recovery-'));
  let checks=0;
  const eq=(a,b)=>{checks++;assert.deepEqual(a,b);};
  const input=readFileSync(fixture,'utf8');
  const changed=input.replace('"hello"','"world"');
  assert.notEqual(input,changed);
  function compile(source,label){
    const src=join(tmp,label+'.atto'),wasm=join(tmp,label+'.wasm');
    writeFileSync(src,source,{flag:'wx'});
    const p=spawnSync(compiler,['--sqlite-mutation-guest-v1','--grant=SQLITE_DISK','--grant=FILESYSTEM_WRITE',src,'-o',wasm],{encoding:'utf8',timeout:15000});
    assert.ifError(p.error);eq(p.status,0);eq(p.signal,null);
    const bytes=readFileSync(wasm);eq(WebAssembly.validate(bytes),true);
    return {wasm,bytes};
  }
  const empty={records:[],receipts:[],integrity:'ok'};
  const committed={records:[['key',1,'68656C6C6F']],receipts:[[1,'op','key',0,'00'.repeat(32),'68656C6C6F']],integrity:'ok'};
  try{
    const original=compile(input,'original'),collision=compile(changed,'collision');
    for(const phase of ['before-call','after-return']){
      const path=join(tmp,phase+'.db');
      const p=spawnSync(process.execPath,[self,'child',provider,original.wasm,path,phase],{encoding:'utf8',timeout:20000});
      assert.ifError(p.error);eq(p.signal,'SIGKILL');eq(p.status,null);
      eq(inspect(path),phase==='before-call'?empty:committed);
      const g=admit(original.bytes,cap,cap,config(path,2n));
      try{
        eq(g.instance.exports.main(),phase==='before-call'?0:1);
        eq(g.instance.exports.main(),1);
        eq(inspect(path),committed);
        const next=admit(collision.bytes,cap,cap,config(path,3n));
        try{
          eq(g.instance.exports.main(),10); // persistent owner fence before replay
          eq(next.instance.exports.main(),3); // changed request collides
          eq(inspect(path),committed);
        }finally{next.revoke();}
      }finally{g.revoke();}
      eq(g.instance.exports.main(),4); // revoked capability
    }
    const path=join(tmp,'rollback.db');
    const g=admit(original.bytes,cap,cap,config(path));
    try{
      ddl(path,"CREATE TRIGGER reject_receipt BEFORE INSERT ON receipts BEGIN SELECT RAISE(ABORT,'injected rollback'); END;");
      eq(g.instance.exports.main(),11);
      eq(inspect(path),empty);
      ddl(path,'DROP TRIGGER reject_receipt');
      eq(g.instance.exports.main(),0);
      eq(inspect(path),committed);
    }finally{g.revoke();}
    console.log('PASS compiler-generated SQLite guest recovery: '+checks+' assertions, two actual SIGKILL boundaries, transaction rollback and fenced replay');
  }finally{rmSync(tmp,{recursive:true,force:true});}
}
