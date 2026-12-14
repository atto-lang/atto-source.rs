import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const [compiler]=process.argv.slice(2);assert.ok(compiler);
const dir=mkdtempSync(join(tmpdir(),'atto-meta-'));let seq=0;
const source=b=>'pub fnc main(): int { '+b+' }';
const fixture=source('stdio.out.write_line("out"); stdio.meta.write_line("é"); process.stderr.write_line("err"); process.stdmeta.write_line("😀"); return 7;');
function compile(src,success=true,profile='--hosted-triple-stdio-v1'){
 const base=join(dir,String(seq++)),input=base+'.atto',output=base+'.wasm';writeFileSync(input,src);
 const r=spawnSync(compiler,[profile,input,'-o',output],{timeout:10000});assert.ifError(r.error);assert.equal(r.signal,null);
 if(!success){assert.equal(r.status,1,r.stderr.toString());assert.equal(existsSync(output),false);return;}
 assert.equal(r.status,0,r.stderr.toString());return readFileSync(output);
}
function run(bytes,deny=-1,dedicated=true){
 const mod=new WebAssembly.Module(bytes),ns='atto.hosted.triple-stdio.v1';
 assert.deepEqual(WebAssembly.Module.imports(mod),['stdout_record','stderr_record','stdmeta_record','shutdown'].map(name=>({module:ns,name,kind:'function'})));
 let inst,closed=false,shuts=0;const got=[[],[],[]];
 const admit=(i,p,n)=>{assert.equal(closed,false);assert.ok(p>=0&&n>0&&p+n<=65536);if(i===deny)return 1;got[i===2&&!dedicated?1:i].push(Buffer.from(new Uint8Array(inst.exports.memory.buffer,p,n)).toString('hex'));return 0;};
 inst=new WebAssembly.Instance(mod,{[ns]:{stdout_record:(p,n)=>admit(0,p,n),stderr_record:(p,n)=>admit(1,p,n),stdmeta_record:(p,n)=>admit(2,p,n),shutdown:s=>{assert.equal(closed,false);closed=true;shuts++;return s;}}});
 const exit=inst.exports.main();assert.equal(shuts,1);return {exit,got};
}
try{
 const bytes=compile(fixture);assert.deepEqual(bytes,compile(fixture.replace('stdio.meta','process.stdmeta').replace('process.stderr','stdio.err')));
 assert.deepEqual(run(bytes),{exit:7,got:[['6f75740a'],['6572720a'],['c3a90a','f09f98800a']]});
 assert.deepEqual(run(bytes,-1,false),{exit:7,got:[['6f75740a'],['c3a90a','6572720a','f09f98800a'],[]]});
 // Explicit dedicated provider rejection remains a checked failure, not fallback.
 assert.deepEqual(run(bytes,2),{exit:74,got:[['6f75740a'],[],[]]});
 assert.throws(()=>new WebAssembly.Instance(new WebAssembly.Module(bytes),{'atto.hosted.stdio.v1':{}}));
 compile(fixture,false,'--hosted-dual-stdio-v1');
 for(const b of ['stdio.in.write_line("x");','process.meta.write_line("x");','stdio.stdmeta.write_line("x");','stdio.meta.read_line();','stdio.meta.write_line(4);','stdio.meta.write_line("a","b");','let int stdio=0; stdio.meta.write_line("x");','stdio.meta.write("x");'])
  compile(source(b+' return 0;'),false);
 compile(source('stdio.meta.write_line("'+ 'x'.repeat(255)+'"); return 0;'));
 compile(source('stdio.meta.write_line("'+ 'x'.repeat(256)+'"); return 0;'),false);
 compile(source(('stdio.meta.write_line("'+ 'x'.repeat(255)+'"); ').repeat(65)+' return 0;'),false);
 compile(source('stdio.meta.write_line("");'.repeat(1025)+' return 0;'),false);
 console.log('RUST_HOSTED_TRIPLE_STDIO_GUEST_PASS');
}finally{rmSync(dir,{recursive:true,force:true});}
