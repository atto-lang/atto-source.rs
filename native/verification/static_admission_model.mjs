// Exhaustive four-bit abstraction model; not execution of the Rust compiler.
import assert from 'node:assert/strict';
const LO=-8, HI=7, VALUES=Array.from({length:16},(_,i)=>i+LO), OPS=['+','-','*'];
const OVERFLOW=Symbol('overflow'), UNKNOWN=Symbol('unknown');
function math(op,x,y) {
  switch(op) { case '+': return x+y; case '-': return x-y; case '*': return x*y || 0; default: throw new Error('unknown operation'); }
}
function oracle(op,x,y) { const n=math(op,x,y); return n>=LO&&n<=HI?n:OVERFLOW; }
function abstract(op,x,y) {
  if(x===OVERFLOW||y===OVERFLOW)return OVERFLOW;
  if(x===UNKNOWN||y===UNKNOWN)return UNKNOWN;
  const n=math(op,x,y), wrapped=((n+8)&15)-8;
  return wrapped===n?wrapped:OVERFLOW;
}
let count=0,rejected=0,known=0,unknown=0;
const mutants=[0,0];
for(const op1 of OPS)for(const op2 of OPS)for(const a of VALUES)for(const b of VALUES)for(const c of VALUES)for(let mask=0;mask<8;mask++) {
  const first=oracle(op1,a,b), second=first===OVERFLOW?first:oracle(op2,first,c);
  const [x,y,z]=[a,b,c].map((v,i)=>mask&(1<<i)?v:UNKNOWN);
  const ab=abstract(op1,x,y), result=abstract(op2,ab,z);
  if(result===OVERFLOW){assert.equal(second,OVERFLOW);rejected++;}
  else if(result!==UNKNOWN){assert.equal(second,result);known++;}
  else unknown++;
  if(ab===OVERFLOW&&first===OVERFLOW)mutants[0]++;
  if(ab===OVERFLOW&&z===UNKNOWN)mutants[1]++;
  count++;
}
assert.equal(count,294912);assert.equal(rejected+known+unknown,count);assert.ok(mutants.every(n=>n>0));
console.log(`STATIC_ADMISSION_MODEL_PASS cases=${count} rejected=${rejected} known=${known} unknown=${unknown} mutants=[${mutants.join(', ')}]`);
