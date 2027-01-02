// Direct native compiler -> Wasm -> actual guest execution. No fallback.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,realpathSync} from 'node:fs';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
const compiler=realpathSync(process.argv[2]);
const positives=[
 ['fnc half(int x):int{return Integer.div_trunc(x, 1+1);} pub fnc main():int{return half(-5);}',-2n],
 ['pub fnc main():int{return Integer.div_trunc(40+2, 1-2);}',-42n],
 ['pub fnc main():int{return Integer.div_trunc(-9223372036854775808, 3-2);}',-9223372036854775808n],
 ['pub fnc main():int{return Integer.div_trunc(42, Integer.div_trunc(8, 2)-2);}',21n],
 ['pub fnc main():int{return Integer.div_trunc(42, 3*2);}',7n],
];
// Not proven, so checked while running. A panic code stands for an uncaught error.
const checked=[
 ['pub fnc main():int{return Integer.div_trunc(42, 1-1);}',{panic:2}],
 ['pub fnc main():int{return Integer.div_trunc(-9223372036854775808, 1-2);}',{panic:1}],
 ['pub fnc main():int{return Integer.div_trunc(42, 9223372036854775807+1);}',{panic:1}],
 ['pub fnc main():int{return Integer.div_trunc(42, 9223372036854775807*2);}',{panic:1}],
 ['fnc d():int{return 2;} pub fnc main():int{return Integer.div_trunc(42, d());}',21n],
 ['fnc calc(int n):int{return Integer.div_trunc(42, n);} pub fnc main():int{return calc(2);}',21n],
 ['pub fnc main():int{return Integer.div_trunc(42, '+Array(34).fill('1').join('+')+');}',1n],
];
for(const [source,expected] of [...positives,...checked]){
 const dir=mkdtempSync(join(tmpdir(),'atto-div-proof-'));
 try{
  const input=join(dir,'main.atto'),out=join(dir,'main.wasm');
  writeFileSync(input,source);
  const p=spawnSync(compiler,[input,'-o',out],{encoding:'utf8',timeout:30000});
  assert.ok(!p.error&&!p.signal,'compiler infrastructure failure');
  assert.equal(p.status,0,source+'\n'+p.stderr);
  const mod=new WebAssembly.Module(readFileSync(out));
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const guest=new WebAssembly.Instance(mod,{});
  if(typeof expected==='bigint')assert.equal(guest.exports.main(),expected);
  else assert.throws(()=>guest.exports.main(),WebAssembly.RuntimeError);
  assert.equal(guest.exports.panic_code.value,expected.panic??0);
  console.log(JSON.stringify({source,expected:typeof expected==='bigint'?String(expected):expected,status:'pass'}));
 }finally{rmSync(dir,{recursive:true,force:true});}
}
console.log('PASS 5 proven and 7 checked divisions executed as Wasm guests');
