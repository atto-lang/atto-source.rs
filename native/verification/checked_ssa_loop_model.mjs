// MODEL ONLY: compare bounded loop semantics and loop-carried SSA slots.
const fit = n => n >= -8 && n <= 7 ? n : null;
const checked = n => { const w = ((n + 8) & 15) - 8; return w === n ? w : null; };
const prior = 42;
function oracle(start, deltas) {
  let x = start, i = 0;
  for (const d of deltas) {
    const v = fit(x+d);
    if (v === null) return [1, i, prior];
    x = v; i++;
  }
  return [0,i,x];
}
function ssa(start, deltas, mutant=-1) {
  const slots = [start];
  for (let i=0; i<deltas.length; i++) {
    const raw = slots[mutant===0 ? 0 : i] + deltas[i];
    let v = checked(raw);
    if (v===null && mutant===1) v = ((raw+8)&15)-8;
    if (v===null) return [1,i,mutant===2 ? slots[i] : prior];
    slots.push(v);
  }
  return [0,deltas.length,slots[mutant===3 ? Math.max(0,deltas.length-1) : deltas.length]];
}
const same = (a,b) => a.every((v,i)=>v===b[i]);
let cases=0, success=0, failure=0, zero=0;
const mutants=[0,0,0,0];
function walk(start, ds, depth) {
  const expected=oracle(start,ds);
  if(!same(expected,ssa(start,ds))) throw Error('loop mismatch');
  for(let m=0;m<4;m++) if(!same(expected,ssa(start,ds,m))) mutants[m]++;
  cases++; if(expected[0]) failure++; else success++;
  if(!ds.length) zero++;
  if(depth) for(let d=-8;d<=7;d++) {ds.push(d);walk(start,ds,depth-1);ds.pop();}
}
for(let a=-8;a<=7;a++) walk(a,[],4);
if(cases!==1118480 || success+failure!==cases || zero!==16 || mutants.some(v=>v===0)) throw Error('coverage');
console.log('CHECKED_SSA_LOOP_PASS '+JSON.stringify({cases,success,failure,zero,mutants}));
