// Research prototype; NOT normative or guest evidence.
// Multiparty session types for actor communication; https://arxiv.org/abs/2105.06973
// atto-source.rs#517 and atto-borrow-checker.rs#52 own typed protocol admission. This finite synchronous product model checks a restricted two-party abstraction; it deliberately does not model asynchronous mailboxes or claim general deadlock freedom.
// Run: node research/2026-12/protocol-product-model.mjs
function test(){
 const assert=(v,m)=>{if(!v)throw Error(m)};
 function product(left,right){
  const pending=[["s","s"]],seen=new Set(),dead=[];while(pending.length){const [a,b]=pending.pop(),key=JSON.stringify([a,b]);if(seen.has(key))continue;seen.add(key);
   const x=left[a],y=right[b];if(!x||!y)throw Error("unknown state");
   if(x.done&&y.done)continue;
   const moves=[];for(const p of x.edges)for(const q of y.edges)if(p.msg===q.msg&&((p.dir==="send"&&q.dir==="receive")||(p.dir==="receive"&&q.dir==="send")))moves.push([p.to,q.to]);
   if(!moves.length)dead.push(key);else pending.push(...moves);
  }return dead;
 }
 const edge=(dir,msg,to)=>({dir,msg,to}),end={done:true,edges:[]};
 const l={s:{edges:[edge("send","req","w")]},w:{edges:[edge("receive","reply","d")]},d:end};
 const r={s:{edges:[edge("receive","req","w")]},w:{edges:[edge("send","reply","d")]},d:end};
 assert(product(l,r).length===0,"handshake");
 assert(product(l,l).length===1,"both send");
 assert(product(l,{...r,w:{edges:[edge("send","wrong","d")]}}).length===1,"wrong reply");
 assert(product(l,{...r,w:end}).length===1,"early close");
 const ll={...l,w:{edges:[edge("receive","reply","s"),edge("receive","finish","d")]}},rr={...r,w:{edges:[edge("send","reply","s"),edge("send","finish","d")]}};
 assert(product(ll,rr).length===0,"reachable cyclic product terminates analysis");
 let rejected=false;try{product(l,{...r,w:{edges:[edge("send","reply","missing")]}})}catch{rejected=true}assert(rejected,"dangling state");
 return {cases:6,scope:"finite synchronous rendezvous product; no fairness, liveness or async mailbox proof"};
}
console.log(JSON.stringify(test()));

// Finite completion-reachability analysis: not an asynchronous mailbox or liveness proof.
function analyzeCompletion(left,right){
 const valid=m=>{
  const names=Object.keys(m);
  if(names.length>64||!Object.hasOwn(m,"s"))throw Error("invalid state count/start");
  let count=0;
  for(const id of names){
   const s=m[id];
   if(!s||!Array.isArray(s.edges)||(s.done!==undefined&&typeof s.done!=="boolean")||(s.done&&s.edges.length))throw Error("invalid terminal/state");
   count+=s.edges.length;if(count>256)throw Error("edge budget");
   for(const e of s.edges)if(!e||!["send","receive"].includes(e.dir)||typeof e.msg!=="string"||!e.msg||typeof e.to!=="string"||!Object.hasOwn(m,e.to))throw Error("invalid transition");
  }
 };
 valid(left);valid(right);
 const start=JSON.stringify(["s","s"]), todo=[start], graph=new Map(), reverse=new Map(), terminals=new Set(), deadlocks=[];
 while(todo.length){
  const key=todo.pop();if(graph.has(key))continue;
  const [a,b]=JSON.parse(key),x=left[a],y=right[b],next=new Set();
  if(x.done&&y.done)terminals.add(key);
  else for(const p of x.edges)for(const q of y.edges)if(p.msg===q.msg&&p.dir!==q.dir)next.add(JSON.stringify([p.to,q.to]));
  graph.set(key,next);
  if(!next.size&&!terminals.has(key))deadlocks.push(key);
  for(const k of next){if(!reverse.has(k))reverse.set(k,new Set());reverse.get(k).add(key);if(!graph.has(k))todo.push(k);}
 }
 const canFinish=new Set(terminals), work=[...terminals];
 while(work.length){for(const p of reverse.get(work.pop())??[])if(!canFinish.has(p)){canFinish.add(p);work.push(p);}}
 return {reachable:graph.size,deadlocks:deadlocks.sort(),cannotFinish:[...graph.keys()].filter(k=>!canFinish.has(k)).sort()};
}
function completionTests(){
 const check=(p,m)=>{if(!p)throw Error(m);};
 const e=(dir,msg,to)=>({dir,msg,to}), end={done:true,edges:[]}, l={s:{edges:[e("send","go","d")]},d:end}, r={s:{edges:[e("receive","go","d")]},d:end};
 check(analyzeCompletion(l,r).cannotFinish.length===0,"terminal reachable");
 const a={s:{edges:[e("send","loop","s")]}},b={s:{edges:[e("receive","loop","s")]}};
 let z=analyzeCompletion(a,b);check(z.deadlocks.length===0&&z.cannotFinish.length===1,"closed cycle not deadlock but no completion");
 const al={s:{edges:[e("send","loop","s"),e("send","go","d")]},d:end},bl={s:{edges:[e("receive","loop","s"),e("receive","go","d")]},d:end};
 z=analyzeCompletion(al,bl);check(z.deadlocks.length===0&&z.cannotFinish.length===0,"possible completion not inevitable");
 const forkL={s:{edges:[e("send","go","d"),e("send","bad","stuck")]},d:end,stuck:{edges:[e("send","loop","stuck")]}};
 const forkR={s:{edges:[e("receive","go","d"),e("receive","bad","stuck")]},d:end,stuck:{edges:[e("receive","loop","stuck")]}};
 z=analyzeCompletion(forkL,forkR);check(z.reachable===3&&z.deadlocks.length===0&&z.cannotFinish.length===1,"successful alternative does not hide closed branch");
 z=analyzeCompletion(l,{s:{edges:[e("send","go","d")]},d:end});check(z.deadlocks.length===1&&z.cannotFinish.length===1,"deadlock distinct");
 let rejected=0;for(const invalid of [{...l,hidden:{edges:[e("send","x","missing")]}},{...l,d:{done:true,edges:[e("send","x","s")]}},{s:{edges:[e("invalid","x","s")]}},{...l,s:{edges:Array(257).fill(e("send","go","d"))}}]){try{analyzeCompletion(invalid,r)}catch{rejected++;}}check(rejected===4,"malformed or oversized model rejected");
 return {cases:9,scope:"bounded synchronous product; existential terminal reachability, not fairness or inevitable termination"};
}
console.log(JSON.stringify(completionTests()));
