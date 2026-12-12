// Real Rust-host compiler to Wasm guest admission. No mock or fallback.
// Node's engine may JIT: this is not machine-native AOT or zero-GC proof.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {resolve,join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {spawnSync} from 'node:child_process';

const root=fileURLToPath(new URL('../',import.meta.url));
const attoc=resolve(process.env.ATTOC||join(root,'target/release/attoc'));
const registry=JSON.parse(readFileSync(join(root,'tests/fixtures/leading-lambda-result-heads-v1/manifest.json'),'utf8'));
assert.equal(registry.upstream_commit,'c79a3ab9412526be1c038c7bb82ba611f04736a1');
assert.equal(registry.upstream_manifest_blob,'ab88f7d3dae1b64e5396a206ceccec4d70dba3d6');
const expectedRows=[{"id":"wrapped-scalar","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-scalar.atto","git_blob":"950272fa4c351370f26e87f5cbb7f74373e2dfee","expected":{"compile":"accept","guest_exit":42}},{"id":"bullet-scalar","path":"tests/fixtures/leading-lambda-result-heads-v1/bullet-scalar.atto","git_blob":"6ca376ec559ffbecf7605b76a844d6c5e1f7f353","expected":{"compile":"accept","guest_exit":42}},{"id":"wrapped-nullary","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-nullary.atto","git_blob":"4ec61e74ed4a204a951478f1bead1b5e02a42995","expected":{"compile":"accept","guest_exit":42}},{"id":"bullet-block","path":"tests/fixtures/leading-lambda-result-heads-v1/bullet-block.atto","git_blob":"b5313169164f6876e378eebcb46ccf0e2ad75ae2","expected":{"compile":"accept","guest_exit":42}},{"id":"wrapped-capture","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-capture.atto","git_blob":"a0500246abb6eee950714f264be8db6ef8d26d06","expected":{"compile":"accept","guest_exit":42}},{"id":"bullet-capture","path":"tests/fixtures/leading-lambda-result-heads-v1/bullet-capture.atto","git_blob":"7df1cac888abf6bf42090b945791bdc1963adcc1","expected":{"compile":"accept","guest_exit":42}},{"id":"wrapped-bare-head","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-bare-head.atto","git_blob":"ed74253593a6edfc9e6f945582c8fb0d6163ef6f","expected":{"compile":"reject","guest_artifact":false}},{"id":"bullet-bare-head","path":"tests/fixtures/leading-lambda-result-heads-v1/bullet-bare-head.atto","git_blob":"a7c5591960a64407a739e71c112ea6ff15ee5996","expected":{"compile":"reject","guest_artifact":false}},{"id":"wrapped-duplicate-grouped","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-duplicate-grouped.atto","git_blob":"085f45043d32233b65bd391edf620f4e30bedc30","expected":{"compile":"reject","guest_artifact":false}},{"id":"bullet-duplicate-post-arrow","path":"tests/fixtures/leading-lambda-result-heads-v1/bullet-duplicate-post-arrow.atto","git_blob":"61463dfb95150e61fac12b465973b6ff9c7c4b99","expected":{"compile":"reject","guest_artifact":false}},{"id":"wrapped-duplicate-trailing","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-duplicate-trailing.atto","git_blob":"13066126ceee9f0c757a73087f077194eff255fd","expected":{"compile":"reject","guest_artifact":false}},{"id":"wrapped-wrong-result","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-wrong-result.atto","git_blob":"4a88e49dc62d4c87f0bad7125b4b92d7713030cc","expected":{"compile":"reject","guest_artifact":false}},{"id":"bullet-wrong-result","path":"tests/fixtures/leading-lambda-result-heads-v1/bullet-wrong-result.atto","git_blob":"2b5bfac6ecdf2955a2571ceb3fed281c10a450a8","expected":{"compile":"reject","guest_artifact":false}},{"id":"wrapped-nonvoid-fallthrough","path":"tests/fixtures/leading-lambda-result-heads-v1/wrapped-nonvoid-fallthrough.atto","git_blob":"50d6e70a4ef9881ba92c3c0b788bd2b0ed296763","expected":{"compile":"reject","guest_artifact":false}}];
assert.deepEqual(registry.fixtures,expectedRows);
const sha256=b=>createHash('sha256').update(b).digest('hex');
const gitBlob=b=>createHash('sha1').update('blob '+b.length+'\0').update(b).digest('hex');
const input=registry.fixtures.map(row=>{
  const bytes=readFileSync(join(root,row.path));
  assert.equal(gitBlob(bytes),row.git_blob,row.id+' source drift');
  return {...row,bytes};
});
const tmp=mkdtempSync(join(tmpdir(),'atto-leading-lambda-'));
function compile(bytes,id,attempt){
  const source=join(tmp,id+'.atto'),out=join(tmp,id+'-'+attempt+'.wasm');
  writeFileSync(source,bytes);
  assert(!existsSync(out));
  const r=spawnSync(attoc,[source,'-o',out],{cwd:tmp,encoding:'utf8',timeout:30000,maxBuffer:1<<20});
  assert.ifError(r.error);assert.equal(r.signal,null);assert.notEqual(r.status,null);
  assert.equal(r.stdout,'',id+' unexpected stdout');
  return {r,out};
}
function check(row){
  const a=compile(row.bytes,row.id,0),b=compile(row.bytes,row.id,1);
  if(row.expected.compile==='reject'){
    for(const x of [a,b]){assert.equal(x.r.status,1,x.r.stderr);assert(!existsSync(x.out),row.id+' artifact on rejection');}
    const codes=[a,b].map(x=>x.r.stderr.match(/\bE_[A-Z0-9_]+\b/)?.[0]);
    assert(codes[0]);assert.equal(codes[0],codes[1]);
    return {id:row.id,result:'REJECTED_NO_ARTIFACT',diagnostic:codes[0],reason_verified:false};
  }
  for(const x of [a,b])assert.equal(x.r.status,0,x.r.stderr);
  const wasm=readFileSync(a.out);assert.deepEqual(wasm,readFileSync(b.out));assert(WebAssembly.validate(wasm));
  const module=new WebAssembly.Module(wasm);assert.deepEqual(WebAssembly.Module.imports(module),[]);
  // Execute in a separate bounded process, so a nonterminating guest fails.
  const js="const fs=require('node:fs'); const w=fs.readFileSync(process.argv[1]); const m=new WebAssembly.Module(w); if(WebAssembly.Module.imports(m).length)process.exit(2); const e=new WebAssembly.Instance(m,{}).exports; if(typeof e.main!=='function'||e.main()!==42n||e.panic_code?.value!==0)process.exit(3); console.log('42');";
  const guest=spawnSync(process.execPath,['-e',js,a.out],{encoding:'utf8',timeout:10000,maxBuffer:65536});
  assert.ifError(guest.error);assert.equal(guest.signal,null);assert.equal(guest.status,0,guest.stderr);assert.equal(guest.stdout,'42\n');
  return {id:row.id,result:'GUEST_EXECUTED_42',wasm_sha256:sha256(wasm),import_count:0};
}
const results=[];
try{
  // Known supported baseline must succeed, preventing a universally broken
  // compiler from collecting false green negative evidence.
  const control=check({id:'baseline-control',bytes:Buffer.from('pub fnc main(): int { val f = |n| : int -> n * 2; return f(21); }\n'),expected:{compile:'accept',guest_exit:42}});
  assert.equal(control.result,'GUEST_EXECUTED_42');
  for(const row of input){
    try{results.push(check(row));}catch(error){results.push({id:row.id,result:'FAIL',detail:String(error.message).slice(0,2048)});}
  }
  console.log(JSON.stringify({schema:'atto.leading-lambda-rust-guest.v1',upstream_commit:registry.upstream_commit,compiler_sha256:sha256(readFileSync(attoc)),native_aot_proven:false,zero_gc_proven:false,results},null,2));
  assert.equal(results.length,14);
  assert.equal(results.filter(r=>r.result==='GUEST_EXECUTED_42').length,6);
  assert.equal(results.filter(r=>r.result==='REJECTED_NO_ARTIFACT').length,8);
}finally{rmSync(tmp,{recursive:true,force:true});}
