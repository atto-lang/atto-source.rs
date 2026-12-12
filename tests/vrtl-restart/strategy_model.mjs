// Host-only differential strategy planner; not runtime supervision proof.
function verifyStrategies(){
 const alphabet=[-9223372036854775807n,-4n,-3n,-2n,-1n,0n,1n,2n,3n,4n,5n,6n,7n,8n,9n,9223372036854775807n];
 function oracle(remaining,cmd){
   if(cmd===-1n)return [remaining,remaining];
   if(cmd===-2n)return [4,0];
   if(cmd<0n||cmd>8n)return [remaining,-4];
   const code=Number(cmd),failed=code%3,strategy=Math.floor(code/3);
   const selected=[0,1,2].filter(i=>strategy===0?i===failed:strategy===1?true:i>=failed);
   return selected.length>remaining?[remaining,-3]:[remaining-selected.length,selected.reduce((m,i)=>m+(1<<i),0)];
 }
 function scalar(remaining,cmd,mut="normal"){
   if(cmd===-1n)return [remaining,remaining];
   if(cmd===-2n)return [4,0];
   if(cmd<0n||cmd>8n)return [mut==="invalid-charge"?remaining-1:remaining,-4];
   let mask=7,cost=3;
   if(cmd<3n){cost=1;mask=cmd===0n?1:cmd===1n?2:4;}
   if(cmd===7n){mask=mut==="wrong-scope"?7:6;cost=2;}
   if(cmd===8n){mask=4;cost=1;}
   if(mut==="charge-episode")cost=1;
   if(cost>remaining)return [mut==="partial-charge"?0:remaining,-3];
   return [remaining-cost,mask];
 }
 const q=[4],seen=new Set(q),mutants={"wrong-scope":0,"charge-episode":0,"partial-charge":0,"invalid-charge":0};
 let transitions=0,admitted=0,rejected=0;
 for(let i=0;i<q.length;i++){const s=q[i];for(const cmd of alphabet){
   const [n,o]=oracle(s,cmd),[m,p]=scalar(s,cmd);
   if(n!==m||o!==p||n<0||n>4)throw Error("refinement invariant");
   if(o===-3&&n!==s)throw Error("partial charge");
   if(cmd>=0n&&cmd<=8n){if(o>0)admitted++;else rejected++;}
   transitions++;
   for(const k of Object.keys(mutants)){const [a,b]=scalar(s,cmd,k);if(a!==n||b!==o)mutants[k]++;}
   if(!seen.has(n)){seen.add(n);q.push(n);}
 }}
 if(Object.values(mutants).some(v=>!v))throw Error("missing negative control");
 const traces=[[3n,-1n,7n,-1n,2n,0n,-1n,-2n,7n,7n,8n,-1n],[6n,1n,5n,-1n,-2n,8n,7n,2n,4n,-1n]];
 let seed=0x7841c927;
 for(let i=0;i<8;i++){const a=[];for(let j=0;j<24;j++){seed=(Math.imul(seed,1664525)+1013904223)>>>0;a.push(alphabet[(seed>>>16)%alphabet.length]);}traces.push(a);}
 const vectors=traces.map(mail=>{let s=4;const out=[];for(const cmd of mail){const [n,o]=oracle(s,cmd);s=n;out.push(String(o));}return {mail:mail.map(String),out};});
 return {states:q.length,transitions,admitted,rejected,mutants,vectors};
}
const r=verifyStrategies();
console.log(JSON.stringify({states:r.states,transitions:r.transitions,admitted:r.admitted,rejected:r.rejected,mutants:r.mutants,guestMessages:r.vectors.reduce((n,v)=>n+v.mail.length,0)}));
