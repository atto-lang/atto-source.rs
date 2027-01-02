import assert from 'node:assert/strict';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {pathToFileURL} from 'node:url';
import {DatabaseSync} from 'node:sqlite';
const [compiler,provider,fixture]=process.argv.slice(2).map(resolvePath=>resolve(resolvePath));
const {admitSqliteGuest}=await import(pathToFileURL(join(provider,'runtime/sqlite-guest-admission-v1.node.mjs')));
const tmp=mkdtempSync(join(tmpdir(),'atto-compiled-sqlite-')),cap={};
const input=readFileSync(fixture,'utf8');
let checks=0;
function eq(a,b){checks++;assert.deepEqual(a,b);}
function compile(source,grants,label,expected){
 const src=join(tmp,label+'.atto'),out=join(tmp,label+'.wasm');writeFileSync(src,source);
 const p=spawnSync(compiler,['--sqlite-mutation-guest-v1',...grants,src,'-o',out],{encoding:'utf8',timeout:10000});
 eq(p.status,expected);eq(existsSync(out),expected===0);
 if(expected!==0)return p.stderr;
 return readFileSync(out);
}
const grants=['--grant=SQLITE_DISK','--grant=FILESYSTEM_WRITE'];
try{
 for(const [i,g] of [[],[grants[0]],[grants[1]]].entries()){
  checks++;assert.match(compile(input,g,'denied'+i,1),/E_SQLITE_CAPABILITY/);
 }
 for(const [i,s] of [input.replace('sqlite.put','sqlite.raw'),input.replace('0, "hello"','-1, "hello"'),input.replace('"key"','""'),input+' int extra() {}',input.replace('0000000000000000','abcd')].entries())
  compile(s,grants,'invalid'+i,1);
 const bytes=compile(input,grants,'ok',0),path=join(tmp,'storage.db');
 const config={path,owner:{tenant:1n,actor:2n,incarnation:1n,issuer:3n},maxOperations:2,maxBytes:64};
 checks++;assert.throws(()=>admitSqliteGuest(bytes,{},cap,config),/capability denied/);eq(existsSync(path),false);
 const g=admitSqliteGuest(bytes,cap,cap,config);
 eq(g.instance.exports.main(),0);eq(g.instance.exports.main(),1);g.revoke();eq(g.instance.exports.main(),4);
 const db=new DatabaseSync(path);
 try{eq(db.prepare('SELECT count(*) n FROM receipts').get().n,1);const row=db.prepare('SELECT v,b FROM records WHERE k=?').get('key');eq(row.v,1);eq(new TextDecoder().decode(row.b),'hello');}finally{db.close();}
 const bound=input.replace('return sqlite.put(', 'const id: string = "op"; const rev: int = 0; return sqlite.put(').replace('sqlite.put("op",','sqlite.put(id,').replace('0, "hello"','rev, "hello"');
 eq(compile(bound,grants,'bound',0),bytes);
 for(const [i,bad] of [bound.replace('id: string','id: int'),bound.replace('rev: int','rev: string'),bound.replace('const rev: int = 0;','const id: string = "duplicate"; const rev: int = 0;'),bound.replace('sqlite.put(id,','sqlite.put(unknown,'),bound.replace('rev, "hello"','id, "hello"'),bound.replace('const id: string = "op";','const sqlite: string = "op";'),bound.replace('const rev: int = 0;','const rev: int = 9223372036854775807;'),bound.replace('const rev: int = 0;','const rev: int = 0; set rev <- 1;')].entries())
  compile(bad,grants,'bad-binding'+i,1);
 // Observe exact ABI operands independently of the SQLite implementation.
 function observe(w,id,key,payload,digest,n){
  const memory=new WebAssembly.Memory({initial:1,maximum:2});
  let calls=0;
  const module=new WebAssembly.Module(w);
  const instance=new WebAssembly.Instance(module,{host:{memory,put:(ip,il,dp,kp,kl,expected,bp,bl,out)=>{
   calls++;
   const raw=new Uint8Array(memory.buffer);
   eq(ip,0);eq(il,Buffer.byteLength(id));eq(dp,ip+il);
   eq(kp,dp+32);eq(kl,Buffer.byteLength(key));eq(bp,kp+kl);
   eq(bl,Buffer.byteLength(payload));eq(out,bp+bl);
   eq(expected,n);eq(Buffer.from(raw.slice(ip,ip+il)).toString('utf8'),id);
   eq(Buffer.from(raw.slice(dp,dp+32)).toString('hex'),digest);
   eq(Buffer.from(raw.slice(kp,kp+kl)).toString('utf8'),key);
   eq(Buffer.from(raw.slice(bp,bp+bl)).toString('utf8'),payload);
   eq(out+24<=raw.length,true);
   return 77;
  }}});
  eq(instance.exports.main(),77);eq(calls,1);
 }
 // Exercise emitted UTF-8 offsets and signed LEB128 revision encodings by
 // executing actual generated modules, not reading their instruction bytes.
 const digest='ab'.repeat(32);
 for(const [i,n] of [0n,1n,63n,64n,127n,128n,16383n,16384n,2147483647n,2147483648n,9223372036854775806n].entries()){
  const id='id-'+i+'-é',key='鍵-'+i,payload='μ'.repeat(i+1);
  const literal='import std.sqlite; int main() { return sqlite.put("'+id+'", "'+digest+'", "'+key+'", '+n+', "'+payload+'"); }';
  const variable='import std.sqlite; int main() { const op: string = "'+id+'"; const rev: int = '+n+'; return sqlite.put(op, "'+digest+'", "'+key+'", rev, "'+payload+'"); }';
  const w=compile(literal,grants,'literal-'+i,0);
  eq(compile(variable,grants,'variable-'+i,0),w);
  observe(w,id,key,payload,digest,n);
  const file=join(tmp,'variant-'+i+'.db'),instance=admitSqliteGuest(w,cap,cap,{...config,path:file});
  eq(instance.instance.exports.main(),n===0n?0:2);instance.revoke();
  const q=new DatabaseSync(file);try{eq(q.prepare('SELECT count(*) n FROM receipts').get().n,n===0n?1:0);if(n===0n){const v=q.prepare('SELECT id,d,k,b FROM receipts').get();eq(v.id,id);eq(v.k,key);eq(Buffer.from(v.d).toString('hex'),digest);eq(new TextDecoder().decode(v.b),payload);}}finally{q.close();}
 }
 // Maximum admitted text fields prove the fixed page and disjoint ranges.
 const maxId='é'.repeat(2048),maxKey='k'.repeat(4096),maxPayload='μ'.repeat(2048);
 const maximum='import std.sqlite; int main() { return sqlite.put("'+maxId+'", "'+digest+'", "'+maxKey+'", 0, "'+maxPayload+'"); }';
 observe(compile(maximum,grants,'max-fields',0),maxId,maxKey,maxPayload,digest,0n);
 compile(maximum.replace(maxKey,maxKey+'k'),grants,'oversized-key',1);
 // Dynamic i64 parameter is evaluated on each call, with no host import for
 // invalid revisions. Check the actual ABI independently and actual SQLite.
 const dynamic=input.replace('main()','main(int revision)').replace('0, "hello"','revision, "hello"');
 const dynamicWasm=compile(dynamic,grants,'dynamic',0);
 const dynamicMemory=new WebAssembly.Memory({initial:1,maximum:2});let observed=[];
 const dyn=new WebAssembly.Instance(new WebAssembly.Module(dynamicWasm),{host:{memory:dynamicMemory,put:(ip,il,dp,kp,kl,n,bp,bl,out)=>{observed.push(n);return 77;}}}).exports.main;
 const invalid=[-(1n<<63n),-2n,-1n,(1n<<63n)-1n];
 for(const n of invalid)eq(dyn(n),7);
 eq(observed,[]);
 const valid=[0n,1n,63n,64n,127n,128n,16383n,16384n,2147483647n,2147483648n,9223372036854775806n];
 for(const n of valid)eq(dyn(n),77);
 eq(observed,valid);
 for(const [i,bad] of [dynamic.replace('int revision','string revision'),dynamic.replace('int revision','int other'),dynamic.replace('revision, "hello"','0, "hello"'),dynamic.replace('return sqlite.put(','const revision: int = 0; return sqlite.put('),dynamic.replace('"key", revision','revision, revision')].entries())compile(bad,grants,'bad-dynamic-'+i,1);
 const dynPath=join(tmp,'dynamic.db'),dg=admitSqliteGuest(dynamicWasm,cap,cap,{...config,path:dynPath});
 try{
  for(const n of invalid)eq(dg.instance.exports.main(n),7);
  eq(dg.instance.exports.main(1n),2);
  const db=new DatabaseSync(dynPath);try{eq(db.prepare('SELECT count(*) n FROM receipts').get().n,0);}finally{db.close();}
  eq(dg.instance.exports.main(0n),0);eq(dg.instance.exports.main(0n),1);eq(dg.instance.exports.main(1n),3);
 }finally{dg.revoke();}
 eq(dg.instance.exports.main(0n),4);
 const changed=compile(input.replace('"hello"','"world"'),grants,'collision',0);
 const next=admitSqliteGuest(changed,cap,cap,{...config,owner:{...config.owner,incarnation:2n,issuer:4n}});
 eq(next.instance.exports.main(),3);next.revoke();
 console.log('PASS source-compiled SQLite mutation profile: '+checks+' assertions; real WASM SQLite commit/replay/collision/denial');
}finally{rmSync(tmp,{recursive:true,force:true});}
