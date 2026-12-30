// SOURCE_FREE_MODEL_ONLY. Two inline records, at most three registration attempts, two generations.
// Linearized scalar captures and successful nonsuspending cleanup bodies; no recover, actual actor scheduling, destructors or allocator proof.
// A pin retains the context backing allocation, not a borrow of an individual capture. Composition checks are by construction.
function verifyMultiRecordDrain() {
 const assert=(b,m)=>{if(!b)throw Error(m)};
 const blank=g=>({g,phase:"free",serial:0,records:[],pending:null,trace:[],cause:"",result:0,pin:0});
 const initial=blank(0), key=JSON.stringify, q=[initial], seen=new Set([key(initial)]);
 const ops=["admit","reserve","init","commit","rollback","park","resume","return","cancel","fail","begin","complete","pop","pin","unpin","finish","release"];
 function step(s,g,op){
  if(g!==s.g)return null;
  const n={...s,records:s.records.map(r=>({...r})),pending:s.pending&&{...s.pending},trace:[...s.trace]};
  const top=n.records.at(-1), running=s.phase==="running", draining=s.phase==="draining";
  switch(op){
   case "admit":if(s.phase!=="free"||g===2)return null;return {...blank(g+1),phase:"running"};
   case "reserve":if(!running||s.pending||s.records.length===2||s.serial===3)return null;n.pending={id:++n.serial,initialized:false};break;
   case "init":if(!running||!n.pending||n.pending.initialized)return null;n.pending.initialized=true;break;
   case "commit":if(!running||!n.pending?.initialized)return null;n.records.push({id:n.pending.id,state:"active",value:10*g+n.pending.id});n.pending=null;break;
   case "rollback":if(!running||!n.pending)return null;n.pending=null;break;
   case "park":if(!running||s.pending)return null;n.phase="parked";break;
   case "resume":if(s.phase!=="parked")return null;n.phase="running";break;
   case "return":case "cancel":case "fail":
    if(!(running||(op==="cancel"&&s.phase==="parked"))||s.pending)return null;
    n.phase="draining";n.cause=op;n.result=op==="return"?42:0;break;
   case "begin":if(!draining||top?.state!=="active")return null;top.state="invoking";n.trace.push(top.id);break;
   case "complete":if(!draining||top?.state!=="invoking")return null;top.state="done";break;
   case "pop":if(!draining||top?.state!=="done")return null;n.records.pop();break;
   case "pin":if(!["running","parked"].includes(s.phase)||s.pin!==0||s.pending)return null;n.pin=1;break;
   case "unpin":if(s.pin!==1)return null;n.pin=2;break;
   case "finish":if(!draining||s.records.length||s.pending)return null;n.phase="terminal";break;
   case "release":if(s.phase!=="terminal"||s.pin===1)return null;return blank(g);
   default:throw Error(op);
  }
  return n;
 }
 function check(s){
  assert(s.records.length<=2&&s.serial<=3,"quota");
  assert(s.records.every((r,i)=>r.value===10*s.g+r.id&&r.id<=s.serial&&(i===0||s.records[i-1].id<r.id)),"capture/order");
  assert(new Set(s.trace).size===s.trace.length,"duplicate invoke");
  assert(s.trace.every((id,i)=>i===0||s.trace[i-1]>id),"not LIFO");
  assert(s.records.every(r=>(r.state==="active")===!s.trace.includes(r.id)),"activation");
  assert(s.records.slice(0,-1).every(r=>r.state==="active"),"non-top invocation");
  assert(!s.pending||s.phase==="running"&&s.pending.id===s.serial,"pending escape");
  assert(s.phase!=="terminal"||!s.records.length&&!s.pending,"terminal with obligations");
  assert(s.phase!=="free"||!s.records.length&&!s.pending&&s.pin===0,"free with obligations");
  assert(s.result===(s.cause==="return"?42:0),"result mutation");
 }
 let attempts=0,accepted=0,denied=0;
 for(let k=0;k<q.length;k++){
  const s=q[k];check(s);
  for(let g=0;g<=2;g++)for(const op of ops){
   attempts++;const t=step(s,g,op);if(!t){denied++;continue}
   accepted++;check(t);assert(g===s.g,"stale accepted");
   if(op==="park"||op==="resume")assert(key(s.records)===key(t.records),"capture lost");
   if(op==="pop")assert(s.records.at(-1).state==="done","drop before completion");
   if(op==="release")assert(s.phase==="terminal"&&s.pin!==1,"premature refund");
   if(op==="begin")assert(s.records.at(-1).id===t.trace.at(-1),"wrong LIFO selection");
   const h=key(t);if(!seen.has(h)){seen.add(h);q.push(t)}
  }
 }
 let controls=0,s=step(initial,0,"admit");
 const take=op=>{const t=step(s,s.g,op);assert(t,"expected "+op);s=t};
 const reject=(op,g=s.g)=>{assert(!step(s,g,op),"negative "+op);controls++};
 take("reserve");reject("commit");reject("park");take("init");take("commit");
 take("reserve");take("init");take("commit");reject("reserve");take("pin");take("park");take("cancel");
 reject("finish");reject("release");reject("resume");take("begin");reject("begin");reject("pop");take("complete");take("pop");
 take("begin");take("complete");take("pop");take("finish");reject("release");take("unpin");reject("unpin");take("release");take("admit");reject("reserve",1);
 // Product composition: every admitted local transition leaves the other context untouched.
 // Sample every reachable local state against every phase representative (not full product).
 const peers=Object.values(Object.fromEntries(q.map(x=>[x.phase,x])));
 let isolation=0;
 for(const x of q)for(const y of peers)for(const op of ops){
  const t=step(x,x.g,op);if(t){const pair=[x,y],out=[t,pair[1]];assert(key(out[1])===key(y),"other context changed");isolation++;}
 }
 // Compare complete drains against an independently constructed reverse-registration trace.
 let drains=0;
 for(const start of q) {
  if(!["running","parked"].includes(start.phase)||start.pending)continue;
  for(const cause of (start.phase==="parked"?["cancel"]:["return","cancel","fail"])) {
   const expected=start.records.map(r=>r.id).reverse();
   let x=step(start,start.g,cause);assert(x,"drain start");
   for(const id of expected){
    x=step(x,x.g,"begin");assert(x&&x.trace.at(-1)===id,"oracle invoke");
    x=step(x,x.g,"complete");assert(x,"oracle complete");
    x=step(x,x.g,"pop");assert(x,"oracle pop");
   }
   x=step(x,x.g,"finish");assert(x&&key(x.trace)===key(expected),"oracle complete trace");
   assert(x.result===(cause==="return"?42:0),"oracle result");
   if(start.pin===1){assert(!step(x,x.g,"release"),"oracle pin");x=step(x,x.g,"unpin");}
   x=step(x,x.g,"release");assert(x&&x.phase==="free","oracle release");
   drains++;
  }
 }
 return {states:seen.size,attempts,accepted,denied,negative_controls:controls,composition_checks:isolation,complete_drain_oracle_cases:drains};
}
console.log(JSON.stringify(verifyMultiRecordDrain()));
