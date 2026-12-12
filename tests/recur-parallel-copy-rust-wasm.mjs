import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
function* cases(){
 const maps=[];
 for(let n=1;n<=3;n++)for(let x=0;x<(n+1)**n;x++){
  let q=x;maps.push(Array.from({length:n},()=>{const r=q%(n+1);q=Math.floor(q/(n+1));return r}));
 }
 maps.push([1,0,3,2],[1,2,3,0],[1,0,3,2,5,4],[1,1,1,6,0,4]);
 for(const refs of maps)for(const rounds of [1,3]){
  const n=refs.length,names=Array.from({length:n},(_,i)=>'a'+i),initial=names.map((_,i)=>i+1);
  let values=initial.slice();
  for(let k=0;k<rounds;k++)values=refs.map(r=>r===n?7:values[r]);
  const source='pub fnc main():int { return loop (val i:int=0,'+names.map((v,i)=>'val '+v+':int='+initial[i]).join(',')+') { if i >= '+rounds+' { break '+names.map((v,i)=>v+'*'+10**i).join('+')+'; } recur(i+1,'+refs.map(r=>r===n?'7':names[r]).join(',')+'); }; }';
  yield {source,expected:BigInt(values.reduce((s,v,i)=>s+v*10**i,0))};
 }
}
function execute(bytes,expected,source){
 assert.ok(WebAssembly.validate(bytes),source);
 const module=new WebAssembly.Module(bytes);
 assert.deepEqual(WebAssembly.Module.imports(module),[],source);
 const guest=new WebAssembly.Instance(module,{});
 assert.equal(guest.exports.main(),expected,source);
 assert.equal(guest.exports.panic_code.value,0,source);
}

const compiler=process.env.ATTO_RUST_WASM_COMPILER??'target/wasm32-unknown-unknown/release/atto_compiler.wasm';
const cli=process.env.ATTO_RUST_NATIVE_CLI??'target/release/attoc';
const module=new WebAssembly.Module(readFileSync(compiler));
assert.deepEqual(WebAssembly.Module.imports(module),[]);
const api=new WebAssembly.Instance(module,{}).exports;
assert.equal(api.abi_version(),2);
const dir=mkdtempSync(join(tmpdir(),'atto-rust-recur-'));
let count=0;
try{
 for(const {source,expected} of cases()){
  const bytes=Buffer.from(source);
  assert.ok(bytes.length<=api.input_capacity());
  const ptr=api.input_ptr();
  assert.ok(ptr>=0&&ptr+bytes.length<=api.memory.buffer.byteLength);
  new Uint8Array(api.memory.buffer,ptr,bytes.length).set(bytes);
  assert.equal(api.compile(bytes.length),0,source);
  const p=api.result_ptr(),l=api.result_length();
  assert.ok(p>=0&&l>=8&&l<=1048576&&p+l<=api.memory.buffer.byteLength);
  const browser=new Uint8Array(api.memory.buffer,p,l).slice();
  execute(browser,expected,source);
  const path=join(dir,'guest.atto');
  writeFileSync(path,source);
  const native=spawnSync(cli,[path],{timeout:30000,maxBuffer:4194304});
  assert.ifError(native.error);assert.equal(native.status,0,String(native.stderr));
  execute(native.stdout,expected,source);
  assert.deepEqual(Buffer.from(browser),native.stdout,'native/wasm compiler output drift');
  count++;
 }
 assert.equal(count,158);
 console.log('RUST_RECUR_COPY_PASS native='+count+' wasm32_compiler='+count);
}finally{rmSync(dir,{recursive:true,force:true});}
