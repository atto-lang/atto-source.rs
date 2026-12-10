// MODEL_ONLY: memoized identity-chain resolution versus bounded path oracle.
// Node states: leaf (-1), opaque (-2), or identity edge to another node.
function oracle(graph, start) {
  if(graph[start]<0) return null;
  let at=start;
  for(let step=0;step<=graph.length;step++) {
    if(graph[at]===-1) return at;
    if(graph[at]===-2) return null;
    at=graph[at];
  }
  return null;
}
function resolve(graph, mutant=-1, stats=null, order=null) {
  const memo=new Map();
  for(const start of order??graph.keys()) {
    if(graph[start]<0) continue;
    let at=start, terminal=null;
    const path=[], seen=new Set();
    while(true) {
      if(stats) stats.steps++;
      if(memo.has(at)) {terminal=memo.get(at);break;}
      if(graph[at]===-1) {terminal=at;break;}
      if(graph[at]===-2) {if(mutant===0) terminal=at;break;}
      if(seen.has(at)) {if(mutant===1) terminal=at;break;}
      seen.add(at);path.push(at);at=graph[at];
      if(stats) stats.edges++;
      if(mutant===2) {terminal=graph[at]===-1?at:null;break;}
    }
    for(const p of path) memo.set(p,terminal);
  }
  return graph.map((_,i)=>memo.get(i)??null);
}
let graphs=0, sites=0, resolved=0;const mutants=[0,0,0];
function visit(g,n) {
  if(g.length<n) {for(let edge=-2;edge<n;edge++){g.push(edge);visit(g,n);g.pop();}return;}
  const expected=g.map((_,i)=>oracle(g,i)), actual=resolve(g);
  if(expected.some((v,i)=>v!==actual[i])) throw Error('resolution disagreement');
  for(let m=0;m<3;m++) {const bad=resolve(g,m);mutants[m]+=expected.filter((v,i)=>v!==bad[i]).length;}
  graphs++;sites+=n;resolved+=expected.filter(v=>v!==null).length;
}
for(let n=1;n<=5;n++) visit([],n);
if(graphs!==18247||sites!==89629||mutants.some(x=>!x)) throw Error('coverage '+JSON.stringify({graphs,sites,resolved,mutants}));
console.log('WRAPPER_CHAIN_MODEL_PASS '+JSON.stringify({graphs,sites,resolved,mutants}));

// MODEL_ONLY: apply the target map to call edges and synthetic call sites.
// A leaf/opaque node is never changed. Identity bodies stay identity bodies.
function rewriteGraph(graph, map) {
  return graph.map(edge=>edge<0 ? edge : (map[edge]??edge));
}
function checkFixedpoint(graph) {
  const stats={steps:0,edges:0};
  const forward=resolve(graph,-1,stats);
  const reverse=resolve(graph,-1,null,[...graph.keys()].reverse());
  if(forward.some((v,i)=>v!==reverse[i])) throw Error('order dependence');
  const eligible=graph.filter(edge=>edge>=0).length;
  if(stats.edges>eligible || stats.steps>2*eligible) throw Error('linear traversal bound');
  const next=rewriteGraph(graph,forward);
  const nextMap=resolve(next);
  if(nextMap.some((v,i)=>v!==forward[i])) throw Error('target changed');
  if(rewriteGraph(next,nextMap).some((v,i)=>v!==next[i])) throw Error('non-idempotent body');
  for(let callee=0;callee<graph.length;callee++) {
    const rewritten=forward[callee]??callee;
    if((nextMap[rewritten]??rewritten)!==rewritten) throw Error('non-idempotent call site');
    if(forward[callee]!==null && graph[rewritten]!==-1) throw Error('nonleaf target');
  }
  return stats;
}
let fixedGraphs=0, fixedSites=0;
function walkFixed(g,n) {
  if(g.length<n) {for(let edge=-2;edge<n;edge++){g.push(edge);walkFixed(g,n);g.pop();}return;}
  checkFixedpoint(g); fixedGraphs++; fixedSites+=n;
}
for(let n=1;n<=5;n++) walkFixed([],n);
if(fixedGraphs!==18247||fixedSites!==89629) throw Error('fixed-point coverage');
const n=4096;
const longChain=Array.from({length:n},(_,i)=>i===n-1?-1:i+1);
const longCycle=Array.from({length:n},(_,i)=>(i+1)%n);
const incomingCycle=Array.from({length:n},(_,i)=>i===n-1?n-2:i+1);
const opaqueChain=longChain.map((v,i)=>i===n-1?-2:v);
const large=[longChain,longCycle,incomingCycle,opaqueChain].map(checkFixedpoint);
console.log('WRAPPER_CHAIN_FIXEDPOINT_PASS '+JSON.stringify({graphs:fixedGraphs,sites:fixedSites,large}));
