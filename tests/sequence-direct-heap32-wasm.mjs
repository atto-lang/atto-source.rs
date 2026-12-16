import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const [compilerArg,rootArg]=process.argv.slice(2),compiler=resolve(compilerArg),root=resolve(rootArg);
const manifest=JSON.parse(readFileSync(join(root,'manifest.json'),'utf8'));assert.equal(manifest.cases.length,12);
const dir=mkdtempSync(join(tmpdir(),'atto-wasm-heap32-'));
const run=(args)=>{const r=spawnSync(compiler,args,{encoding:'utf8',timeout:60000});assert.ifError(r.error);assert.equal(r.signal,null);return r;};
const inputs=[...Array.from({length:41},(_,i)=>BigInt(i-20)),-9223372036854775808n,-4294967296n,-2147483649n,-256n,255n,256n,2147483648n,4294967296n,9223372036854775807n];
function expected(id,i){
 if(id==='array-write-frame'&&i>=0n&&i<3n){const a=[11,22,33];a[Number(i)]=42;return {status:0,stdout:[a[0],42,a[2]].join('\n')+'\n'};}
 if(id==='tuple-dynamic-read'&&i>=0n&&i<2n)return {status:0,stdout:[11,42][Number(i)]+'\n'};
 return {status:10,stdout:''};
}
function fixedMemory(bytes){
 let at=8,mem=0;
 while(at<bytes.length){
  const id=bytes[at++];let size=0,shift=0,b;
  do{assert.ok(at<bytes.length&&shift<=28);b=bytes[at++];size+=(b&127)*2**shift;shift+=7;}while(b&128);
  assert.ok(at+size<=bytes.length);
  if(id===5){assert.deepEqual([...bytes.subarray(at,at+size)],[1,1,1,1]);mem++;}
  at+=size;
 }
 assert.equal(mem,1);
}
let closed=0,external=0,exhaustion=0,reentry=0,poison=0,admission=0;
try{
 for(const c of manifest.cases){
  assert.match(c.id,/^[a-z0-9-]+$/);assert.equal(c.path,c.id+'.atto');
  const file=join(root,c.path),bytes=readFileSync(file);
  assert.equal(createHash('sha1').update('blob '+bytes.length+'\0').update(bytes).digest('hex'),c.blob);
  const out=join(dir,c.id+'.wasm');const cr=run(['--sequence-heap32-wasm-v1',file,'-o',out]);assert.equal(cr.status,0,cr.stderr);
  const artifact=readFileSync(out);assert.ok(WebAssembly.validate(artifact));fixedMemory(artifact);
  const module=new WebAssembly.Module(artifact);
  assert.deepEqual(WebAssembly.Module.imports(module),[{module:'atto',name:'print_i64',kind:'function'},{module:'atto',name:'print_newline',kind:'function'},{module:'atto',name:'sequence_heap32_budget',kind:'global'}]);
  assert.deepEqual(WebAssembly.Module.exports(module),[{name:'main',kind:'function'},{name:'__atto_sequence_run',kind:'function'}]);
  let stdout='',hook=null;
  function instantiate(budget){return new WebAssembly.Instance(module,{atto:{sequence_heap32_budget:budget,print_i64(v){if(hook)hook();stdout+=String(v);},print_newline(){stdout+='\n';}}}).exports;}
  const g=instantiate(128),want=c.expected.kind==='stdout'?{status:0,stdout:c.expected.value}:{status:10,stdout:c.expected.stdoutBeforeFailure};
  assert.deepEqual({status:g.main(),stdout},want);closed++;
  if(c.expected.kind==='stdout')for(const i of inputs){stdout='';assert.deepEqual({status:g.__atto_sequence_run(i),stdout},expected(c.id,i));external++;}
  for(const budget of [0,-1,7,129]){stdout='';const e=instantiate(budget);assert.equal(e.main(),12);assert.equal(stdout,'');exhaustion++;}
  if(c.expected.kind==='stdout'){
   stdout='';hook=()=>{assert.equal(g.main(),12);reentry++;};
   assert.deepEqual({status:g.main(),stdout},want);hook=null;
   stdout='';assert.deepEqual({status:g.main(),stdout},want);
   // Wasm traps cannot be caught by this profile. Preserve busy and discard instance.
   const broken=instantiate(128);hook=()=>{throw Error('host failure');};stdout='';
   assert.throws(()=>broken.main(),/host failure/);hook=null;assert.equal(broken.main(),12);assert.equal(stdout,'');poison++;
  }
  const same=run(['--sequence-heap32-wasm-v1',file,'-o',out]);assert.notEqual(same.status,0);assert.deepEqual(readFileSync(out),artifact);admission++;
  console.log(JSON.stringify({id:c.id,sha256:createHash('sha256').update(artifact).digest('hex')}));
 }
 const ordinary=join(dir,'ordinary.atto'),out=join(dir,'ordinary.wasm');writeFileSync(ordinary,'pub fnc main(): int { return 0; }');
 assert.notEqual(run(['--sequence-heap32-wasm-v1',ordinary,'-o',out]).status,0);assert.ok(!existsSync(out));admission++;
 const valid=readFileSync(join(root,manifest.cases[0].path));
 let sourceAdmission=0;
 for(const [label,input] of [['oversized',Buffer.concat([Buffer.alloc(65537,32),valid])],['bom',Buffer.concat([Buffer.from([239,187,191]),valid])],['nul',Buffer.concat([valid,Buffer.from([0])])],['invalid-utf8',Buffer.from([255])]]){
  const path=join(dir,label+'.atto'),target=join(dir,label+'.wasm');writeFileSync(path,input);
  assert.notEqual(run(['--sequence-heap32-wasm-v1',path,'-o',target]).status,0);assert.ok(!existsSync(target));sourceAdmission++;
 }
 const link=join(dir,'symlink.atto'),linkOut=join(dir,'symlink.wasm');
 assert.equal(spawnSync('ln',['-s',join(root,manifest.cases[0].path),link]).status,0);
 assert.notEqual(run(['--sequence-heap32-wasm-v1',link,'-o',linkOut]).status,0);assert.ok(!existsSync(linkOut));sourceAdmission++;
 assert.equal(sourceAdmission,5);console.log('WASM_SOURCE_ADMISSION_PASS controls='+sourceAdmission);
 assert.deepEqual([closed,external,exhaustion,reentry,poison,admission],[12,100,48,4,2,13]);
 console.log('WASM_DIRECT_HEAP32_PASS closed=12 external=100 exhaustion=48 reentry=4 poison=2 admission=13');
}finally{rmSync(dir,{recursive:true,force:true});}
