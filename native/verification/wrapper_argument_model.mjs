// MODEL_ONLY: eager argument evaluation and checked subtraction, not compiler execution.
const min = -(1n << 63n), max = (1n << 63n) - 1n;
const values = [min,min+1n,-2n,-1n,0n,1n,2n,max-1n,max];
const choices = [...values.map(value=>({value})), {trap:true}];
const equal = (a,b) => a.status===b.status && a.value===b.value && a.trace===b.trace;
function reference(args) {
  let trace='', vals=[];
  for(let i=0;i<3;i++) {
    trace += i;
    if(args[i].trap) return {status:i+1,value:null,trace};
    vals.push(args[i].value);
  }
  trace+='t';
  const result=vals[0]-vals[1];
  return result<min || result>max ? {status:4,value:null,trace} : {status:0,value:result,trace};
}
function direct(args, mutant=-1) {
  let trace='', vals=[];
  for(const i of mutant===0?[1,0,2]:mutant===1?[0,1]:[0,1,2]) {
    trace+=i;
    if(args[i].trap) return {status:i+1,value:null,trace};
    vals.push(args[i].value);
  }
  trace+='t';
  const raw=vals[0]-vals[1], narrow=BigInt.asIntN(64,raw);
  return raw!==narrow && mutant!==2 ? {status:4,value:null,trace} : {status:0,value:narrow,trace};
}
let cases=0, success=0, traps=0; const mutants=[0,0,0];
for(const a of choices) for(const b of choices) for(const c of choices) {
  const args=[a,b,c], expected=reference(args);
  if(!equal(expected,direct(args))) throw Error('wrapper mismatch');
  for(let m=0;m<3;m++) if(!equal(expected,direct(args,m))) mutants[m]++;
  cases++; if(expected.status===0) success++; else traps++;
}
if(cases!==1000 || success+traps!==cases || mutants.some(n=>!n)) throw Error('coverage');
console.log('WRAPPER_ARGUMENT_MODEL_PASS '+JSON.stringify({cases,success,traps,mutants}));
