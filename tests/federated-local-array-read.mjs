import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
const compiler=process.env.ATTOC;assert.ok(compiler);
const work=mkdtempSync(join(tmpdir(),'local-array-read-'));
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
 for(let n=0;n<=32;n++){
  const values=Array.from({length:n},(_,i)=>BigInt(i)*17n-23n);
  run(program(values,'return a.size;'),BigInt(n));
  for(let i=0;i<n;i++){
   run(program(values,'return a.get('+i+');'),values[i]);
   run(program(values,'a['+i+'] = 42; return a.get('+i+');'),42n);
  }
  for(const i of [-1,n,4294967296])run(program(values,'return a.get('+i+');'),null,'E_LAYOUT_BOUNDS');
 }
 for(const i of [0,1,2,-1,3,4294967296]){
  const p='fnc selector(): int { return '+i+'; } ';
  run(program([11,22,33],'val int i = selector(); return a.get(i);',p),i>=0&&i<3?BigInt([11,22,33][i]):null);
 }
 run(program([1],'return a.size();'),null,'E_UNBOUND');
 run(program([1],'return a.get(0,0);'),null,'E_ARITY');
 run(program([1],'return a.unknown;'),null,'E_UNBOUND');
 assert.equal(positive,1092);assert.equal(negative,102);assert.equal(dynamicReject,3);
 console.log(JSON.stringify({positive,negative,dynamicReject,scope:'bounded local scalar Array reads, no borrowed ABI'}));
}finally{rmSync(work,{recursive:true,force:true});}
