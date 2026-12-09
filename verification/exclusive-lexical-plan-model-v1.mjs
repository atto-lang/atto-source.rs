// MODEL_ONLY: independent bounded control-flow reference; no Rust refinement.
function verify(){
 const ops=["pure","access","exit","unwind","suspend","escape","invalidate","unknown"];
 let valid=0,admitted=0,invalid=0,retained=0;const controls={};
 const end=x=>x==="exit"||x==="unwind";
 for(let mask=0;mask<512;mask++){
  const edges=Array.from({length:3},(_,i)=>Array.from({length:3},(_,j)=>j).filter(j=>mask&(1<<(3*i+j))));
  for(const a of ops)for(const b of ops)for(const c of ops){
   const labels=[a,b,c];
   if(labels.some((op,i)=>end(op)!==(edges[i].length===0))){invalid++;continue;}
   valid++;
   const seen=new Set([0]),q=[0];for(let i=0;i<q.length;i++)for(const j of edges[q[i]])if(!seen.has(j)){seen.add(j);q.push(j);}
   const safe=[...seen].every(i=>["pure","access","exit","unwind"].includes(labels[i]));
   const yes=safe&&[...seen].some(i=>labels[i]==="access")&&[...seen].some(i=>end(labels[i]));
   const r=Array.from({length:3},(_,i)=>Array.from({length:3},(_,j)=>i===j||edges[i].includes(j)));
   for(let k=0;k<3;k++)for(let i=0;i<3;i++)for(let j=0;j<3;j++)r[i][j] ||= r[i][k]&&r[k][j];
   const reachable=labels.filter((_,i)=>r[0][i]);
   const oracle=reachable.includes("access")&&reachable.some(end)&&!reachable.some(op=>["suspend","escape","invalidate","unknown"].includes(op));
   if(yes!==oracle)throw Error("oracle mismatch");
   if(yes)admitted++;else retained++;
   for(const bad of ["suspend","escape","invalidate","unknown"]){
    if(!yes&&reachable.includes("access")&&reachable.some(end)&&reachable.every(op=>["pure","access","exit","unwind",bad].includes(op))&&!controls[bad])controls[bad]={mask,labels};
   }
  }
 }
 if(Object.keys(controls).length!==4)throw Error("mutation survived");
 let evidenceCases=0,evidenceAdmitted=0;
 for(let code=0;code<3**7;code++){let v=code;const facts=[];for(let i=0;i<7;i++){facts.push(v%3);v=Math.floor(v/3);}const result=facts.every(x=>x===2);if(result!==(code===3**7-1))throw Error("fact gate");evidenceCases++;if(result)evidenceAdmitted++;}
 return {valid,invalid,admitted,retained,evidenceCases,evidenceAdmitted,controls};
}
console.log(JSON.stringify(verify()));
