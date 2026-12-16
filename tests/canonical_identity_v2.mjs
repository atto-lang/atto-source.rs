// Exact shared v2 fixture bytes, real compiled guests only.
import assert from 'node:assert/strict';
import { readFileSync, mkdtempSync, rmSync, existsSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
const root=fileURLToPath(new URL('./fixtures/canonical-core-identity-v2/',import.meta.url));
const compiler=resolve(process.env.ATTOC || 'target/release/attoc');
const cases=[{"id":"identity-typed","blob":"2601285cf30f42d21a82953583adde89807edcc7","expected":42},{"id":"identity-unused","blob":"9cc86c5ff6b2580a35956d1b5583b1a00b40d203","expected":42},{"id":"identity-unimported","blob":"222c44a0f214c3b6a264dd1f1f747eec00aab756","expected":null},{"id":"identity-wrong-arity","blob":"0796dc59dd6d15dae64ed5b12e271cccd65e0a7e","expected":null},{"id":"identity-duplicate","blob":"b4ba5e3b8a44349fc3952d28c9bf23777d71a3cc","expected":null},{"id":"identity-collision","blob":"29e0ed91b6cbffc7935302f15546bfc9da03db7c","expected":null}];
const work=mkdtempSync(join(tmpdir(),'atto-identity-v2-'));
try {
  for (const c of cases) {
    const source=join(root,c.id+'.atto'), bytes=readFileSync(source);
    assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),c.blob);
    const output=join(work,c.id+'.wasm');
    const result=spawnSync(compiler,[source,'-o',output],{encoding:'utf8',timeout:30000});
    assert.ifError(result.error); assert.equal(result.signal,null);
    if(c.expected===null){
      assert.equal(result.status,1,result.stderr);
      assert.ok(result.stderr.trim());
      assert.equal(existsSync(output),false);
    }else{
      assert.equal(result.status,0,result.stderr);
      const artifact=readFileSync(output);
      assert.ok(WebAssembly.validate(artifact));
      const mod=new WebAssembly.Module(artifact);
      assert.deepEqual(WebAssembly.Module.imports(mod),[]);
      const guest=new WebAssembly.Instance(mod,{});
      assert.equal(guest.exports.main(),BigInt(c.expected));
      assert.equal(guest.exports.panic_code.value,0);
      console.log(c.id+' sha256='+createHash('sha256').update(artifact).digest('hex'));
    }
  }
  console.log('CANONICAL_IDENTITY_V2_PASS positives=2 negatives=4');
} finally {rmSync(work,{recursive:true,force:true});}
