import assert from 'node:assert/strict';
import {appendFileSync,writeFileSync} from 'node:fs';
import {join,resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
const dir=process.env.ATTO_FP64_EXPORT;
const js=process.env.ATTO_JS;
assert.ok(Boolean(dir)!==Boolean(js));
const compiler=js?await import(pathToFileURL(resolve(js)).href):null;
let count=0,calls=0;
for(const n of [0,1,2,5,33,256]){
 for(const mode of ['read','get','write']){
  const cells=Array.from({length:n},(_,i)=>i+'.5');
  const rows=['pub fnc probe(int i): int { val Array<float> b = ['+cells.join(',')+'];'];
  if(mode==='write')rows.push('b[i] = -3.5;');
  for(let k=0;k<n;k++){
    const test=mode==='write'?'b['+k+'] eq -3.5':(mode==='get'?'b.get(i)':'b[i]')+' eq '+cells[k];
    rows.push('if '+test+' then return '+(k+1)+'; fi');
  }
  if(!n&&mode!=='write')rows.push('if '+(mode==='get'?'b.get(i)':'b[i]')+' eq 0.0 then return 7; fi');
  rows.push('return 0; }');
  const source=rows.join('\n');
  const indices=[-9223372036854775808n,-1n,...cells.map((_,i)=>BigInt(i)),BigInt(n),4294967296n,9223372036854775807n];
  const pairs=indices.map(i=>[i,i>=0n&&i<BigInt(n)?i+1n:'bounds']);
  if(dir){
    const name='probe-'+count+'.atto';
    writeFileSync(join(dir,name),source,{flag:'wx'});
    appendFileSync(join(dir,'cases.tsv'),[name,'probe',...pairs.map(p=>p.join(':'))].join('\t')+'\n');
  }else{
    const code=compiler.compileBoundedFP64(source);
    const {probe}=await import('data:text/javascript,'+encodeURIComponent(code)+'#'+count);
    for(const [i,want] of pairs){
      if(want==='bounds')assert.throws(()=>probe(i),{name:'RangeError',message:'E_LAYOUT_BOUNDS'});
      else assert.equal(probe(i),want);
    }
    for(const bad of [1,1n<<63n])assert.throws(()=>probe(bad),TypeError);
  }
  count++;calls+=pairs.length;
 }
}
assert.equal(count,18);assert.equal(calls,981);
console.log((dir?'EXPORTED':'JS_PASS')+' runtime programs='+count+' calls='+calls);
