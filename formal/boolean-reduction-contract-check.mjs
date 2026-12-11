// Source-free reference checks for atto-spec/docs/CANONICAL_BOOLEAN_OPERATORS_V1.md.
// Not compiler execution, proof of name resolution, or actual array allocation evidence.
import assert from 'node:assert/strict';
const symbols = ['T','F','E','I']; // bool true/false, typed bool that fails, invalid static type
const ops=['And','Or','Xor'];
const forms=['scalar','array'];
const words=[[]];
for(let n=1;n<=6;n++) for(const w of words.filter(w=>w.length===n-1)) for(const s of symbols) words.push([...w,s]);
function model(op,form,w,mutant='none'){
 const trace=[];
 if((form==='scalar'&&w.length<2&&mutant!=='allowSmallScalar')||(w.includes('I')&&mutant!=='ignoreStatic'))return {kind:'reject',trace};
 let result=op==='And', truths=0;
 const evalIndices=Array.from(w.keys());
 if(mutant==='reverse')evalIndices.reverse();
 for(const i of evalIndices){
  trace.push(i);if(mutant==='doubleEval')trace.push(i);
  if(w[i]==='E')return {kind:'fault',trace};
  const v=w[i]==='T';truths+=Number(v);
  if(op==='And') result=result&&v;
  else if(op==='Or')result=result||v;
  else result=result!==v;
  if((form==='scalar'&&mutant!=='eagerScalar'||form==='array'&&mutant==='lazyArray')&&((op==='And'&&!result)||(op==='Or'&&result)))break;
 }
 if(op==='Xor'&&mutant==='exactlyOneXor')result=truths===1;
 return {kind:'value',value:result,trace};
}
// Independent oracle: locate the earliest fault or decisive scalar operand,
// then reduce only the reached prefix. Arrays always materialize first.
function oracle(op,form,w){
 if(w.includes('I')||(form==='scalar'&&w.length<2))return {kind:'reject',trace:[]};
 const fail=w.indexOf('E');
 const decisive=form==='scalar'&&op!=='Xor'?w.indexOf(op==='And'?'F':'T'):-1;
 const boundary=Math.min(fail<0?w.length:fail,decisive<0?w.length:decisive);
 const reached=w.slice(0,Math.min(w.length,boundary+1));
 const trace=Array.from(reached.keys());
 if(reached.includes('E'))return {kind:'fault',trace};
 const value=op==='And'?reached.every(s=>s==='T'):op==='Or'?reached.some(s=>s==='T'):reached.filter(s=>s==='T').length%2===1;
 return {kind:'value',value,trace};
}
const mutants=['allowSmallScalar','ignoreStatic','reverse','doubleEval','eagerScalar','lazyArray','exactlyOneXor'];
const witnesses=Object.fromEntries(mutants.map(m=>[m,0]));
const counts={reject:0,fault:0,value:0};
let comparisons=0;
for(const w of words)for(const op of ops)for(const form of forms){
 const expected=oracle(op,form,w);assert.deepEqual(model(op,form,w),expected,{op,form,w});
 counts[expected.kind]++;comparisons++;
 for(const m of mutants)if(JSON.stringify(model(op,form,w,m))!==JSON.stringify(expected))witnesses[m]++;
}
for(const [m,n] of Object.entries(witnesses))assert.ok(n>0,m);
assert.equal(comparisons,32766);
console.log(JSON.stringify({words:words.length,comparisons,counts,mutantWitnesses:witnesses},null,2));
