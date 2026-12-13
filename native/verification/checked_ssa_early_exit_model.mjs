// MODEL ONLY: pure checked scalar loop with break/continue and final publication.
const prior = 42;
const events = [['break',0], ['continue',0], ...Array.from({length:8}, (_,i)=>i-4).flatMap(d=>[['add',d],['sub',d]])];
const fit = n => n >= -4 && n <= 3;
const wrap = n => ((n + 4) & 7) - 4;
function reference(start, history) {
  let value=start, consumed=0;
  for(const [op,d] of history) {
    if(op==='break') return ['ok',consumed,value];
    if(op==='continue') { consumed++; continue; }
    const raw=op==='add' ? value+d : value-d;
    if(!fit(raw)) return ['trap',consumed,prior];
    value=raw; consumed++;
  }
  return ['ok',consumed,value];
}
function ssa(start, history, mutant=-1) {
  const slots=[start]; let i=0, status='active';
  while(i<history.length && status==='active') {
    const [op,d]=history[i], x=slots[i];
    if(op==='break' && mutant!==0) {status='ok'; break;}
    if(op==='continue' && mutant!==1) {slots.push(x); i++; continue;}
    const raw=op==='sub' ? x-d : x+(op==='continue' ? 1 : d);
    const next=wrap(raw);
    if(next!==raw && mutant!==2) {status='trap'; break;}
    slots.push(next); i++;
  }
  if(status==='trap') return ['trap',i,mutant===3 ? slots[i] : prior];
  return ['ok',i,slots[mutant===4 ? 0 : i]];
}
const same=(a,b)=>a.every((v,i)=>v===b[i]);
let cases=0, success=0, traps=0; const mutants=[0,0,0,0,0];
function visit(start,h,remaining) {
  const expected=reference(start,h);
  if(!same(expected,ssa(start,h))) throw Error('early-exit mismatch');
  for(let m=0;m<mutants.length;m++) if(!same(expected,ssa(start,h,m))) mutants[m]++;
  cases++; if(expected[0]==='ok') success++; else traps++;
  if(remaining) for(const event of events) {h.push(event); visit(start,h,remaining-1); h.pop();}
}
for(let start=-4;start<=3;start++) visit(start,[],4);
if(cases!==889208 || success+traps!==cases || mutants.some(n=>!n)) throw Error('coverage');
console.log('CHECKED_SSA_EARLY_EXIT_PASS '+JSON.stringify({cases,success,traps,mutants}));
