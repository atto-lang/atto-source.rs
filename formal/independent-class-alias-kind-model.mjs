// Abstract bounded census model only; not Rust execution or compiler authentication.
function model(){
 let n=0,accepted=0,omission=0,kindBlind=0,typedBlind=0;
 // 5 sites, each either absent, shared or mutable. Independent source intent
 // and recorded kinds are compared; typed presence is separately enumerated.
 const decode=x=>Array.from({length:5},(_,i)=>Math.floor(x/3**i)%3);
 const bits=a=>a.reduce((m,x,i)=>m|(x?1<<i:0),0);
 for(let s=0;s<243;s++)for(let r=0;r<243;r++){
  const source=decode(s),report=decode(r);
  for(let typed=0;typed<32;typed++){
   const ok=s===r&&bits(report)===typed;
   const independent=source.every((x,i)=>x===report[i]&&Boolean(x)===Boolean(typed&(1<<i)));
   if(ok!==independent)throw Error("oracle disagreement");
   n++;if(ok)accepted++;
   if(!ok&&bits(report)===typed&&bits(source)===bits(report))kindBlind++;
   if(!ok&&s===r)typedBlind++;
   if(!ok&&s===r&&((typed&bits(report))===bits(report)))omission++;
  }
 }
 if(n!==1889568||accepted!==243||!kindBlind||!typedBlind||!omission)throw Error("coverage");
 return {n,accepted,denied:n-accepted,kindBlind,typedBlind,omission};
}
console.log(JSON.stringify(model()));
