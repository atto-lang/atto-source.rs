// SOURCE_FREE_MODEL_ONLY. Two sequentially scheduled frames, two scalar captures.
// No actual compiler/allocator, generation tickets, concurrency, pinning or unwind implementation.
function verify(){
 // Two independent frames, two scalar captures and one activation flag.
 // Logical specification uses per-context tuples; implementation uses fixed words.
 const assert=(c,m)=>{if(!c)throw Error(m)};
 const initial={mem:Array(8).fill(0),logical:[[0,0,0,0],[0,0,0,0]]};
 const key=s=>JSON.stringify(s.logical);
 const queue=[initial], seen=new Set([key(initial)]);
 let attempts=0,accepted=0,denied=0;
 // lifecycle word: 0 empty, 1 reserved, 2 published, 3 parked, 4 invoked.
 const ops=["reserve","capture0","capture1","commit","rollback","park","resume","invoke","release"];
 const step=(s,i,op,v)=>{
   const old=s.logical[i], [phase,a,b,mask]=old;
   let want=null;
   switch(op){
    case "reserve":if(phase===0)want=[1,0,0,0];break;
    case "capture0":if(phase===1&&mask===0)want=[1,v,0,1];break;
    case "capture1":if(phase===1&&mask===1)want=[1,a,v,3];break;
    case "commit":if(phase===1&&mask===3)want=[2,a,b,3];break;
    case "rollback":if(phase===1)want=[0,0,0,0];break;
    case "park":if(phase===2)want=[3,a,b,3];break;
    case "resume":if(phase===3)want=[2,a,b,3];break;
    case "invoke":if(phase===2)want=[4,a,b,3];break;
    case "release":if(phase===4)want=[0,0,0,0];break;
   }
   const m=s.mem.slice(),off=4*i;
   let ok=false;
   if(op==="reserve"&&m[off]===0){m[off]=1;ok=true}
   if(op==="capture0"&&m[off]===1&&m[off+3]===0){m[off+1]=v;m[off+3]=1;ok=true}
   if(op==="capture1"&&m[off]===1&&m[off+3]===1){m[off+2]=v;m[off+3]=3;ok=true}
   if(op==="commit"&&m[off]===1&&m[off+3]===3){m[off]=2;ok=true}
   if((op==="rollback"&&m[off]===1)||(op==="release"&&m[off]===4)){m.fill(0,off,off+4);ok=true}
   if(op==="park"&&m[off]===2){m[off]=3;ok=true}
   if(op==="resume"&&m[off]===3){m[off]=2;ok=true}
   if(op==="invoke"&&m[off]===2){m[off]=4;ok=true}
   assert(ok===Boolean(want),"admission mismatch");
   assert(m.slice(4*(1-i),4*(1-i)+4).every((x,j)=>x===s.mem[4*(1-i)+j]),"sibling modified");
   if(!ok){assert(m.every((x,j)=>x===s.mem[j]),"denial mutated");return null}
   const logical=s.logical.slice();logical[i]=want;
   assert(m.every((x,j)=>x===logical[Math.floor(j/4)][j%4]),"refinement mismatch");
   return {mem:m,logical};
 };
 for(let k=0;k<queue.length;k++)for(let i=0;i<2;i++)for(const op of ops)for(const v of [1,2]){
   attempts++;const t=step(queue[k],i,op,v);
   if(!t){denied++;continue}accepted++;
   const h=key(t);if(!seen.has(h)){seen.add(h);queue.push(t)}
 }
 return {states:seen.size,attempts,accepted,denied};
}
console.log(JSON.stringify(verify()));
