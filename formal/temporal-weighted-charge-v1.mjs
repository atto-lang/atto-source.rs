// MODEL_ONLY: two slots, charges 1..3, total cap four, at most two active read/write loans. Atomic lifecycle, not runtime refinement, identity or liveness proof.
function explore(mutation="none") {
 const start={open:true,slots:[null,null],charge:0,active:0};
 const key=s=>JSON.stringify(s), queue=[start], seen=new Set([key(start)]);let edges=0, admitted=0, observations=0;
 const sizes=[1,2,3], cap=4, loanCap=2;
 const check=s=>{
   const live=s.slots.filter(x=>x&&!x.draining),draining=s.slots.filter(x=>x&&x.draining);
   const all=[...live,...draining],pins=all.reduce((n,x)=>n+x.readers+Number(x.writer),0);
   if(s.charge!==all.reduce((n,x)=>n+x.size,0)||s.charge>cap)return "charge conservation";
   if(s.active!==pins||pins>loanCap||all.some(x=>x.writer&&x.readers))return "lease conservation";
   if(!s.open&&live.length||draining.some(x=>!x.readers&&!x.writer))return "lifecycle";
   const reported=s.open||all.length?(s.charge-(mutation==="omit-draining"?draining.reduce((n,x)=>n+x.size,0):0)):mutation==="retired-zero"?0:null;
   if((!s.open&&!all.length?null:s.charge)!==reported)return "snapshot availability or charge";
   return null;
 };
 for(let k=0;k<queue.length;k++){
   const s=queue[k];observations++;const bad=check(s);if(bad)return {bad,edges,observations};
   for(const i of [0,1])for(const [op,size] of [...sizes.map(n=>["allocate",n]),["read",0],["write",0],["release-read",0],["release-write",0],["destroy",0],["stop",0]]){
     const t=JSON.parse(key(s));const x=t.slots[i];let ok=false;edges++;
     const settle=j=>{const a=t.slots[j];if(a?.draining&&(!a.readers&&!a.writer||mutation==="early-free")){t.charge-=a.size;t.slots[j]=null;}};
     if(op==="allocate"&&t.open&&!x&&t.charge+size<=cap){t.slots[i]={size,readers:0,writer:false,draining:false};t.charge+=size;ok=true;}
     if((op==="read"||op==="write")&&t.open&&x&&!x.draining&&!x.writer&&t.active<loanCap&&(op==="read"||!x.readers)){if(op==="read")x.readers++;else x.writer=true;t.active++;ok=true;}
     if(op==="release-read"&&x?.readers){x.readers--;t.active--;settle(i);ok=true;}
     if(op==="release-write"&&x?.writer){x.writer=false;t.active--;settle(i);ok=true;}
     if(op==="destroy"&&t.open&&x&&!x.draining){x.draining=true;settle(i);ok=true;}
     if(op==="stop"&&t.open){t.open=false;for(let j=0;j<2;j++){if(t.slots[j])t.slots[j].draining=true;settle(j);}ok=true;}
     if(!ok&&mutation==="denial-charge"&&op==="allocate")t.charge+=size;
     if(!ok&&key(t)!==key(s))return {bad:"denial not atomic",edges,observations};
     if(ok)admitted++;
     if(!seen.has(key(t))){seen.add(key(t));queue.push(t);}
   }
 }
 return {states:seen.size,edges,observations,admitted};
}
const baseline=explore(), mutants=['omit-draining','retired-zero','early-free','denial-charge'].map(m=>({m,...explore(m)}));
if(baseline.bad||mutants.some(m=>!m.bad))throw Error('model failed');
console.log('TEMPORAL_WEIGHTED_CHARGE_PASS',JSON.stringify({baseline,mutants}));
