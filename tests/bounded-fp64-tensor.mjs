import {join} from 'node:path';
import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {runGuest,backend} from './fp64-guest.mjs';

// Qualification of real fixed owner-local FP64 storage, not a public tensor
// API. All row-major locations are statically specialized; the compiler must
// emit actual memory operations. No guest function/dynamic shape is admitted.
const dir=mkdtempSync(join(tmpdir(),'atto-fp64-tensor-'));
let executions=0,rejections=0,assertions=0;
function run(source,expected,diagnostic){
 runGuest(dir,source,expected,diagnostic);
 if(diagnostic)rejections++;else executions++;
}
// Keep literals decimal even on frontends without exponent syntax.
function literal(x){
 assert.ok(Number.isFinite(x));
 if(Number.isInteger(x))return x+'.0';
 const [m,e]=String(Math.abs(x)).split('e-');
 return e===undefined?String(x):(x<0?'-':'')+'0.'+'0'.repeat(Number(e)-1)+m.replace('.','');
}
function slot(i){return 'buf['+i+']';}
function guard(i,value,code=7){assertions++;return 'if '+slot(i)+' neq '+literal(value)+' then return '+code+'; fi';}
function fixture(cells,body){
 assert.ok(cells.length<=32);
 return 'pub fnc main(): int { val Array<float> buf = ['+cells.map(literal).join(',')+'];\n'+body.join('\n')+'\nreturn 42; }';
}
// Host oracle uses independent nested row/column arrays, not guest offsets.
const matrix=(m,n,f)=>Array.from({length:m},(_,i)=>Array.from({length:n},(_,j)=>f(i,j)));
const dot=(a,b,j)=>a.reduce((total,x,k)=>total+x*b[k][j],0);
function matmul(m,k,n,mutation=null){
 const a=matrix(m,k,(i,j)=>(i*3-j*2+1)/4);
 const b=matrix(k,n,(i,j)=>(i*2+j*3-2)/4);
 const a0=1,b0=a0+m*k,c0=b0+k*n;
 const cells=[93.5,...a.flat(),...b.flat(),...Array(m*n).fill(-77.5),-93.25];
 const body=[];
 for(let i=0;i<m;i++)for(let j=0;j<n;j++){
   const terms=[];
   for(let t=0;t<k;t++)terms.push(slot(a0+i*k+t)+' * '+slot(b0+t*n+((mutation==='wrong-column'&&i===0&&j===0&&t===0)?(j+1)%n:j)));
   const target=c0+i*n+j+(mutation==='wrong-address'&&i===0&&j===0?1:0);
   body.push(slot(target)+' = '+(terms.length?terms.join(' + '):'0.0')+';');
 }
 for(let i=0;i<m;i++)for(let j=0;j<n;j++){
   const want=dot(a[i],b,j)+(mutation==='wrong-oracle'&&i===0&&j===0?1:0);
   body.push(guard(c0+i*n+j,want));
 }
 for(let i=0;i<c0;i++)body.push(guard(i,cells[i],8));
 if(mutation==='canary')body.push(slot(cells.length-1)+' = 0.0;');
 body.push(guard(cells.length-1,cells.at(-1),9));
 return fixture(cells,body);
}
// A 2-input/2-output linear layer, two examples, squared-error SGD. Four
// independent weights, disjoint input/target/forward/gradient storage, two
// canaries. The guest never gets host-computed gradients as update operands.
function train(mutation=null){
 const x=[[1,0],[0,2]],y=[[1,-1],[4,2]];
 let w=[[0,0],[0,0]];
 const x0=1,w0=5,y0=9,p0=13,g0=17;
 const cells=[123.5,...x.flat(),...w.flat(),...y.flat(),...Array(8).fill(-99.5),-321.25];
 const body=[];
 let lastLoss=Infinity;
 const at=(base,i,j)=>slot(base+i*2+j);
 for(let epoch=0;epoch<3;epoch++){
   const p=matrix(2,2,(i,j)=>dot(x[i],w,j));
   const loss=p.flat().reduce((sum,v,i)=>sum+(v-y.flat()[i])**2,0);
   assert.ok(loss<lastLoss);lastLoss=loss;
   const gradient=matrix(2,2,(i,j)=>2*(x[0][i]*(p[0][j]-y[0][j])+x[1][i]*(p[1][j]-y[1][j])));
   for(let i=0;i<2;i++)for(let j=0;j<2;j++){
     body.push(at(p0,i,j)+' = '+at(x0,i,0)+' * '+at(w0,0,j)+' + '+at(x0,i,1)+' * '+at(w0,1,j)+';');
     body.push(guard(p0+i*2+j,p[i][j]));
   }
   for(let i=0;i<2;i++)for(let j=0;j<2;j++){
     body.push(at(g0,i,j)+' = 2.0 * ('+at(x0,0,i)+' * ('+at(p0,0,j)+' - '+at(y0,0,j)+') + '+at(x0,1,i)+' * ('+at(p0,1,j)+' - '+at(y0,1,j)+'));');
     body.push(guard(g0+i*2+j,gradient[i][j]));
   }
   w=matrix(2,2,(i,j)=>w[i][j]-0.0625*gradient[i][j]);
   for(let i=0;i<2;i++)for(let j=0;j<2;j++){
     const rate=mutation==='ascent'?' + 0.0625':' - 0.0625';
     const other=mutation==='gradient-address'&&i===0&&j===0?at(g0,i,1):at(g0,i,j);
     body.push(at(w0,i,j)+' = '+at(w0,i,j)+rate+' * '+other+';');
     body.push(guard(w0+i*2+j,w[i][j]));
   }
 }
 const finalPrediction=matrix(2,2,(i,j)=>dot(x[i],w,j));
 const finalLoss=finalPrediction.flat().reduce((sum,v,i)=>sum+(v-y.flat()[i])**2,0);
 assert.ok(finalLoss<lastLoss && w.flat().every(v=>v!==0));
 for(let i=0;i<2;i++)for(let j=0;j<2;j++){
   body.push(at(p0,i,j)+' = '+at(x0,i,0)+' * '+at(w0,0,j)+' + '+at(x0,i,1)+' * '+at(w0,1,j)+';');
   body.push(guard(p0+i*2+j,finalPrediction[i][j]));
 }
 for(const i of [0,1,2,3,4,9,10,11,12,21])body.push(guard(i,cells[i],8));
 return fixture(cells,body);
}
// A quadratic unit on bipolar inputs learns XOR. The host unrolls a fixed
// schedule and checks results. All forward, reverse and SGD steps operate
// on guest memory. Slots 0..1 weights, 2..5 projections, 6..9 residuals,
// 10..11 gradients, 12..23 training triples, 24 canary.
function xorTraining(initial,mutation=''){
 const samples=[[-1,-1,0],[-1,1,1],[1,-1,1],[1,1,0]];
 const cells=[...initial,...Array(10).fill(0),...samples.flat(),91.25];
 const body=[];
 const square=x=>x*x;
 const predict=(w,[a,b])=>square(w[0]*a+w[1]*b);
 const loss=w=>samples.reduce((sum,s)=>sum+square(predict(w,s)-s[2]),0)/4;
 const feature=(i,j)=>slot(12+3*i+j);
 const projection=i=>'buf[0] * '+feature(i,0)+' + buf[1] * '+feature(i,1);
 let w=initial.slice();
 assert.ok(loss(w)>0.2);
 for(let epoch=0;epoch<7;epoch++){
   for(let i=0;i<4;i++){
     const z=slot(2+i);
     body.push(z+' = '+projection(i)+';');
     body.push(slot(6+i)+' = '+z+' * '+z+' - '+feature(i,2)+';');
   }
   // d mean((z^2-y)^2)/dw = sum((z^2-y)*z*x), batch size 4.
   const gradient=[];
   for(let j=0;j<2;j++){
     const terms=samples.map((s,i)=>slot(6+i)+' * '+slot(2+i)+' * '+feature(i,j));
     body.push(slot(10+j)+' = '+terms.join(' + ')+';');
     gradient.push(samples.reduce((acc,[a,b,y])=>{
       const z=w[0]*a+w[1]*b;
       return acc+(z*z-y)*z*[a,b][j];
     },0));
     // Independent central differences check both partials at every step.
     const h=2**-18;
     const shift=d=>w.map((x,k)=>j===k?x+d:x);
     const numeric=(loss(shift(h))-loss(shift(-h)))/(2*h);
     assert.ok(Math.abs(gradient[j]-numeric)<1e-8);
     body.push(guard(10+j,gradient[j]));
   }
   for(let j=0;j<2;j++){
     body.push(slot(j)+' = '+slot(j)+' - 0.125 * '+slot(10+j)+';');
     w[j]-=0.125*gradient[j];
     body.push(guard(j,w[j]));
   }
 }
 for(let i=0;i<4;i++){
   const z=slot(2+i);
   body.push(z+' = '+projection(i)+';',z+' = '+z+' * '+z+';');
   const prediction=predict(w,samples[i]);
   assert.equal(Number(prediction>=0.5),samples[i][2]);
   body.push(guard(2+i,prediction));
 }
 body.push(guard(24,91.25));
 assert.ok(body.length<=128);
 assert.ok(loss(w)<0.0001);
 const source=fixture(cells,body);
 if(!mutation){
   run(source,42);
   if(backend!=='EXPORT')console.log('XOR initial='+initial+' epochs=7 accuracy=4/4 mse='+loss(w));
   return;
 }
 const [before,after]=mutation;
 const changed=source.replace(before,after);
 assert.notEqual(changed,source);
 return changed;
}
try{
 for(let m=0;m<=3;m++)for(let k=0;k<=3;k++)for(let n=0;n<=3;n++)run(matmul(m,k,n),42);
 run(matmul(2,2,2,'wrong-oracle'),7);
 run(matmul(2,2,2,'wrong-column'),7);
 run(matmul(2,2,2,'wrong-address'),7);
 run(matmul(2,2,2,'canary'),9);
 run(train(),42);
 run(train('ascent'),7);
 run(train('gradient-address'),7);
 // No aliasing by out-of-range truncation even if attempted by generated code.
 run(fixture([1,2],['buf[4294967296] = 0.0;']),null,'E_LAYOUT_BOUNDS');
 run(fixture([1,2],['buf[-1] = 0.0;']),null,'E_LAYOUT_BOUNDS');
 assert.equal(executions,71);assert.equal(rejections,2);
 if(backend!=='EXPORT')console.log('ATTO_FP64_TENSOR_'+backend+'_PASS executions='+executions+' rejections='+rejections+' authored_guards='+assertions+' matmul_shapes=64 training_epochs=3 weight_cells=4 mutants=6');
 const asymmetric=[0.25,-0.125];
 xorTraining([0.25,-0.25]);
 xorTraining(asymmetric);
 for(const mutation of [
   ['buf[2] * buf[2]','buf[2] + buf[2]'],
   ['buf[6] * buf[2] * buf[12]','buf[6] * buf[12]'],
   ['buf[0] - 0.125','buf[0] + 0.125'],
   ['buf[1] - 0.125 * buf[11]','buf[1] - 0.125 * buf[10]']
 ])run(xorTraining(asymmetric,mutation),7);
 assert.equal(executions,77);
 if(backend!=='EXPORT')console.log('ATTO_XOR_'+backend+'_PASS runs=2 gradient_checks=28 mutants=4');
}finally{rmSync(dir,{recursive:true,force:true});}
