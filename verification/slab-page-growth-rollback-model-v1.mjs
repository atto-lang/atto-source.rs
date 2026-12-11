// MODEL_ONLY: bounded capacity publication model; not a Rust refinement proof.
function verify(){
 let cases=0,denied=0,accepted=0; const mutants={};
 for(let h=0;h<=8;h++)for(let cap=h;cap<=8;cap++)for(let own=h;own<=8;own++)for(let payload=h;payload<=8;payload++)for(let n=1;n<=8-h;n++)for(let failures=0;failures<8;failures++){
  const before={h,cap,own,payload}; const needed=h+n;
  function step(m){
   let out={...before};const p=needed>cap?Math.min(8,Math.max(needed,cap*2)):cap;const o=needed>own?Math.min(8,Math.max(needed,own*2)):own;
   if(needed>own&&(failures&1))return [false,out];
   if(needed>cap&&(failures&2))return [false,out];
   if(m==="early-page")out.cap=p;
   if(m==="early-owner")out.own=o;
   if(needed>payload&&(failures&4))return [false,out];
   return [true,{h:needed,cap:p,own:o,payload:Math.max(payload,needed)}];
  }
  const expected=!(needed>own&&(failures&1)||needed>cap&&(failures&2)||needed>payload&&(failures&4));
  const [ok,out]=step("");
  if(ok!==expected||(!ok&&JSON.stringify(out)!==JSON.stringify(before))||(ok&&(out.h!==needed||out.cap<needed||out.own<needed||out.payload<needed)))throw Error("invariant");
  cases++;if(ok)accepted++;else denied++;
  for(const m of ["early-page","early-owner"]){const [success,after]=step(m);if(!success&&JSON.stringify(after)!==JSON.stringify(before)&&!mutants[m])mutants[m]={before,needed,failures,after};}
 }
 if(Object.keys(mutants).length!==2)throw Error("negative control survived");return {cases,accepted,denied,mutants};
}
console.log(JSON.stringify(verify()));
