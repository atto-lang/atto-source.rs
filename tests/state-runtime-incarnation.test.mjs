import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createStateRuntime} from './browser/state-runtime.mjs';

// Independent two-incarnation model. Each instance has one identically
// addressed container, two live tickets, and at most two issued tickets.
// All aborts model the trusted host after synchronous physical unwind.
const init=()=>({closed:false,terminal:'',issued:0,live:[]});
const initial=[init(),init()];
const key=JSON.stringify;
const actions=[0,1].flatMap(i=>[
  ['enter',i,0],['enter',i,1],['retire',i],['complete',i],['abort',i],
  ...[0,1].flatMap(owner=>[1,2].map(id=>['leave',i,owner,id]))]);
function step(s,[op,i,arg,id]){
  const t=structuredClone(s), a=t[i];let event=null;
  if(op==='enter'){
    if(a.closed||a.live.length===2||a.live.some(x=>x.mode===1||arg===1))return {ok:false,t,event};
    a.live.push({id:++a.issued,mode:arg});event={kind:'enter',containerId:1,mode:arg};
  }else if(op==='leave'){
    const n=a.live.findIndex(x=>x.id===id);
    if(arg!==i||n<0)return {ok:false,t,event};
    const [loan]=a.live.splice(n,1);event={kind:'leave',containerId:1,mode:loan.mode};
  }else if(op==='retire'){
    if(!a.closed){a.closed=true;event={kind:'retire',containerId:1};}
  }else if(op==='complete'){
    if(a.terminal==='abort'||a.live.length)return {ok:false,t,event};
    if(!a.terminal){a.closed=true;a.terminal='complete';event={kind:'complete'};}
  }else if(op==='abort'){
    if(!a.terminal){a.closed=true;a.terminal='abort';a.live=[];event={kind:'abort'};}
  }
  return {ok:true,t,event};
}
function replay(path){
  let s=initial;
  const events=[[],[]],tickets=[new Map(),new Map()];
  const rt=events.map(e=>createStateRuntime({maxContainers:1,maxTickets:2,onEvent:x=>e.push(x)}));
  for(let i=0;i<2;i++){rt[i].imports.state_register(0);assert.deepEqual(events[i],[{kind:'register',containerId:1,actorIncarnation:rt[i].snapshot().actorIncarnation}]);}
  assert.notEqual(rt[0].snapshot().actorIncarnation,rt[1].snapshot().actorIncarnation);
  for(const action of path){
    const [op,i,arg,id]=action,{ok,t,event}=step(s,action);
    const counts=events.map(e=>e.length);let accepted=true;
    try{
      if(op==='enter'){
        const ticket=rt[i].imports.state_enter(0,arg);
        tickets[i].set(t[i].issued,ticket);
      }else if(op==='leave')rt[i].imports.state_leave(tickets[arg].get(id)??0n);
      else if(op==='retire')rt[i].beginRetire(0);
      else rt[i][op]();
    }catch(e){accepted=false;assert.match(String(e),/E_STATE_RUNTIME/);}
    assert.equal(accepted,ok,key({s,action}));
    for(let j=0;j<2;j++){
      const a=t[j],snap=rt[j].snapshot();
      assert.equal(snap.active,a.live.length);
      assert.equal(snap.retired,!!a.terminal);
      assert.equal(snap.quiescent,!!a.terminal&&a.live.length===0);
      assert.equal(rt[j].quiescent(0),a.closed&&a.live.length===0);
      assert.deepEqual(events[j].slice(counts[j]),j===i&&event?[event]:[]);
    }
    s=t;
  }
  return s;
}
test('two runtime incarnations: bounded differential and exact event conservation',()=>{
  const q=[{s:initial,path:[]}], seen=new Set([key(initial)]);
  let edges=0, accepted=0, rejected=0, operations=0, foreign=0, terminal=0;
  for(let n=0;n<q.length;n++){
    const {s,path}=q[n];if(s.every(x=>x.terminal))terminal++;
    for(const a of actions){
      const [op,i,arg,id]=a;
      if(op==='enter'&&s[i].issued===2)continue;
      const {ok,t}=step(s,a),p=[...path,a];
      assert.equal(key(replay(p)),key(t));edges++;operations+=p.length;
      if(ok)accepted++;else rejected++;
      if(op==='leave'&&i!==arg&&s[arg].live.some(x=>x.id===id)){assert.equal(ok,false);foreign++;}
      if(!seen.has(key(t))){seen.add(key(t));q.push({s:t,path:p});}
    }
  }
  const result={states:seen.size,edges,accepted,rejected,operations,foreign,terminal};
  console.log(JSON.stringify(result));
  assert.deepEqual(result,{states:576,edges:9216,accepted:3648,rejected:5568,operations:55680,foreign:672,terminal:36});
});
