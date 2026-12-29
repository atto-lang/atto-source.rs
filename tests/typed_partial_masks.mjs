import {writeFileSync,readFileSync,mkdtempSync,existsSync,rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import assert from 'node:assert/strict';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
const compiler=process.env.ATTOC||'target/debug/attoc';
const base=mkdtempSync(join(tmpdir(),'atto-mixed-'));
let good=0,bad=0;
const bits=x=>x.toString(2).padStart(5,'0').split('').map(Number);
// Every nonempty, nonfull subset of five typed slots. Check unused invalid plans too.
try {
  for(let mask=1;mask<31;mask++){
   const params=['bool flag','int n','bool other','int delta','bool last'];
   const v=['true','39','false','3','true'];
   const prefix='fnc select_value('+params.join(',')+'):int{if flag { if other { return 0; } if last { return n+delta; } } return 1;} pub fnc main():int{';
   const holes=bits(mask);
   const open=v.filter((_,i)=>holes[i]);
   for(let broken of [false,true]){
     const slots=v.map((x,i)=>holes[i]?'$':x);
     if(broken){const i=holes.indexOf(0);slots[i]=i%2?'true':'1';}
     const body='const part=select_value::partial '+slots.join(',')+';return '+(broken?'part::arity!':'part('+open.join(',')+')')+';}';
     const f=join(base,mask+'-'+broken);
     writeFileSync(f+'.atto',prefix+body);
     const r=spawnSync(compiler,[f+'.atto','-o',f+'.wasm'],{encoding:'utf8'});
     if(broken){assert.equal(r.status,1);assert.match(r.stderr,/E_VIRTUAL_CALL/);assert.ok(!existsSync(f+'.wasm'));bad++;continue;}
     assert.equal(r.status,0,r.stderr);
     const {instance}=await WebAssembly.instantiate(readFileSync(f+'.wasm'),{});
     assert.equal(instance.exports.main(),42n,body);good++;
   }
  }
  console.log({good,bad})
} finally { rmSync(base,{recursive:true,force:true}); }
