// Bounded arithmetic oracle for the 17 generator classes. Does not execute Rust.
function model(){
 const sizes=Array.from({length:17},(_,i)=>56+8*i), neighbors=[0,...sizes];
 const check=(a,b,msg)=>{if(a!==b)throw Error(msg+": "+a+" != "+b)};
 const sum=a=>a.reduce((n,e)=>n+e[0],0);
 const ok=a=>a.every((e,i)=>sizes.includes(e[0])&&!(i&&e[1]&&a[i-1][1]&&e[0]+a[i-1][0]<=184));
 let splitCases=0,closeCases=0,splitMerge=0,closeMerge=0,retained=0,mutantSplit=0,mutantClose=0;
 for(const old of sizes)for(const req of sizes)for(const l of neighbors)for(const r of neighbors)for(const spare of [false,true]){
  if(req>old||(l&&l+old<=184)||(r&&r+old<=184))continue;
  const before=[...(l?[[l,true]]:[]),[old,true],...(r?[[r,true]]:[])];
  let out=[...(l?[[l,true]]:[])];
  const rem=old-req;
  if(spare&&rem>=56){
   out.push([req,false]);
   const mutated=[...out,[rem,true],...(r?[[r,true]]:[])];
   if(!ok(mutated))mutantSplit++;
   if(r&&rem+r<=184){out.push([rem+r,true]);splitMerge++}
   else out.push([rem,true],...(r?[[r,true]]:[]));
  }else{out.push([old,false],...(r?[[r,true]]:[]));if(rem>=56&&!spare)retained++}
  check(sum(out),sum(before),"split conservation");check(ok(out),true,"split adjacency");
  splitCases++;
 }
 for(const c of sizes)for(const l of neighbors)for(const r of neighbors)for(const ll of neighbors)for(const rr of neighbors){
  if((!l&&ll)||(!r&&rr)||(l&&ll&&l+ll<=184)||(r&&rr&&r+rr<=184))continue;
  const before=[...(ll?[[ll,true]]:[]),...(l?[[l,true]]:[]),[c,false],...(r?[[r,true]]:[]),...(rr?[[rr,true]]:[])];
  const mutant=before.map(e=>[e[0],true]);if(!ok(mutant))mutantClose++;
  let middle=c,left=l,right=r;
  if(left&&left+middle<=184){middle+=left;left=0;closeMerge++}
  if(right&&right+middle<=184){middle+=right;right=0;closeMerge++}
  const out=[...(ll?[[ll,true]]:[]),...(left?[[left,true]]:[]),[middle,true],...(right?[[right,true]]:[]),...(rr?[[rr,true]]:[])];
  check(sum(out),sum(before),"close conservation");check(ok(out),true,"close adjacency");closeCases++;
 }
 if(!mutantSplit||!mutantClose)throw Error("negative control not detected");
 return {scope:"finite class arithmetic; no Rust implementation refinement",splitCases,closeCases,splitMerge,closeMerge,retained,mutantSplit,mutantClose};
}
console.log(JSON.stringify(model()));
