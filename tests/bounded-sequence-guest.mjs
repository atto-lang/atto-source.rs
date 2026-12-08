// Actual attoc -> guest Wasm. Tests use the immutable shared corpus, not replacements.
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,existsSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const [compilerArg,fixtureArg]=process.argv.slice(2);
assert.ok(compilerArg&&fixtureArg,'usage: node tests/bounded-sequence-guest.mjs attoc fixture-dir');
const compiler=resolve(compilerArg),root=resolve(fixtureArg);
const manifest=JSON.parse(readFileSync(join(root,'manifest.json'),'utf8'));
assert.equal(manifest.cases.length,12);
const dir=mkdtempSync(join(tmpdir(),'atto-bounded-sequence-'));
let positives=0,negatives=0;
try{
  for(const c of manifest.cases){
    assert.match(c.id,/^[a-z0-9-]+$/);assert.equal(c.path,c.id+'.atto');
    const file=join(root,c.path),bytes=readFileSync(file);
    assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),c.blob);
    const out=join(dir,c.id+'.wasm');
    const built=spawnSync(compiler,[file,'-o',out],{encoding:'utf8',timeout:30000});
    assert.ifError(built.error);assert.equal(built.status,0,c.id+': '+built.stderr);assert.ok(existsSync(out));
    const wasm=readFileSync(out);assert.ok(WebAssembly.validate(wasm));
    const module=new WebAssembly.Module(wasm);
    const imports=WebAssembly.Module.imports(module);
    assert.deepEqual(imports,[{module:'atto',name:'print_i64',kind:'function'},{module:'atto',name:'print_newline',kind:'function'}].filter(i=>imports.some(x=>x.name===i.name)));
    let stdout='';
    const instance=new WebAssembly.Instance(module,{atto:{print_i64(v){stdout+=String(v);},print_newline(){stdout+='\n';}}});
    assert.equal(instance.exports.panic_code.value,0);
    if(c.expected.kind==='stdout'){
      instance.exports.main();assert.equal(instance.exports.panic_code.value,0);
      assert.equal(stdout,c.expected.value);positives++;
    }else{
      assert.throws(()=>instance.exports.main(),WebAssembly.RuntimeError);
      assert.equal(instance.exports.panic_code.value,10,'profile-local index panic code');
      assert.equal(stdout,c.expected.stdoutBeforeFailure);negatives++;
    }
    console.log(JSON.stringify({id:c.id,wasm_sha256:createHash('sha256').update(wasm).digest('hex'),stdout,panic:instance.exports.panic_code.value}));
  }
  const valid=readFileSync(join(root,'array-write-frame.atto'),'utf8');
  assert.match(valid,/fnc selector\(/);
  for(const name of ['And','Or','Xor','stdio','Ok','Err','Some','None']){
    const file=join(dir,'reserved-'+name+'.atto'),out=file+'.wasm';
    writeFileSync(file,valid.replaceAll(/\bselector\b/g,name));
    const built=spawnSync(compiler,[file,'-o',out],{encoding:'utf8',timeout:30000});
    assert.ifError(built.error);assert.equal(built.signal,null);
    assert.notEqual(built.status,0,name);assert.ok(!existsSync(out),name);
  }
  console.log('RESERVED_SEQUENCE_SELECTOR_DENIALS=8');
  assert.equal(positives,2);assert.equal(negatives,10);
  console.log('BOUNDED_SEQUENCE_GUEST_PASS positive=2 index_denial=10 profile_local_code=10');
}finally{rmSync(dir,{recursive:true,force:true});}
