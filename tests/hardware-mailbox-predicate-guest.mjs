// Shared HDL/JS/Rust scalar predicates; not an actor runtime proof.
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync} from 'node:fs';
import {createHash} from 'node:crypto';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const bytes=readFileSync(new URL('./fixtures/hardware-mailbox-predicate-v1.json',import.meta.url));
assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),'97b232054b6c68675c1fe49a293754ff46f0a0b5');
const corpus=JSON.parse(bytes);
const compiler=resolve(process.env.ATTOC||'target/debug/attoc');
const dir=mkdtempSync(join(tmpdir(),'atto-mailbox-predicate-'));
function guest(source){
  const input=join(dir,'main.atto'),output=join(dir,'guest.wasm');
  writeFileSync(input,source);rmSync(output,{force:true});
  const r=spawnSync(compiler,[input,'-o',output],{cwd:dir,encoding:'utf8',timeout:30000});
  assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,0,r.stderr);
  assert.ok(existsSync(output),'missing emitted Wasm');
  const bytes=readFileSync(output);assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const instance=new WebAssembly.Instance(mod,{});
  const value=instance.exports.main();assert.equal(instance.exports.panic_code.value,0);
  return value;
}
try{
  assert.equal(corpus.rows.length,32);let cases=0;
  for(const row of corpus.rows)for(const [name,expr] of Object.entries(corpus.formulas)){
    const value=guest('pub fnc main(): int { return '+expr.replace(/[a-z_]+/g,k=>{
      assert.ok(Object.hasOwn(row.inputs,k));return String(row.inputs[k]);
    })+'; }');
    assert.equal(value,BigInt(row.expected[name]),name+' '+JSON.stringify(row.inputs));cases++;
    if(cases===1)assert.throws(()=>assert.equal(value,BigInt(row.expected[name]^1)),assert.AssertionError);
  }
  assert.equal(cases,96);console.log('HARDWARE_MAILBOX_WASM_GUEST_PASS cases=96 mutant=1');
}finally{rmSync(dir,{recursive:true,force:true});}
