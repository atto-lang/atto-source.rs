import assert from 'node:assert/strict';
import {mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {runGuest,backend} from './fp64-guest.mjs';

// Fixed-shape 2 -> 8 (square) -> 1. This host reference checks the
// unrolled guest; only the initial parameters and samples feed its updates.
const data=[[-1,-1,0],[-1,1,1],[1,-1,1],[1,1,0]];
const range=n=>Array.from({length:n},(_,i)=>i);
const hidden=range(8),params=range(33),batch=range(4);
const sum=xs=>xs.reduce((a,b)=>a+b);
function initial(seed){
 return params.map(()=>{seed=(Math.imul(1664525,seed)+1013904223)>>>0;return ((seed>>>28)-8)/16;});
}
function forward(w,[x,y,t]){
 const z=hidden.map(j=>w[3*j]*x+w[3*j+1]*y+w[3*j+2]);
 const out=sum(hidden.map(j=>w[24+j]*z[j]*z[j]))+w[32];
 return {z,out,error:out-t};
}
function loss(w){return sum(data.map(d=>forward(w,d).error**2))/4;}
function backward(w){
 const rows=data.map(d=>forward(w,d));
 return params.map(k=>sum(rows.map(({z,error},i)=>{
   if(k===32)return 0.5*error;
   if(k>=24)return 0.5*error*z[k-24]*z[k-24];
   const j=Math.floor(k/3);
   return error*w[24+j]*z[j]*(k%3===2?1:data[i][k%3]);
 })));
}

// Keep literals decimal even on frontends without exponent syntax.
function literal(x){
 assert.ok(Number.isFinite(x));
 if(Number.isInteger(x))return x+'.0';
 const [m,e]=String(Math.abs(x)).split('e-');
 return e===undefined?String(x):(x<0?'-':'')+'0.'+'0'.repeat(Number(e)-1)+m.replace('.','');
}
const b=i=>'b['+i+']';
const z=(i,j)=>b(33+i*8+j),err=i=>b(65+i),grad=k=>b(69+k);
const sample=(i,k)=>b(102+3*i+k),delta=(i,j)=>b(114+i*8+j);
function train(seed){
 let w=initial(seed);
 const cells=[...w,...Array(69).fill(0),...data.flat(),...Array(32).fill(0),91.25];
 const body=[];
 const put=(target,rhs)=>body.push(target+'='+rhs+';');
 const check=(target,x)=>body.push('if '+target+' neq '+literal(x)+' then return 7; fi');
 function emitForward(final){
   for(const i of batch){
     for(const j of hidden)put(z(i,j),b(3*j)+'*'+sample(i,0)+'+'+b(3*j+1)+'*'+sample(i,1)+'+'+b(3*j+2));
     const prediction=hidden.map(j=>b(24+j)+'*'+z(i,j)+'*'+z(i,j)).join('+')+'+'+b(32);
     put(err(i),final?prediction:prediction+'-'+sample(i,2));
   }
 }
 const start=loss(w);
 assert.ok(start>0.25);
 for(let epoch=0;epoch<4;epoch++){
   emitForward(false);
   for(const i of batch)for(const j of hidden)
     put(delta(i,j),err(i)+'*'+b(24+j)+'*'+z(i,j));
   const g=backward(w);
   for(const k of params){
     put(grad(k),batch.map(i=>{
       if(k===32)return '0.5*'+err(i);
       if(k>=24)return '0.5*'+err(i)+'*'+z(i,k-24)+'*'+z(i,k-24);
       return delta(i,Math.floor(k/3))+(k%3===2?'':'*'+sample(i,k%3));
     }).join('+'));
     const h=2**-18;
     const shift=d=>w.map((x,n)=>n===k?x+d:x);
     assert.ok(Math.abs((loss(shift(h))-loss(shift(-h)))/(2*h)-g[k])<1e-8);
     check(grad(k),g[k]);
   }
   const before=loss(w);
   for(const k of params){
     put(b(k),b(k)+'-0.125*'+grad(k));
     w[k]-=0.125*g[k];
     check(b(k),w[k]);
   }
   assert.ok(loss(w)<before);
 }
 emitForward(true);
 for(const i of batch){
   const {out}=forward(w,data[i]);
   check(err(i),out);
   assert.equal(Number(out>=0.5),data[i][2]);
 }
 for(const i of range(12))check(b(102+i),data.flat()[i]);
 check(b(146),91.25);
 assert.ok(loss(w)<0.005);
 const source='pub fnc main(): int { val Array<float> b = ['+cells.map(literal).join(',')+'];\n'+body.join('\n')+'\nreturn 42; }';
 assert.ok(source.length<65536 && body.length<=1024);
 return {source,start,end:loss(w)};
}
const dir=mkdtempSync(join(tmpdir(),'atto-fp64-mlp-'));
try{
 for(const seed of [3,31]){
   const {source,start,end}=train(seed);
   runGuest(dir,source,42);
   if(backend!=='EXPORT')console.log(backend+' seed='+seed+' start='+start+' mse='+end+' accuracy=4/4');
   if(seed===3)for(const [from,to] of [
     ['b[33]*b[33]','b[33]*b[34]'],
     ['b[65]*b[24]*b[33]','b[65]*b[25]*b[33]'],
     ['b[0]-0.125','b[0]+0.125'],
     ['b[32]-0.125*b[101]','b[32]-0.125*b[100]']
   ]){
     const bad=source.replace(from,to);assert.notEqual(bad,source);
     runGuest(dir,bad,7);
   }
 }
 if(backend!=='EXPORT')console.log('ATTO_MLP_'+backend+'_PASS weights=33 seeds=2 epochs=4 gradient_checks=264 mutants=4');
}finally{rmSync(dir,{recursive:true,force:true});}
