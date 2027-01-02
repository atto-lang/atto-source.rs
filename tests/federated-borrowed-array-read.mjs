import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
const compiler=process.env.ATTOC;assert.ok(compiler);
const work=mkdtempSync(join(tmpdir(),'array-loan-'));
const source=(v,i,member=true)=>'fnc read_cell(borrow Array<int> loan, int index): int { return loan'+(member?'.get(index)':'[index]')+'; } pub fnc main(): int { val Array<int> owner = ['+v.join(',')+']; return read_cell(rt borrow owner,'+i+'); }';
let positive=0,negative=0,bounds=0;
function run(src,expected,reject=false){
 const input=join(work,'main.atto'),output=join(work,'main.wasm');
 writeFileSync(input,src);rmSync(output,{force:true});
 const r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
 assert.ifError(r.error);assert.equal(r.signal,null);
 if(reject){assert.equal(r.status,1,r.stderr);assert.ok(!existsSync(output));negative++;return;}
 assert.equal(r.status,0,r.stderr);
 const mod=new WebAssembly.Module(readFileSync(output));assert.deepEqual(WebAssembly.Module.imports(mod),[]);
 assert.ok(!WebAssembly.Module.exports(mod).some(x=>x.name==='read_cell'),'loan helper must remain private');
 const g=new WebAssembly.Instance(mod,{});
 // A bad index is a contained trap with panic code 10.
 if(expected===null){assert.throws(()=>g.exports.main(),WebAssembly.RuntimeError);bounds++;}
 else{assert.equal(g.exports.main(),expected);positive++;}
 if(g.exports.panic_code)assert.equal(g.exports.panic_code.value,expected===null?10:0);
}
try{
 for(let n=0;n<=32;n++){
  const a=Array.from({length:n},(_,i)=>BigInt(i*71-43));
  for(let i=0;i<n;i++)for(const member of [true,false])run(source(a,i,member),a[i]);
  for(const i of [-1,n,4294967296])run(source(a,i),null);
 }
 const s=source([4,9],1);
 for(const v of [
  s.replace('return loan.get(index);','loan[index] = 42; return loan.get(index);'),
  s.replace('return loan.get(index);','return loan;'),
  s.replace('rt borrow owner','owner'),
  s.replace('rt borrow owner','rt borrow other'),
  s.replace('rt borrow owner','rt take owner'),
  s.replace('return read_cell(rt borrow owner,1);','return read_cell(rt borrow owner,1)+1;'),
  s+' fnc extra(): int { return 1; }',
  s.replace('int index','int loan'),
  s.replace('loan.get(index)','loan.get(0)'),
  source(Array(33).fill(0),0)
 ])run(v,null,true);
 assert.equal(positive,1056);assert.equal(bounds,99);assert.equal(negative,10);
 console.log(JSON.stringify({positive,bounds,negative,scope:'closed synchronous read loan; no general ABI or returned ownership'}));
}finally{rmSync(work,{recursive:true,force:true});}
