// Direct native compiler -> Wasm -> actual guest execution. No fallback.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync,realpathSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
const compiler=realpathSync(process.argv[2]);
const positives=[
 ['fnc half(int x):int{return x/(1+1);} pub fnc main():int{return half(-5);}',-2n],
 ['pub fnc main():int{return (40+2)/(1-2);}',-42n],
 ['pub fnc main():int{return -9223372036854775808/(3-2);}',-9223372036854775808n],
 ['pub fnc main():int{return 42/((8/2)-2);}',21n],
 ['pub fnc main():int{return 42/(3*2);}',7n],
];
const negatives=[
 'pub fnc main():int{return 42/(1-1);}',
 'pub fnc main():int{return -9223372036854775808/(1-2);}',
 'pub fnc main():int{return 42/(9223372036854775807+1);}',
 'pub fnc main():int{return 42/(9223372036854775807*2);}',
 'fnc d():int{return 2;} pub fnc main():int{return 42/d();}',
 'fnc calc(int n):int{return 42/n;} pub fnc main():int{return calc(2);}',
 'pub fnc main():int{return 42/('+Array(34).fill('1').join('+')+');}',
];
for(const [source,expected] of [...positives,...negatives.map(s=>[s,null])]){
 const dir=mkdtempSync(join(tmpdir(),'atto-div-proof-'));
 try{
  const input=join(dir,'main.atto'),out=join(dir,'main.wasm');
  writeFileSync(input,source);
  const p=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:30000});
  assert.ok(!p.error&&!p.signal,'compiler infrastructure failure');
  if(expected===null){
   assert.equal(p.status,1,source+'\n'+p.stderr);
   assert.match(p.stderr,/E_UNSUPPORTED: checked integer division requires a proven nonzero divisor/);
   assert.equal(existsSync(out),false);
  }else{
   assert.equal(p.status,0,source+'\n'+p.stderr);
   const mod=new WebAssembly.Module(readFileSync(out));
   assert.deepEqual(WebAssembly.Module.imports(mod),[]);
   const guest=new WebAssembly.Instance(mod,{});
   assert.equal(guest.exports.main(),expected);
   assert.equal(guest.exports.panic_code.value,0);
  }
  console.log(JSON.stringify({source,expected:expected===null?'reject':String(expected),status:'pass'}));
 }finally{rmSync(dir,{recursive:true,force:true});}
}
console.log('PASS 5 executed Wasm guests and 7 exact fail-closed denials');
