// Actual compiler and generated Wasm only. No shadow execution.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync,lstatSync,existsSync,mkdtempSync,rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {resolve,join} from 'node:path';
const root=resolve('tests/fixtures/spin-callback-loan-v1');
const manifest=JSON.parse(readFileSync(join(root,'manifest.json'),'utf8'));
const expected={"local-callback-suspension":"644e32a3703767b70f7a6bf631336da4925ac42c","direct-callback-execution":"9e02442be38263591079e25caefde6c38dba0374","stored-signature-characterization":"c00d34ea91adb4fa5dc9d2f6b2d65c77fcb16873","nested-loan-storage":"f8c3e1ea968c29516b12f123a11ff2a4fdae943c","captured-loan":"a72972eaa3622a2e91dc199963428d0d995fc88a"};
assert.equal(manifest.status,'NOT_EXECUTED');
assert.equal(manifest.cases.length,5);
assert.deepEqual(Object.fromEntries(manifest.cases.map(c=>[c.id,c.blob])),expected);
for(const c of manifest.cases){
  const path=join(root,c.id+'.atto');
  assert(lstatSync(path).isFile()&&!lstatSync(path).isSymbolicLink());
  const b=readFileSync(path);
  assert.equal(createHash('sha1').update('blob '+b.length+'\0').update(b).digest('hex'),c.blob);
}
if(process.argv.includes('--inventory-only')){
  console.log('SPIN_RUST_CORPUS_IDENTITY_ONLY_PASS cases=5');
  process.exit(0);
}
const compiler=resolve('target/debug/attoc');
assert(lstatSync(compiler).isFile()&&lstatSync(compiler).size>1024);
const digest=createHash('sha256').update(readFileSync(compiler)).digest('hex');
const temp=mkdtempSync(join(tmpdir(),'spin-callback-'));
const failures=[];
try {
  for(const id of ['direct-callback-execution','nested-loan-storage','captured-loan']){
    try {
      const out=join(temp,id+'.wasm');
      assert(!existsSync(out));
      const result=spawnSync(compiler,[join(root,id+'.atto'),'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1048576});
      assert.equal(result.error,undefined);
      assert.equal(result.signal,null);
      if(id==='direct-callback-execution'){
        assert.equal(result.status,0,result.stderr);
        const wasm=readFileSync(out);
        assert(WebAssembly.validate(wasm));
        const mod=new WebAssembly.Module(wasm);
        const allowed=new Set(['print_i64','print_bool','print_f64','print_str','print_newline','actor_spawn','actor_send','state_register','state_enter','state_leave']);
        const imports={atto:{}};
        for(const x of WebAssembly.Module.imports(mod)){
          assert(x.module==='atto'&&x.kind==='function'&&allowed.has(x.name));
          imports.atto[x.name]=()=>{throw Error('unexpected host effect');};
        }
        const guest=new WebAssembly.Instance(mod,imports);
        assert.equal(guest.exports.main(),42n);
        assert.equal(guest.exports.panic_code?.value,0);
        console.log('SPIN_RUST_GUEST_RESULT|'+id+'|42|'+createHash('sha256').update(wasm).digest('hex'));
      } else {
        assert.equal(result.status,1,result.stderr);
        assert(!existsSync(out),'rejected source emitted artifact');
        assert.match(result.stderr,/\bE_(BORROW|LIFETIME)\b/);
        assert.doesNotMatch(result.stderr,/\bE_(SYNTAX|UNSUPPORTED|UNKNOWN_NAME)\b/);
        console.log('SPIN_RUST_REJECT_NO_ARTIFACT|'+id);
      }
    }catch(e){failures.push(id+': '+e.message);}
  }
  console.log('ATTOC_SHA256='+digest);
  assert.equal(failures.length,0,failures.join('\n'));
  console.log('SPIN_RUST_CANDIDATE_ONLY_EXTERNAL_ATTESTATION_REQUIRED');
} finally {rmSync(temp,{recursive:true,force:true});}
