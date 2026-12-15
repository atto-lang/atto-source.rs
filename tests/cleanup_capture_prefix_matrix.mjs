// Exact guest trace oracle: no callback becomes visible until all arguments
// have returned. No assertion about destruction of owned non-scalar captures.
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
const attoc=resolve(process.argv[2]??'target/debug/attoc');
const dir=mkdtempSync(join(tmpdir(),'atto-capture-prefix-'));
const source=join(dir,'main.atto'),out=join(dir,'main.wasm'),again=join(dir,'again.wasm');
function build(path){
 rmSync(path,{force:true});
 const r=spawnSync(attoc,[source,'-o',path],{encoding:'utf8',timeout:30000});
 assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,0,r.stderr);
 return readFileSync(path);
}
let cases=0,guests=0,failed=0,complete=0;
try {
 for(const mode of ['raise','throw'])for(const n of [1,2,3,4])for(let fail=0;fail<=n;fail++)for(const old of [0,1,2]){
  const args=Array.from({length:n},(_,i)=>'int a'+i).join(', ');
  const prints=Array.from({length:n},(_,i)=>'stdio.println(a'+i+');').join(' ');
  const values=Array.from({length:n},(_,i)=>'capture('+i+')').join(',');
  const prior=Array.from({length:old},(_,i)=>'defer { stdio.println('+(100+i)+'); };').join('\n');
  const src=`fnc capture(int n): int {
    stdio.println(n);
    if n eq ${fail} then ${mode} Error("capture"); fi
    return n + 9007199254740993;
  }
  pub fnc main(): int {
    recover |err, cursor| -> { stdio.println(err.message); return 42; };
    ${prior}
    defer (|${args}| -> _ -> { ${prints} })(${values});
    stdio.println(777);
    return 7;
  }`;
  try{
   writeFileSync(source,src);
   const bytes=build(out);assert.deepEqual(bytes,build(again));
   const m=new WebAssembly.Module(bytes);
   for(const i of WebAssembly.Module.imports(m)){
    assert.equal(i.module,'atto');assert.equal(i.kind,'function');
    assert.ok(['print_i64','print_newline','print_str'].includes(i.name),i.name);
   }
   const expected=Array.from({length:Math.min(n,fail+1)},(_,i)=>String(i));
   if(fail===n)expected.push('777',...Array.from({length:n},(_,i)=>String(9007199254740993n+BigInt(i))));
   expected.push(...Array.from({length:old},(_,i)=>String(100+old-1-i)));
   if(fail<n)expected.push('capture');
   const wanted=expected.join('\n')+'\n';
   for(let j=0;j<2;j++){
    let trace='',memory;
    const inst=new WebAssembly.Instance(m,{atto:{
     print_i64:v=>trace+=String(v),
     print_newline:()=>trace+='\n',
     print_str:(p,n)=>trace+=new TextDecoder().decode(new Uint8Array(memory.buffer,p,n))
    }});
    memory=inst.exports.memory;
    assert.equal(inst.exports.main(),fail<n?42n:7n);
    assert.equal(inst.exports.panic_code.value,0);assert.equal(trace,wanted);
    guests++;
   }
   cases++;if(fail<n)failed++;else complete++;
  }catch(e){throw Error('case '+cases+' '+src,{cause:e});}
 }
 assert.deepEqual({cases,guests,failed,complete},{cases:84,guests:168,failed:60,complete:24});
 console.log(JSON.stringify({cases,guests,failed,complete,exactTrace:true}));
}finally{rmSync(dir,{recursive:true,force:true});}
