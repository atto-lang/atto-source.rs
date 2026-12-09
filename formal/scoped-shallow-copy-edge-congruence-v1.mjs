// Abstract bounded alias-edge consistency model. Does not prove compiler provenance.
function verify(){
 const fields=[1,2], groups=[1,2,3];
 let cases=0,valid=0,denied=0,missed=0,mismatch=0,unrelatedFalseRejects=0;
 // Four observations of nested edges across root/path occurrences.
 for(let encoded=0;encoded<Math.pow(18,4);encoded++){
   let t=encoded;const edges=[];
   for(let i=0;i<4;i++){const n=t%18;t=Math.floor(t/18);edges.push({p:groups[Math.floor(n/6)],f:fields[Math.floor(n/3)%2],c:groups[n%3]});}
   const oracle=edges.every((a,i)=>edges.slice(i+1).every(b=>a.p!==b.p||a.f!==b.f||a.c===b.c));
   const seen=new Map();
   let accepted=true;
   for(const e of edges){const k=e.p+":"+e.f;if(seen.has(k)&&seen.get(k)!==e.c){accepted=false;break;}seen.set(k,e.c);}
   cases++;if(accepted)valid++;else denied++;
   if(accepted!==oracle)mismatch++;
   if(!oracle)missed++;
   if(oracle){const byParent=new Map();let ok=true;for(const e of edges){if(byParent.has(e.p)&&byParent.get(e.p)!==e.c)ok=false;byParent.set(e.p,e.c);}if(!ok)unrelatedFalseRejects++;}
 }
 if(mismatch||!missed||!unrelatedFalseRejects)throw Error("oracle or control failed");
 return{cases,valid,denied,mismatch,omittedCongruenceFalseGrants:missed,fieldInsensitiveFalseDenials:unrelatedFalseRejects};
}
console.log(JSON.stringify(verify(),null,2));
