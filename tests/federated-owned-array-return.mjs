import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,existsSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
const compiler=process.env.ATTOC;assert.ok(compiler);
const work=mkdtempSync(join(tmpdir(),'array-return-'));
const src=(v,tail)=>'fnc make_cells(): Array<int> { val Array<int> original = ['+v.join(',')+']; return rt take original; } pub fnc main(): int { val Array<int> received = make_cells(); '+tail+' }';
let positive=0,negative=0;
function run(source,expected){
 const input=join(work,'main.atto'),output=join(work,'main.wasm');
 writeFileSync(input,source);rmSync(output,{force:true});
 const r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
 assert.ifError(r.error);assert.equal(r.signal,null);
 if(expected===null){assert.equal(r.status,1,r.stderr);assert.ok(!existsSync(output));negative++;return;}
 assert.equal(r.status,0,r.stderr);
 const mod=new WebAssembly.Module(readFileSync(output));assert.deepEqual(WebAssembly.Module.imports(mod),[]);
 assert.ok(!WebAssembly.Module.exports(mod).some(x=>x.name==='make_cells'));
 const g=new WebAssembly.Instance(mod,{});assert.equal(g.exports.main(),expected);
 if(g.exports.panic_code)assert.equal(g.exports.panic_code.value,0);positive++;
}
try{
 for(let n=0;n<=32;n++){
  const a=Array.from({length:n},(_,i)=>BigInt(i*97-53));
  run(src(a,'return received.size;'),BigInt(n));
  for(let i=0;i<n;i++){
   run(src(a,'return received['+i+'];'),a[i]);
   run(src(a,'received['+i+'] = 42; return received['+i+'];'),42n);
  }
  for(const i of [-1,n,4294967296])run(src(a,'return received['+i+'];'),null);
 }
 const s=src([4,9],'return received[1];');
 // `return original` moves the array too.
 run(s.replace('rt take original','original'),9n);
 for(const bad of [
  s.replace('rt take original','rt borrow original'),
  s.replace('rt take original','rt take other'),
  s.replace('return received[1];','return original[1];'),
  s.replace('return received[1];','return received;'),
  s.replace('return received[1];','val Array<int> alias = received; return alias[1];'),
  s.replace('return received[1];','val Array<int> second = make_cells(); return second[1];'),
  src(Array(33).fill(0),'return received.size;')
 ])run(bad,null);
 assert.equal(positive,1090);assert.equal(negative,106);
 console.log(JSON.stringify({positive,negative,scope:'closed fresh-owner return, bounded local consumption; no reclamation proof'}));
}finally{rmSync(work,{recursive:true,force:true});}
