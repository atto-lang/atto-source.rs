import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
const [compiler]=process.argv.slice(2);assert.ok(compiler);
const root=mkdtempSync(join(tmpdir(),'atto-rust-stdio-'));
try{
 const fixture=readFileSync(new URL('./fixtures/stdio-dual-endpoint-v1/main.atto',import.meta.url),'utf8');
 const b=Buffer.from(fixture);assert.equal(createHash('sha1').update('blob '+b.length+'\0').update(b).digest('hex'),'3f7e1c231231c4d85d1d22aace2e06743261e80b');
 let counter=0;
 function compile(src,ok=true){
  const base=join(root,String(counter++)),input=base+'.atto',output=base+'.wasm';writeFileSync(input,src);
  const r=spawnSync(compiler,['--hosted-dual-stdio-v1',input,'-o',output],{timeout:10000});
  assert.ifError(r.error);assert.equal(r.signal,null);
  if(!ok){assert.equal(r.status,1);assert.equal(existsSync(output),false);return;}
  assert.equal(r.status,0,r.stderr.toString());return readFileSync(output);
 }
 const bytes=compile(fixture);assert.deepEqual(bytes,compile(fixture));
 assert.deepEqual(bytes,compile(fixture.replace('stdio.out','process.stdout').replace('stdio.err','process.stderr')));
 function run(module,deny,flushFail=-1){
  let inst,closed=false,used=0,shuts=0;const queues=[[],[]],attempted=[];
  function admit(fd,p,n){
   assert.equal(closed,false);assert.ok(p>=0&&n>=1&&p+n<=inst.exports.memory.buffer.byteLength);
   if(fd===deny||used+n>16384)return 1;
   queues[fd].push(Buffer.from(new Uint8Array(inst.exports.memory.buffer,p,n)));used+=n;return 0;
  }
  inst=new WebAssembly.Instance(new WebAssembly.Module(module),{'atto.hosted.stdio.v1':{
   stdout_record:(p,n)=>admit(0,p,n),stderr_record:(p,n)=>admit(1,p,n),shutdown:status=>{
    assert.equal(closed,false);closed=true;shuts++;attempted.push(0,1);return status|| (flushFail<0?0:74);
   }
  }});
  const status=inst.exports.main();assert.equal(shuts,1);assert.deepEqual(attempted,[0,1]);
  return {status,stdout:Buffer.concat(queues[0]).toString('hex'),stderr:Buffer.concat(queues[1]).toString('hex')};
 }
 assert.deepEqual(run(bytes,-1),{status:1,stdout:'48656c6c6f0a',stderr:'446961676e6f737469630a'});
 assert.deepEqual(run(bytes,1),{status:74,stdout:'48656c6c6f0a',stderr:''});
 const zero=compile(fixture.replace('return 1','return 0'));
 for(const fd of [0,1]){assert.equal(run(zero,-1,fd).status,74);assert.equal(run(bytes,-1,fd).status,1);}
 const mixed=compile('pub fnc main(): int { stdio.out.write_line("A"); process.stderr.write_line("é"); stdio.out.write_line(""); return 1; }');
 assert.deepEqual(run(mixed,-1),{status:1,stdout:'410a0a',stderr:'c3a90a'});
 assert.throws(()=>new WebAssembly.Instance(new WebAssembly.Module(bytes),{'atto.hosted.stdio.v1':{}}),WebAssembly.LinkError);
 for(const body of ['stdio.in.write_line("a");','stdio.err.write_line(1);','stdio.err.write_line();','stdio.out.write_line("a","b");','await stdio.err.write_line("a");','stdio.err.write("a");','process.out.write_line("a");','let int stdio=0;stdio.err.write_line("a");'])compile('pub fnc main(): int { '+body+' return 1; }',false);
 console.log('RUST_HOSTED_DUAL_STDIO_GUEST_PASS cases=7 negatives=8');
}finally{rmSync(root,{recursive:true,force:true});}
