// Bounded scalar-flow traversal reference, not Rust execution.
import assert from 'node:assert/strict';
const cache=new Map();
function trees(n){
  if(cache.has(n))return cache.get(n);
  const out=n===1?[['int'],['name','a'],['name','b'],['call']]:trees(n-1).map(t=>['neg',t]);
  for(let a=1;a<n-1;a++)for(const x of trees(a))for(const y of trees(n-1-a))out.push(['bin',x,y]);
  cache.set(n,out);return out;
}
function recursive(t){
  switch(t[0]){
    case 'int':return [['compute']];
    case 'name':return [['read',t[1]],['compute']];
    case 'call':throw new Error('unsupported call');
    case 'neg':return [...recursive(t[1]),['compute']];
    default:return [...recursive(t[1]),...recursive(t[2]),['compute']];
  }
}
function iterative(t,limit,mutant=0){
  const pending=[[t,false]],out=[];
  function emit(op){if(out.length>=limit&&mutant!==2)throw new Error('budget');out.push(op);}
  while(pending.length){
    const [node,done]=pending.pop(),k=node[0];
    if(k==='call')throw new Error('unsupported call');
    if(done||k==='int')emit(['compute']);
    else if(k==='name'){emit(['read',node[1]]);emit(['compute']);}
    else if(k==='neg')pending.push([node,true],[node[1],false]);
    else {let [,left,right]=node;if(mutant===1)[left,right]=[right,left];pending.push([node,true],[right,false],[left,false]);}
  }
  return out;
}
function outcome(fn){try{return fn();}catch(e){if(e.message==='budget'||e.message==='unsupported call')return null;throw e;}}
const same=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
let cases=0,accepted=0,rejected=0,order=0,budget=0;
for(let n=1;n<8;n++)for(const t of trees(n)){
  const want=outcome(()=>recursive(t));
  for(let cap=0;cap<15;cap++){
    const expected=want!==null&&want.length<=cap?want:null;
    assert.deepEqual(outcome(()=>iterative(t,cap)),expected);
    cases++;if(expected===null)rejected++;else accepted++;
    if(!same(outcome(()=>iterative(t,cap,1)),expected))order++;
    if(!same(outcome(()=>iterative(t,cap,2)),expected))budget++;
  }
}
assert.ok(order&&budget);
console.log(`FLOW_ORDER_PASS cases=${cases} accepted=${accepted} rejected=${rejected} order_mutant=${order} budget_mutant=${budget}`);
