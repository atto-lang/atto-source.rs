// Bounded abstract generation model; one submission per generation. External quiescence is a trusted event, not an implementation proof.
function verify(){
 const run=(n,limit,mutant="")=>{
  const initial={g:Array.from({length:n},()=>({e:0,p:0,w:0,r:false,o:0,used:false,quiet:false})),commits:Array(n).fill(0),dispatches:Array(n).fill(0)};
  // p: 0 free, 1 live, 2 revoked; w: 0 none,1 pending,2 ready,3 abandoned.
  const key=s=>JSON.stringify(s),clone=s=>JSON.parse(key(s));
  const canWrite=(s,i,e)=>s.g[i].p===1&&(s.g[i].e===e||mutant==="stale-write");
  const publish=x=>{if(x.p===1&&x.w===1&&x.r&&x.o)x.w=2;};
  const edges=s=>{
   const es=[];const add=(op,i,f)=>{const t=clone(s);f(t,t.g[i]);es.push([op+" "+i,t]);};
   for(let i=0;i<n;i++){
    const x=s.g[i];
    if(x.p===0&&(x.e<limit||mutant==="wrap"))add("start",i,(_,y)=>{y.e=y.e===limit?1:y.e+1;y.p=1;y.used=false;y.quiet=false;y.r=false;y.o=0;});
    if(canWrite(s,i,x.e)&&!x.used){
     add("immediate",i,(t,y)=>{y.used=true;t.commits[i]++;});
     add("park",i,(_,y)=>{y.used=true;y.w=1;y.r=false;y.o=0;});
    }
    if(x.w===1&&!x.o)add("admit",i,(t,y)=>{y.o=1;t.commits[i]++;publish(y);});
    if(x.w===1&&!x.o)add("cancel",i,(_,y)=>{y.o=2;publish(y);});
    if((x.w===1||x.w===3)&&!x.r)add("retire",i,(_,y)=>{y.r=true;if(y.w===3)y.w=0;else publish(y);});
    if(x.w===2)add("dispatch",i,(t,y)=>{t.dispatches[i]++;y.w=0;});
    if(x.p===1)add("revoke",i,(_,y)=>{y.p=2;if(y.w!==0&&mutant!=="miss-abandon"){y.w=y.r?0:3;}});
    if(x.p===2&&!x.quiet)add("external quiescence",i,(_,y)=>{y.quiet=true;});
    if(x.p===2&&x.quiet&&(x.w===0||mutant==="early-reclaim"))add("reclaim",i,(_,y)=>{y.p=0;});
   }
   return es;
  };
  const todo=[[initial,[]]],seen=new Set([key(initial)]);let transitions=0,identityChecks=0;
  for(let j=0;j<todo.length;j++){
   const [s,trace]=todo[j];
   for(let i=0;i<n;i++){
    const x=s.g[i];
    for(let e=0;e<=limit+1;e++){identityChecks++;if(canWrite(s,i,e)!==(x.p===1&&x.e===e))return{error:"stale generation authorized",trace:[...trace,"write "+i+" epoch "+e]};}
    if(x.p===0&&x.w!==0)return{error:"reclaimed with live credit",trace};
    if(x.w===2&&(x.p!==1||!x.r||!x.o))return{error:"revoked or unretired ready continuation",trace};
    if(x.w===3&&(x.p!==2||x.r))return{error:"invalid abandonment",trace};
    if(x.p===2&&x.w===1)return{error:"revocation left active waiter",trace};
    if(s.commits[i]>x.e||s.dispatches[i]>x.e)return{error:"duplicate per-generation effect",trace};
   }
   for(const [op,t]of edges(s)){
    transitions++;
    if(t.g.some((x,i)=>x.e<s.g[i].e||op==="start "+i&&x.e===s.g[i].e))return{error:"generation reuse",trace:[...trace,op]};
    const z=key(t);if(!seen.has(z)){seen.add(z);todo.push([t,[...trace,op]]);}
   }
  }
  return{states:seen.size,transitions,identityChecks};
 };
 const profiles=[];for(const n of [1,2])for(const limit of [1,2]){const r=run(n,limit);if(r.error)throw Error(JSON.stringify(r));profiles.push({n,limit,...r});}
 const controls=[];for(const mutant of ["stale-write","miss-abandon","early-reclaim","wrap"]){const r=run(1,2,mutant);if(!r.error)throw Error("undetected "+mutant);controls.push({mutant,...r});}
 return{profiles,controls};
}
console.log(JSON.stringify(verify(),null,2));
