// MODEL_ONLY: abstract exact snapshot tuple equality; no Rust refinement.
function verify(){
 const names=["source","compiler","dependencies","target","runtimeAbi","scope","evidence","cfg","parking","callEdges","memory"];
 const n=names.length;let cases=0,matched=0,rejected=0;const falseAccept=Array(n).fill(0);
 for(let v=0;v<3**n;v++){
  let k=v;const current=Array.from({length:n},()=>{const x=k%3;k=Math.floor(k/3);return x;});
  // 0 unchanged, 1 changed, 2 absent. Exact bounded tuple matching.
  const yes=current.every(x=>x===0);
  const oracle=v===0;
  if(yes!==oracle)throw Error("receipt mismatch");
  if(yes)matched++;else rejected++;
  for(let skip=0;skip<n;skip++)if(!yes&&current.every((x,i)=>i===skip||x===0))falseAccept[skip]++;
  cases++;
 }
 if(falseAccept.some(x=>x!==2))throw Error("negative control");
 return {cases,matched,rejected,negativeControls:n,falseAccept};
}
console.log(JSON.stringify(verify()));
