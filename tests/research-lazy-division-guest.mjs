import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdtempSync,readFileSync,writeFileSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const bytes=readFileSync(new URL('./fixtures/research-lazy-division-corpus-v1.json',import.meta.url));
assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),'327ce5e87e0dfee41702c7595cf422ecccd1ba40');
const corpus=JSON.parse(bytes);
assert.equal(corpus.cases.length,72);
const dir=mkdtempSync(join(tmpdir(),'atto-lazy-division-'));
const invoke=(cmd,args)=>{const r=spawnSync(cmd,args,{cwd:dir,encoding:'utf8',timeout:60000,maxBuffer:8*1024*1024});assert.ifError(r.error);return r;};
const run=(cmd,args)=>{const r=invoke(cmd,args);assert.equal(r.signal,null);assert.equal(r.status,0,r.stderr);return r.stdout;};
const literal=n=>n==='-9223372036854775808'?'(-9223372036854775807 - 1)': '('+n+')';
const wrapper='pub fnc main(): int { return 0; }';
assert.equal(corpus.source.split(wrapper).length,2);
const guestSource=c=>corpus.source.replace(wrapper,'pub fnc main(): int { return choose('+[c.flag,c.a,c.b].map(literal).join(',')+'); }');
// Source wrapper changes only main; compile each actual guest and execute a fresh Wasm instance.
try {
 assert.ok(process.env.ATTOC,'explicit Rust compiler path required');
 const compiler=resolve(process.env.ATTOC);let values=0,traps=0;
 for(const [i,c] of corpus.cases.entries()){
  const src=join(dir,i+'.atto'),out=join(dir,i+'.wasm');
  writeFileSync(src,guestSource(c));run(compiler,[src,'-o',out]);
  const wasm=readFileSync(out);assert.ok(WebAssembly.validate(wasm));
  const mod=new WebAssembly.Module(wasm);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const guest=new WebAssembly.Instance(mod,{}).exports;
  if(c.fault){assert.throws(()=>guest.main(),WebAssembly.RuntimeError);assert.notEqual(guest.panic_code.value,0);traps++;}
  else{assert.equal(guest.main(),BigInt(c.expected));assert.equal(guest.panic_code.value,0);values++;}
 }
 assert.equal(values,65);assert.equal(traps,7);
 console.log('RUST_ADAPTED_GUEST values=65 traps=7; typed fault identity not certified');
}finally{rmSync(dir,{recursive:true,force:true});}
