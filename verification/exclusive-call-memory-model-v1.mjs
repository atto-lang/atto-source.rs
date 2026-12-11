// MODEL_ONLY: bounded call graph closure versus independent reachability.
function verify(){
 const n=3;let cases=0,accepted=0,denied=0,missing=0,parkingOnlyFalse=0,localOnlyFalse=0;
 for(let mask=0;mask<512;mask++){
  const adj=Array.from({length:n},(_,i)=>Array.from({length:n},(_,j)=>j).filter(j=>mask&(1<<(n*i+j))));
  const reach=Array.from({length:n},(_,i)=>Array.from({length:n},(_,j)=>i===j||adj[i].includes(j)));
  for(let k=0;k<n;k++)for(let i=0;i<n;i++)for(let j=0;j<n;j++)reach[i][j] ||= reach[i][k]&&reach[k][j];
  for(let bits=0;bits<64;bits++){
   // low three bits: direct memory preservation; high three: parking denial.
   const mem=Array.from({length:n},(_,i)=>!!(bits&(1<<i)));
   const park=Array.from({length:n},(_,i)=>!!(bits&(1<<(i+n))));
   const reverse=Array.from({length:n},()=>[]);
   for(let i=0;i<n;i++)for(const j of adj[i])reverse[j].push(i);
   const bad=mem.map((m,i)=>!m||park[i]);const q=bad.flatMap((b,i)=>b?[i]:[]);
   for(let pos=0;pos<q.length;pos++)for(const i of reverse[q[pos]])if(!bad[i]){bad[i]=true;q.push(i);}
   for(let i=0;i<n;i++){
    const oracle=reach[i].every((r,j)=>!r||(mem[j]&&!park[j]));
    if(!bad[i]!==oracle)throw Error("closure mismatch");
    cases++;if(oracle)accepted++;else denied++;
    if(!oracle&&reach[i].every((r,j)=>!r||!park[j]))parkingOnlyFalse++;
    if(!oracle&&mem[i]&&!park[i])localOnlyFalse++;
   }
  }
 }
 for(let i=0;i<81;i++){let x=i;const f=[];for(let j=0;j<4;j++){f.push(x%3);x=Math.floor(x/3);}if(f.every(v=>v===2)!==(i===80))throw Error("tri-state");if(i!==80)missing++;}
 if(!parkingOnlyFalse||!localOnlyFalse)throw Error("missing negative control");
 return {cases,accepted,denied,triStateCases:81,missing,parkingOnlyFalse,localOnlyFalse};
}
console.log(JSON.stringify(verify()));
