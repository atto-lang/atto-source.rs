import assert from 'node:assert/strict';
const isEvent=k=>k==='THROW'||k==='RAISE';
const isStep=k=>k==='STEP'||isEvent(k);
function admitted(g,event){
  if(!g.length||g.length>256)return false;
  const deg=Array(g.length).fill(0);let found=-1,edges=0;
  for(let i=0;i<g.length;i++){
    const [k,ts]=g[i];if(isStep(k)!==(ts.length>0))return false;
    if(isEvent(k)){if(found!==-1)return false;found=i;}
    edges+=ts.length;if(edges>1024)return false;
    let prior=-1;for(const t of ts){if(t<=prior||t>=g.length)return false;prior=t;deg[t]++;}
  }
  if(found!==event)return false;
  const q=deg.flatMap((d,i)=>d===0?[i]:[]);for(let i=0;i<q.length;i++)for(const t of g[q[i]][1])if(--deg[t]===0)q.push(t);
  if(q.length!==g.length)return false;
  const work=[[0,false]],seen=new Set([0]);
  for(let i=0;i<work.length;i++){
    const [n,h]=work[i],issued=h||n===event;
    if(g[n][0]==='PROPAGATE'&&!issued)return false;
    for(const t of g[n][1]){const key=2*t+Number(issued);if(!seen.has(key)){seen.add(key);work.push([t,issued]);}}
  }
  return new Set(work.map(([n])=>n)).size===g.length;
}
function oracle(g,event){
  const es=g.flatMap(([k],i)=>isEvent(k)?[i]:[]);
  if(es.length>1||(es[0]??-1)!==event)return false;
  const reached=new Set();let ok=true;
  function visit(i,path){
    if(path.includes(i)){ok=false;return;}
    reached.add(i);const next=[...path,i];
    if(g[i][0]==='PROPAGATE'&&!next.includes(event))ok=false;
    for(const t of g[i][1])visit(t,next);
  }
  visit(0,[]);return ok&&reached.size===g.length;
}
const choices=[];
for(const k of ['STEP','THROW','RAISE'])for(let m=1;m<8;m++)choices.push([k,[0,1,2].filter(i=>m&(1<<i))]);
for(const k of ['RETURN','PROPAGATE','GAP'])choices.push([k,[]]);
let checks=0,accepted=0,denied=0;
for(const a of choices)for(const b of choices)for(const c of choices)for(const event of [-1,0,1,2]){
  const g=[a,b,c],want=oracle(g,event),got=admitted(g,event);assert.equal(got,want,JSON.stringify({g,event}));checks++;if(got)accepted++;else denied++;
}
const negatives=[[[['RETURN',[0]]],-1],[[['STEP',[]]],-1],[[['STEP',[1,1]],['RETURN',[]]],-1],[[['STEP',[2,1]],['RETURN',[]],['GAP',[]]],-1],[[['STEP',[1]],['STEP',[0,2]],['RETURN',[]]],-1],[[['RETURN',[]],['STEP',[1]]],-1],[[['THROW',[1]],['RAISE',[2]],['PROPAGATE',[]]],0],[[['STEP',[1]],['RETURN',[]],['GAP',[]]],-1]];
for(const [g,event] of negatives)assert.equal(admitted(g,event),false);
console.log(JSON.stringify({checks,accepted,denied,negativeControls:negatives.length}));
