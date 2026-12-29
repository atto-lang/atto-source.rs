// MODEL ONLY: independent interval oracle vs narrow checked SSA join.
// No production compiler, loop, side-effect or concurrency certification.
const fit = x => x >= -8 && x <= 7 ? x : null;
const checked = x => { const w = ((x + 8) & 15) - 8; return w === x ? w : null; };
const same = (a,b) => a[0] === b[0] && a[1] === b[1];
const prior = 42;
let cases=0, pass=0, fail=0;
const mutants=[0,0,0,0];
for (const cond of [false,true])
for (let a=-8;a<=7;a++) for (let b=-8;b<=7;b++)
for (let c=-8;c<=7;c++) for (let d=-8;d<=7;d++) {
  const first=fit(cond ? a+b : a-c);
  const last=first===null ? null : fit(first+d);
  const expected=last===null ? [1,prior] : [0,last];
  function ssa(mut=-1) {
    const left=checked(a+b), right=checked(a-c);
    let phi=cond ? left : right;
    if (mut===0) phi=cond ? right : left;
    if (mut===1 && (left===null || right===null)) return [1,prior];
    if (mut===2 && phi===null) phi=(((cond ? a+b : a-c)+8)&15)-8;
    if (phi===null) return [1,prior];
    const next=checked(phi+d);
    return next===null ? [1,mut===3 ? phi : prior] : [0,next];
  }
  if (!same(expected,ssa())) throw Error('join mismatch');
  for(let m=0;m<mutants.length;m++) if(!same(expected,ssa(m))) mutants[m]++;
  cases++; if(last===null) fail++; else pass++;
}
if(cases!==131072 || pass+fail!==cases || mutants.some(x=>!x)) throw Error('coverage');
console.log('CHECKED_SSA_JOIN_PASS '+JSON.stringify({cases,pass,fail,mutants}));
