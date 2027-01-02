import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
const compiler=process.env.ATTOC;assert.ok(compiler);
const work=mkdtempSync(join(tmpdir(),'local-array-write-'));
let positive=0,negative=0,dynamicReject=0;
function run(source,expected,diagnostic){
 const input=join(work,'guest.atto'),output=join(work,'guest.wasm');
 writeFileSync(input,source);rmSync(output,{force:true});
 const r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
 assert.ifError(r.error);assert.equal(r.signal,null);
 if(diagnostic){assert.equal(r.status,1,r.stderr);assert.ok(r.stderr.includes(diagnostic),r.stderr);assert.ok(!existsSync(output));negative++;return;}
 assert.equal(r.status,0,r.stderr);
 const mod=new WebAssembly.Module(readFileSync(output));assert.deepEqual(WebAssembly.Module.imports(mod),[]);
 const guest=new WebAssembly.Instance(mod,{});
 // A bad index is a contained trap with panic code 10.
 if(expected===null){assert.throws(()=>guest.exports.main(),WebAssembly.RuntimeError);dynamicReject++;}
 else{assert.equal(guest.exports.main(),expected);positive++;}
 if(guest.exports.panic_code)assert.equal(guest.exports.panic_code.value,expected===null?10:0);
}
const program=(values,tail,prefix='')=>prefix+'pub fnc main(): int { val Array<int> a = ['+values.join(',')+']; '+tail+' }';
try{
 for(let n=1;n<=16;n++){
  const values=Array.from({length:n},(_,i)=>BigInt(i)*17n-23n);
  for(let i=0;i<n;i++)for(let j=0;j<n;j++){
   run(program(values,'a.set('+i+',42); return a.get('+j+');'),i===j?42n:values[j]);
  }
  for(const i of [-1,n,4294967296])run(program(values,'a.set('+i+',42); return a.size;'),null,'E_LAYOUT_BOUNDS');
 }
 for(const i of [0,1,2,-1,3,4294967296]){
  const p='fnc selector(): int { return '+i+'; } ';
  for(let j=0;j<3;j++)run(program([11,22,33],'val int i = selector(); a.set(i,42); return a.get('+j+');',p),i>=0&&i<3?BigInt(i===j?42:[11,22,33][j]):null);
 }
 run(program([],'a.set(0,42); return a.size;'),null,'E_LAYOUT_BOUNDS');
 run(program([1],'a.set(0); return a.size;'),null,'E_ARITY');
 run(program([1],'a.set(0,42,1); return a.size;'),null,'E_ARITY');
 assert.equal(positive,1505);assert.equal(negative,51);assert.equal(dynamicReject,9);
 console.log(JSON.stringify({positive,negative,dynamicReject,scope:'owner-local scalar Array writes; no borrowed ABI or ownership return'}));
}finally{rmSync(work,{recursive:true,force:true});}
