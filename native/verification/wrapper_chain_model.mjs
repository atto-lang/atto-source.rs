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
function resolve(graph, mutant=-1) {
  const memo=new Map();
  for(let start=0;start<graph.length;start++) {
    if(graph[start]<0) continue;
    let at=start, terminal=null;
    const path=[], seen=new Set();
    while(true) {
      if(memo.has(at)) {terminal=memo.get(at);break;}
      if(graph[at]===-1) {terminal=at;break;}
      if(graph[at]===-2) {if(mutant===0) terminal=at;break;}
      if(seen.has(at)) {if(mutant===1) terminal=at;break;}
      seen.add(at);path.push(at);at=graph[at];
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
