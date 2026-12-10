// Real guest execution; no reference-only or incremental-cache claim.
import assert from 'node:assert/strict';
import {mkdtemp,readFile,writeFile,rm,stat} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
const [mode,exe,clang='clang']=process.argv.slice(2);
assert.ok(['wasm','llvm'].includes(mode)&&exe,'usage: runner wasm|llvm compiler [clang]');
const compiler=resolve(exe);
const corpus=JSON.parse(await readFile(new URL('../fixtures/incremental-scalar-call-order-v1.json',import.meta.url),'utf8'));
assert.equal(corpus.format,'atto.incremental.scalar-call-order.v1');
const ds=['fnc a():int{return 10;}','fnc b():int{return 20;}','fnc pair(int x,int y):int{return x*10+y;}','pub fnc main():int{return pair(a(),b());}'];
const perm=a=>a.length===0?[[]]:a.flatMap((v,i)=>perm(a.filter((_,k)=>k!==i)).map(p=>[v,...p]));
const expected=perm([0,1,2,3]).flatMap((order,i)=>[false,true].map(swap=>({
  id:'order-'+String(i).padStart(2,'0')+'-'+(swap?'swapped':'original'),
  order,source:order.map(k=>ds[k]).join(' ').replace('pair(a(),b())',swap?'pair(b(),a())':'pair(a(),b())'),
  expected_exit:swap?210:120
})));
assert.deepEqual(corpus.cases,expected,'canonical corpus incomplete or altered');
const folder=await mkdtemp(join(tmpdir(),'atto-call-order-'));
function run(bin,args,label){
  const r=spawnSync(bin,args,{encoding:'utf8',timeout:60000,maxBuffer:4*1024*1024,stdio:['ignore','pipe','pipe']});
  assert.ifError(r.error);assert.equal(r.signal,null,label);assert.notEqual(r.status,null,label);
  return r;
}
function success(r,label){assert.equal(r.status,0,label+' '+r.stderr);}
const wasmProbe=`
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
const bytes=await readFile(process.argv[1]);
assert.ok(WebAssembly.validate(bytes));
const {instance}=await WebAssembly.instantiate(bytes,{atto:{}});
assert.equal(instance.exports.main(),BigInt(process.argv[2]));
assert.equal(instance.exports.panic_code.value,0);
`;
let executions=0,negative=0;
try{
  for(const c of corpus.cases){
    const input=join(folder,c.id+'.atto'),artifact=join(folder,c.id+(mode==='wasm'?'.wasm':'.ll'));
    await writeFile(input,c.source);
    const args=[input,'-o',artifact,...(mode==='llvm'?['--emit-llvm']:[])];
    success(run(compiler,args,c.id),c.id);
    assert.ok((await stat(artifact)).size>0,c.id+' empty artifact');
    if(mode==='wasm'){
      const guest=run(process.execPath,['--input-type=module','-e',wasmProbe,artifact,String(c.expected_exit)],c.id);
      success(guest,c.id);assert.equal(guest.stdout,'');assert.equal(guest.stderr,'');executions++;
    }else{
      for(const opt of ['-O0','-O2']){
        const binary=join(folder,c.id+opt);
        success(run(clang,['-Wno-override-module',opt,'-x','ir',artifact,'-o',binary],c.id+opt),c.id+opt);
        const guest=run(binary,[],c.id+opt);
        assert.equal(guest.status,c.expected_exit,c.id+opt);
        assert.equal(guest.stdout,'');assert.equal(guest.stderr,'');executions++;
      }
    }
  }
  for(const [i,source] of [expected[0].source.replace('pair(a(),b())','missing(a(),b())'),
                          expected[0].source.replace('pair(a(),b())','pair(a())')].entries()){
    const input=join(folder,'bad-'+i+'.atto'),artifact=join(folder,'bad-'+i+(mode==='wasm'?'.wasm':'.ll'));
    await writeFile(input,source);
    const r=run(compiler,[input,'-o',artifact,...(mode==='llvm'?['--emit-llvm']:[])],'negative '+i);
    assert.notEqual(r.status,0,'invalid guest accepted');
    await assert.rejects(stat(artifact),{code:'ENOENT'});negative++;
  }
  assert.equal(executions,mode==='wasm'?48:96);assert.equal(negative,2);
  console.log('SCALAR_CALL_ORDER_PASS mode='+mode+' executions='+executions+' negative='+negative);
}finally{await rm(folder,{recursive:true,force:true});}
