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
