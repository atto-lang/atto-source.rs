// Exact compiler -> emitted Wasm -> actual guest execution. No interpreter fallback.
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const compiler=resolve(process.env.ATTOC||'target/release/attoc');
const root=mkdtempSync(join(tmpdir(),'atto-nos-'));
let positive=0,negative=0,serial=0;
function compile(source,code){
  const base=join(root,String(serial++)),src=base+'.atto',out=base+'.wasm';
  writeFileSync(src,source+'\n');
  const r=spawnSync(compiler,[src,'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
  assert.ifError(r.error);assert.equal(r.signal,null);
  if(code){
    assert.equal(r.status,1,source+' '+r.stderr);
    assert.match(r.stderr,new RegExp('\\b'+code+'\\b'),source);
    assert.equal(existsSync(out),false,'negative produced artifact');
    negative++;return;
  }
  assert.equal(r.status,0,source+' '+r.stderr);
  const bytes=readFileSync(out);assert.ok(WebAssembly.validate(bytes));
  const mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  assert.equal(WebAssembly.Module.customSections(mod,'atto.task.v1').length,0);
  const guest=new WebAssembly.Instance(mod,{});
  assert.equal(guest.exports.main(),42n);
  assert.equal(guest.exports.panic_code.value,0);
  positive++;
  return bytes;
}
try{
  for(const kind of ['fnc','routine']){
    const reference=compile('pub '+kind+' main(): int { return 42; }');
    for(const marker of ['nos','nosusp']){
      assert.deepEqual(compile('pub '+marker+' '+kind+' main(): int { return 42; }'),reference);
      for(const body of ['return await 42;','return 42 |> await;','if false { return await 42; } return 42;'])
        compile('pub '+marker+' '+kind+' main(): int { '+body+' }','E_SUSPEND');
    }
  }
  for(const a of ['nos','nosusp','susp','suspends','⧖','∂'])
    for(const b of ['nos','nosusp','susp','suspends','⧖','∂']){
      if(!['nos','nosusp'].includes(a)&&!['nos','nosusp'].includes(b))continue;
      compile('pub '+a+' '+b+' fnc main(): int { return 42; }','E_DUPLICATE_EFFECT');
    }
  compile('pub fnc main(): int { val int nos = 20; val int nosusp = 22; return nos + nosusp; }');
  assert.equal(positive,7);assert.equal(negative,32);
  console.log('NOS_GUEST_PASS positive='+positive+' negative='+negative+' compiler_sha256='+createHash('sha256').update(readFileSync(compiler)).digest('hex'));
}finally{rmSync(root,{recursive:true,force:true});}
