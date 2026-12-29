// Single-generation serialized carrier handoff abstraction; not Rust refinement or weak-memory proof.
function verify(){
 function check(limit,mutant=""){
 const initial={phase:1,g:1,serial:0,carrier:0,wait:0,settled:false,retired:false,dispatches:0,parks:0};
 const key=s=>JSON.stringify(s),copy=s=>({...s});
 const publish=t=>{if(t.wait===1&&t.settled&&(t.retired||mutant==="early"))t.wait=2;};
 const edges=s=>{
  const e=[];const add=(op,f)=>{const t=copy(s);f(t);e.push([op,t]);};
  if(s.phase===1&&!s.carrier&&(!s.wait||mutant==="enter-pending")&&s.serial<limit)add("enter",t=>{t.carrier=++t.serial;});
  if(s.phase===1&&s.carrier&&!s.wait&&(s.serial<limit||mutant==="exhausted-park"))add("park",t=>{t.wait=1;t.settled=false;t.retired=false;t.parks++;});
  if(s.carrier&&(!s.wait||mutant==="plain-exit"))add("exit",t=>{t.carrier=0;});
  if(s.wait===1&&!s.settled)add("complete",t=>{t.settled=true;publish(t);});
  if(s.carrier&&(s.wait===1||s.wait===3)&&!s.retired)add("retire",t=>{if(mutant!=="retain-carrier")t.carrier=0;t.retired=true;if(t.wait===3)t.wait=0;else publish(t);});
  if(s.wait===2&&s.phase===1&&!s.carrier&&s.serial<limit)add("dispatch",t=>{t.wait=0;t.dispatches++;if(mutant!=="claim-gap")t.carrier=++t.serial;});
  if(s.phase===1)add("revoke",t=>{t.phase=2;if(t.wait)t.wait=t.retired?0:3;});
  if(s.phase===2&&!s.wait&&!s.carrier)add("reclaim",t=>{t.phase=0;});
  return e;
 };
 const invariant=s=>{
 if(s.wait===2&&(!s.retired||!s.settled||s.carrier||s.phase!==1))return "ready without exclusive ownership";
 if((s.wait===1||s.wait===3)&&!s.retired&&!s.carrier)return "unretired wait lost carrier";
 if(s.wait===3&&s.phase!==2)return "abandonment phase";
 if(s.wait===1&&s.retired&&s.carrier)return "retired wait retains carrier";
 if(s.wait&&s.serial>=limit)return "no serial reserved for resumption";
 if(s.phase===0&&(s.wait||s.carrier))return "premature reclaim";
 if(s.dispatches>s.parks)return "duplicate dispatch";
 return null;};
 const queue=[[initial,[]]],seen=new Set([key(initial)]);let transitions=0;
 for(let j=0;j<queue.length;j++){
 const [s,trace]=queue[j],err=invariant(s);if(err)return{error:err,trace};
 for(const [op,t]of edges(s)){transitions++;
 if(op==="dispatch"&&(!t.carrier||t.carrier<=s.serial))return{error:"dispatch without new carrier",trace:[...trace,op]};
 if(op==="enter"&&s.wait)return{error:"entry bypasses ready claim",trace:[...trace,op]};
 const k=key(t);if(!seen.has(k)){seen.add(k);queue.push([t,[...trace,op]]);}}
 }
 return{states:seen.size,transitions};
 }
 const profiles=[1,2,3,4,5].map(limit=>{const r=check(limit);if(r.error)throw Error(JSON.stringify(r));return{limit,...r};});
 const controls=["early","enter-pending","exhausted-park","plain-exit","retain-carrier","claim-gap"].map(m=>{const r=check(3,m);if(!r.error)throw Error("undetected "+m);return{mutant:m,...r};});
 return{profiles,controls};
}
console.log(JSON.stringify(verify(),null,2));
