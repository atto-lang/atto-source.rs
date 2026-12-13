// Native Rust compiler -> Wasm guest. Inventory/control execution is not compiler evidence.
import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {readFileSync,writeFileSync,mkdtempSync,rmSync,existsSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
const MIN=-(1n<<63n),MAX=(1n<<63n)-1n;
const edges=[MIN,MIN+1n,-3037000500n,-3037000499n,-2n,-1n,0n,1n,2n,3037000499n,3037000500n,MAX-1n,MAX];
const hash=b=>createHash('sha256').update(b).digest('hex');
export const cases=edges.flatMap(a=>edges.map(b=>{
  const p=a*b;
  const source=`fnc multiply(int a,int b):int { return a*b; }\npub fnc main():int { return multiply(${a},${b}); }\n`;
  return {source,expected:p>=MIN&&p<=MAX?p.toString():null,source_sha256:hash(source)};
}));
assert.equal(cases.length,169);
assert.equal(new Set(cases.map(c=>c.source_sha256)).size,169);
assert.equal(cases.filter(c=>c.expected!==null).length,99);
export function verifyGuest(bytes,expected){
  assert.ok(WebAssembly.validate(bytes),'invalid guest Wasm');
  const module=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(module),[],'unexpected guest imports');
  const {exports}=new WebAssembly.Instance(module,{});
  assert.equal(typeof exports.main,'function');
  assert.ok(exports.panic_code instanceof WebAssembly.Global,'missing panic global');
  assert.equal(exports.panic_code.value,0,'dirty initial panic state');
  if(expected===null){
    assert.throws(()=>exports.main(),WebAssembly.RuntimeError,'overflow must trap');
    assert.equal(exports.panic_code.value,1,'wrong panic code');
  }else{
    assert.equal(exports.main(),BigInt(expected),'incorrect full-width value');
    assert.equal(exports.panic_code.value,0,'unexpected panic');
  }
}
function main(){
  if(process.argv.length===3&&process.argv[2]==='--inventory'){
    console.log('DYNAMIC_MUL_INVENTORY cases=169 values=99 overflows=70 compiler=NOT_EXECUTED');return;
  }
  assert.equal(process.argv.length,3,'expected exact built attoc executable');
  const compiler=process.argv[2],before=hash(readFileSync(compiler));
  const work=mkdtempSync(join(tmpdir(),'atto-rust-dynamic-mul-'));
  try{
    const results=[];
    for(const [i,c] of cases.entries()){
      const source=join(work,`${i}.atto`),out=join(work,`${i}.wasm`);
      writeFileSync(source,c.source,{flag:'wx'});
      assert.ok(!existsSync(out));
      const built=spawnSync(compiler,[source,'-o',out],{encoding:'utf8',timeout:30000,maxBuffer:1<<20});
      assert.ifError(built.error);assert.equal(built.signal,null);
      // This is a runtime-overflow gate: compile-time rejection is not a pass.
      assert.equal(built.status,0,`case ${i}: ${built.stderr}`);
      assert.equal(built.stderr,'');
      const bytes=readFileSync(out);
      assert.ok(bytes.length>=8&&bytes.length<=1048576,'guest byte budget');
      verifyGuest(bytes,c.expected);
      results.push({source_sha256:c.source_sha256,guest_sha256:hash(bytes),expected:c.expected});
    }
    assert.equal(hash(readFileSync(compiler)),before,'compiler changed');
    console.log(JSON.stringify({compiler_sha256:before,cases:169,values:99,overflows:70,results}));
    console.log('DYNAMIC_MUL_RUST_WASM_PASS cases=169 values=99 overflows=70');
  }finally{rmSync(work,{recursive:true,force:true});}
}
if(process.argv[1]===fileURLToPath(import.meta.url))main();
