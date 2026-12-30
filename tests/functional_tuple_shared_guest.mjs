// Actual Rust-hosted attoc -> generated Wasm -> executed guest.
// Usage: node tests/functional_tuple_shared_guest.mjs /absolute/attoc sha256
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,isAbsolute} from 'node:path';
import {spawnSync} from 'node:child_process';
const [compilerArg,pin,...extra]=process.argv.slice(2);
assert.ok(compilerArg&&isAbsolute(compilerArg)&&/^[0-9a-f]{64}$/.test(pin)&&!extra.length);
const compiler=realpathSync(compilerArg);
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
assert.equal(sha(readFileSync(compiler)),pin);
console.log('SHARED_TUPLE_COMPILER_SHA256',pin);
const raw=readFileSync(new URL('./fixtures/net-native-tuple-corpus-v1.json',import.meta.url));
assert.equal(createHash('sha1').update('blob '+raw.length+'\0').update(raw).digest('hex'),
  'd9c3aa4bdb6df10b0a97d384fc5a0d9e7ab09aec');
const corpus=JSON.parse(raw);
const kinds=['positive','negative','overflow'];
assert.equal(corpus.schema,'atto.net.scalar-tuple-guest.v1');
assert.deepEqual(kinds.map(k=>corpus[k].length),[13,8,2]);
assert.equal(new Set(kinds.flatMap(k=>corpus[k].map(r=>r.id))).size,23);
const dir=mkdtempSync(join(tmpdir(),'atto-rust-shared-tuple-'));
try {
  for(const kind of kinds)for(const row of corpus[kind]){
    const source=join(dir,row.id+'.atto'),output=join(dir,row.id+'.wasm');
    const bytes=Buffer.from(row.source,'utf8');
    writeFileSync(source,bytes,{flag:'wx'});
    const r=spawnSync(compiler,[source,'-o',output],{cwd:dir,timeout:60000,maxBuffer:4*1024*1024});
    assert.ok(!r.error&&r.signal===null,row.id+': compiler process failure');
    assert.deepEqual(readFileSync(source),bytes);
    assert.equal(sha(readFileSync(compiler)),pin);
    let artifact;
    if(kind==='negative'){
      assert.equal(r.status,1,row.id+': compiler must reject');
      assert.equal(r.stdout.length,0);
      assert.match(r.stderr.toString(),/\bE_TUPLE_PATTERN\b/,row.id);
      assert.ok(!existsSync(output),row.id+': rejected source published guest');
      artifact=sha(r.stderr);
    }else{
      assert.equal(r.status,0,row.id+': '+r.stderr.toString());
      const wasm=readFileSync(output);
      const module=new WebAssembly.Module(wasm);
      const imports=Object.create(null);
      for(const item of WebAssembly.Module.imports(module)){
        assert.equal(item.kind,'function');
        (imports[item.module]??=Object.create(null))[item.name]=()=>{throw Error('unexpected host invocation '+item.name)};
      }
      const main=new WebAssembly.Instance(module,imports).exports.main;
      assert.equal(typeof main,'function');
      if(kind==='positive')assert.equal(main(),BigInt(row.expected),row.id);
      else assert.throws(()=>main(),WebAssembly.RuntimeError,row.id);
      artifact=sha(wasm);
    }
    console.log('SHARED_TUPLE_PASS',kind,row.id,sha(bytes),artifact);
  }
  console.log('SHARED_TUPLE_CORPUS_PASS positive=13 negative=8 overflow=2');
}finally{rmSync(dir,{recursive:true,force:true});}
