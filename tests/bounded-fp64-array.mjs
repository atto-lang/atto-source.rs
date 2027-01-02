import {join} from 'node:path';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {runGuest,backend} from './fp64-guest.mjs';
const dir=mkdtempSync(join(tmpdir(),'atto-fp64-array-'));
let positives=0,negatives=0;
function run(source,expected,diagnostic){
 runGuest(dir,source,expected,diagnostic);
 if(diagnostic)negatives++;else positives++;
}
// This compiler takes larger programs on its ordinary array path and reports a
// wrong element as a type error. The other backends keep the bounded profile.
const ordinary=backend==='WASM';
const wrongType=ordinary?'E_TYPE':'E_LAYOUT_TYPE';
const beyondProfile=(source)=>ordinary?run(source,42):run(source,null,'E_SOURCE_LIMIT');
const fixture=(cells,body)=>'pub fnc main(): int { val Array<float> w = ['+cells.join(',')+']; '+body+' return 42; }';
const update='w[0] = w[0] - 0.0625 * (2.0 * (w[0] * 2.0 - 4.0) * 2.0);';
const learning=[1.0,1.5,1.75,1.875].map((v,i)=>update+' if w[0] neq '+(i===0?'1.0':v)+' then return 7; fi if w.get(1) neq 99.0 then return 8; fi').join('\n');
try{
 const train=fixture(['0.0','99.0'],learning);
 run(train,42);
 run(train.replace('w[0] neq 1.875','w[0] neq 1.75'),7);
 run(train.replaceAll('0.0625','-0.0625'),7);
 for(let n=1;n<=8;n++)for(let i=0;i<n;i++){
   const cells=Array.from({length:n},(_,j)=>(j+0.5).toString());
   const body='w['+i+'] = w['+i+'] * -2.0 + 0.25; '+cells.map((v,j)=>'if w['+j+'] neq '+(i===j?(-2*Number(v)+0.25):v)+' then return 9; fi').join(' ');
   run(fixture(cells,body),42);
 }
 for(const i of [-1,2,4294967296])for(const tail of ['w['+i+'] = 42.0;','if w.get('+i+') neq 1.0 then return 7; fi'])run(fixture(['1.0','2.0'],tail),null,'E_LAYOUT_BOUNDS');
 run(fixture([],'w[0] = 1.0;'),null,'E_LAYOUT_BOUNDS');
 run(fixture(['1'],' '),null,wrongType);
 run(fixture(['1.0'],'w[0] = 1;'),null,wrongType);
 beyondProfile(fixture(Array(257).fill('1.0'),'w[256] = 42.0; if w[256] neq 42.0 then return 7; fi if w[255] neq 1.0 then return 8; fi'));
 beyondProfile(fixture(['0.0'],'w[0] = '+ '('.repeat(33)+'1.0'+')'.repeat(33)+'; if w[0] neq 1.0 then return 7; fi'));
 beyondProfile(fixture(['1.0'],'w[0] = '+Array(70).fill('1.0').join(' + ')+'; if w[0] neq 70.0 then return 7; fi'));
 const large=Array(256).fill('0.0');
 run(fixture(large,'w[255] = 42.0; if w[255] neq 42.0 then return 7; fi if w[0] neq 0.0 then return 8; fi'),42);
 run(fixture(large,'w[256] = 1.0;'),null,'E_LAYOUT_BOUNDS');
 const step='w[0] = w[0] + 1.0; ';
 run(fixture(['0.0'],step.repeat(1023)+'if w[0] neq 1023.0 then return 7; fi'),42);
 beyondProfile(fixture(['0.0'],step.repeat(1025)+'if w[0] neq 1025.0 then return 7; fi'));
 assert.equal(positives,ordinary?45:41);assert.equal(negatives,ordinary?10:14);
 if(backend!=='EXPORT')console.log('ATTO_FP64_ARRAY_'+backend+'_PASS executions='+positives+' rejections='+negatives+' four_steps=1 neighbor_unchanged=1 ascent=1 wrong_oracle=1');
}finally{rmSync(dir,{recursive:true,force:true});}
