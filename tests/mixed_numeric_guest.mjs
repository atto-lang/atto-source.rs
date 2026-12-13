import assert from 'node:assert/strict';
import {writeFile,readFile,mkdtemp,rm} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
const compiler=resolve(process.env.ATTOC || 'target/release/attoc');
const work=await mkdtemp(join(tmpdir(),'atto-mixed-numeric-'));
const mask=(i,f)=>Number(i==f)+2*Number(i!=f)+4*Number(i<f)+8*Number(i<=f)+16*Number(i>f)+32*Number(i>=f);
const ops=['eq','neq','<','<=','>','>='];
const reversed=[0,1,4,5,2,3];
const fn=(name,rev)=>'fnc '+name+'(int i,float f):int { return '+ops.map((op,k)=>'('+ (rev?'f '+op+' i':'i '+op+' f')+' ? '+(1<<(rev?reversed[k]:k))+' : 0)').join(' + ')+'; }';
const ints=[-(1n<<63n),-(1n<<63n)+1n,-9007199254740993n,-1n,0n,1n,9007199254740993n,(1n<<63n)-1n];
const floats=[['0.0/0.0',NaN],['1.0/0.0',Infinity],['-1.0/0.0',-Infinity],['-0.0',-0],['0.0',0],['0.5',0.5],['-0.5',-0.5],['9007199254740992.0',9007199254740992],['-9223372036854775808.0',-(2**63)],['9223372036854775808.0',2**63]];
let cases=0;
try {
 for(const i of ints) {
  const checks=floats.map(([src,f],k)=>'if left('+i+','+src+') neq '+mask(i,f)+' || right('+i+','+src+') neq '+mask(i,f)+' then return '+(k+1)+'; fi').join(' ');
  const source=join(work,'guest.atto'); await writeFile(source,fn('left',false)+fn('right',true)+'pub fnc main():int { '+checks+' return 42; }');
  const wasm=join(work,'guest.wasm'); const js=join(work,'guest-'+cases+'.mjs');
  for(const [args,out] of [[[],wasm],[['--emit=js'],js]]) {
   const r=spawnSync(compiler,[...args,source,'-o',out],{encoding:'utf8',timeout:30000});
   assert.equal(r.status,0,r.stderr);
  }
  const mod=new WebAssembly.Module(await readFile(wasm));
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const guest=new WebAssembly.Instance(mod).exports;assert.equal(guest.main(),42n);assert.equal(guest.panic_code.value,0);
  const esm=(await import(pathToFileURL(js).href)).instantiate().exports;
  assert.equal(esm.main(),42n);assert.equal(esm.panic_code.value,0);
  cases+=floats.length;
 }
 console.log('PASS mixed numeric Wasm and ESM comparison pairs (all six predicates, both directions): '+cases);
} finally { await rm(work,{recursive:true,force:true}); }
