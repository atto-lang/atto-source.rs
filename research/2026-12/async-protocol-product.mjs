// Finite asynchronous two-party protocol pilot. Not source compiler admission.
// Model: FIFO channels, bounded capacity, no failures, no fairness guarantee.
import assert from 'node:assert/strict';
const terminal = {done:true, edges:[]};
const edge = (dir,msg,to) => ({dir,msg,to});
function explore(left,right,capacity=1) {
  if (!Number.isInteger(capacity)||capacity<1||capacity>2) throw Error('capacity');
  const machines=[left,right];
  for(const m of machines) {
    if(!Object.hasOwn(m,'s')||Object.keys(m).length>8) throw Error('states');
    for(const v of Object.values(m)) {
      if(typeof v.done!=='boolean'||!Array.isArray(v.edges)||v.edges.length>8|| (v.done&&v.edges.length)) throw Error('state');
      for(const e of v.edges) if(!['send','receive'].includes(e.dir)||!['req','reply'].includes(e.msg)||!Object.hasOwn(m,e.to)) throw Error('transition');
    }
  }
  const initial={pc:['s','s'],queues:[[],[]]};
  const seen=new Set(),todo=[initial];let deadlocks=0,successes=0,orphans=0;
  while(todo.length) {
    const s=todo.pop(),key=JSON.stringify(s);if(seen.has(key))continue;seen.add(key);
    const nodes=s.pc.map((p,i)=>machines[i][p]);
    if(nodes.every(n=>n.done)) {if(s.queues.every(q=>!q.length))successes++;else orphans++;continue;}
    let enabled=0;
    for(let i=0;i<2;i++) for(const e of nodes[i].edges) {
      const queue=e.dir==='send'?i:1-i;const q=s.queues[queue];
      if(e.dir==='send'?q.length>=capacity:q[0]!==e.msg)continue;
      const n={pc:[...s.pc],queues:s.queues.map(q=>[...q])};n.pc[i]=e.to;
      if(e.dir==='send')n.queues[queue].push(e.msg);else n.queues[queue].shift();
      todo.push(n);enabled++;
    }
    if(!enabled)deadlocks++;
  }
  return {states:seen.size,deadlocks,successes,orphans};
}
const node=(...edges)=>({done:false,edges});
const a={s:node(edge('send','req','w')),w:node(edge('receive','reply','d')),d:terminal};
const b={s:node(edge('receive','req','w')),w:node(edge('send','reply','d')),d:terminal};
const bothSend={s:node(edge('send','reply','w')),w:node(edge('receive','req','d')),d:terminal};
const bothReceive={s:node(edge('receive','reply','w')),w:node(edge('send','req','d')),d:terminal};
const cases=[
  [a,b,0,1,0],
  [a,bothSend,0,1,0], // both send first is legal with distinct FIFO queues
  [bothReceive,b,1,0,0],
  [a,{...b,w:node(edge('send','req','d'))},1,0,0],
  [{s:node(edge('send','req','d')),d:terminal},{s:terminal},0,0,1],
];
for(const [l,r,d,s,o] of cases)for(const cap of [1,2]) {
  const result=explore(l,r,cap);assert.equal(result.deadlocks,d);assert.equal(result.successes,s);assert.equal(result.orphans,o);
}
assert.throws(()=>explore(a,{...b,w:node(edge('send','reply','missing'))}));
assert.throws(()=>explore(a,b,0));
console.log(JSON.stringify({scenario_capacity_checks:10,invalid_model_controls:2}));
