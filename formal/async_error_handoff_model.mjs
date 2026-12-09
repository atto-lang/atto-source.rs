// Standalone bounded model; no production transfer or runtime proof.
function verify() {
 const check=(x,msg)=>{if(!x)throw Error(msg)};
 const copy=s=>JSON.parse(JSON.stringify(s));
 const key=s=>JSON.stringify(s);
 // Bounded protocol: two actors, two independent occurrences, max two offers
 // per occurrence. Single atomic abstract transition, not a distributed implementation.
 const actions=[];
 for(let a=0;a<2;a++){
  actions.push({op:"close",a});
  for(let i=0;i<2;i++){
   for(const op of ["trap","claim","discharge","offer"])actions.push({op,i,a});
   for(let t=0;t<=2;t++)for(const op of ["accept","cancel"])actions.push({op,i,a,t});
  }
 }
 function permitted(s,e){
  const x=s.slots[e.i];
  if(e.op==="close")return s.open[e.a]&&!s.slots.some(y=>y.owner===e.a&&y.phase!=="done");
  if(e.op==="accept")return x.phase==="pending"&&x.offer!==0&&x.offer===e.t&&x.owner!==e.a&&s.open[e.a];
  if(x.owner!==e.a||!s.open[e.a])return false;
  switch(e.op){
   case "trap":return x.phase==="pending"&&!x.offer&&x.origin==="Throw"&&!x.converted;
   case "claim":return x.phase==="pending"&&!x.offer;
   case "discharge":return x.phase==="claimed";
   case "offer":return x.phase==="pending"&&!x.offer&&x.seq<2&&s.open[1-e.a];
   case "cancel":return x.phase==="pending"&&x.offer!==0&&x.offer===e.t;
  }
  return false;
 }
 function step(s,e,mutant=""){
  let allowed=permitted(s,e);
  const x=s.slots[e.i];
  if(mutant==="stale_accept"&&e.op==="accept"&&x.phase==="pending"&&x.offer&&x.owner!==e.a&&s.open[e.a])allowed=true;
  if(mutant==="closed_accept"&&e.op==="accept"&&x.phase==="pending"&&x.offer&&x.offer===e.t&&x.owner!==e.a)allowed=true;
  if(!allowed)return null;
  const n=copy(s),y=n.slots[e.i];
  switch(e.op){
   case "close":n.open[e.a]=false;break;
   case "trap":y.converted=true;if(mutant==="trap_discharge")y.phase="done";break;
   case "claim":y.phase="claimed";break;
   case "discharge":y.phase="done";break;
   case "offer":y.seq++;y.offer=y.seq;if(mutant==="early_transfer")y.owner=1-e.a;break;
   case "cancel":y.offer=0;break;
   case "accept":y.owner=e.a;y.offer=0;break;
  }
  return n;
 }
 let assertions=0,states=0,edges=0,admitted=0,transfers=0,denials=0,mutants=new Set();
 const assert=(v,m)=>{assertions++;check(v,m)};
 for(const origin0 of ["Throw","Raise","Err"])for(const origin1 of ["Throw","Raise","Err"]){
  const initial={open:[true,true],slots:[origin0,origin1].map((origin,i)=>({origin,converted:false,phase:"pending",owner:i,seq:0,offer:0}))};
  const q=[initial],seen=new Set([key(initial)]);
  for(let k=0;k<q.length;k++){
   const s=q[k];states++;
   for(const e of actions){
    edges++;
    const n=step(s,e),allowed=permitted(s,e);
    assert((n!==null)===allowed,"admission");
    if(!n){denials++;}else{
     admitted++;
     const before=s.slots.filter(x=>x.phase!=="done").length,after=n.slots.filter(x=>x.phase!=="done").length;
     assert(after===before-(e.op==="discharge"?1:0),"conservation");
     for(let i=0;i<2;i++){
      const x=s.slots[i],y=n.slots[i];
      assert(x.origin===y.origin&&(!x.converted||y.converted),"origin/provenance");
      assert(y.phase==="done"||n.open[y.owner],"closed boundary");
      assert(y.seq>=x.seq&&y.seq<=2&&(!y.offer||y.offer===y.seq),"sequence");
      assert(x.owner===y.owner||(e.op==="accept"&&e.i===i&&y.owner===e.a),"atomic authority");
      if(e.i!==i)assert(key(x)===key(y),"sibling isolation");
     }
     if(e.op==="accept"){transfers++;assert(n.slots[e.i].offer===0,"receipt consumed");}
     const id=key(n);if(!seen.has(id)){seen.add(id);q.push(n)}
    }
    for(const m of ["stale_accept","closed_accept","trap_discharge","early_transfer"]){
     if(mutants.has(m))continue;
     const b=step(s,e,m);
     if(key(b)!==key(n))mutants.add(m);
    }
   }
  }
 }
 assert(mutants.size===4,"all mutation witnesses");
 return {states,edges,admitted,denials,transfers,assertions,mutants:mutants.size,scope:"bounded abstract atomic handoff; two actors, two occurrences, at most two offers each; no transport or runtime refinement"};
}
console.log(JSON.stringify(verify()));
