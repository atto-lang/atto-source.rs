// Abstract serialized handoff model; not native implementation refinement.
function verify() {
  const actions=["offer","claim","cancel","busy","poison"];
  const table={Local:{offer:["Offered","accepted"],claim:["Local","empty"],cancel:["Local","empty"]},Offered:{offer:["Offered","refused"],claim:["Claimed","taken"],cancel:["Returned","taken"]},Claimed:{offer:["Claimed","refused"],claim:["Claimed","terminal"],cancel:["Claimed","terminal"]},Returned:{offer:["Returned","refused"],claim:["Returned","terminal"],cancel:["Returned","terminal"]}};
  let traces=0,transitions=0,claimed=0,returned=0,poisoned=0,mutant=0;
  function run(trace){
    let phase="Local", poison=false, accepted=0, taken=0, prefix=[];
    for(const a of trace){
      const old=phase;
      let outcome;
      if(a==="poison"){poison=true;outcome="poison";}
      else if(poison){outcome="poisoned";}
      else if(a==="busy"){outcome="busy";}
      else{[phase,outcome]=table[phase][a];}
      if(outcome==="accepted")accepted++;
      if(outcome==="taken")taken++;
      if(accepted>1||taken>1||accepted!==taken+(phase==="Offered"?1:0))throw Error("conservation");
      prefix.push(a);
      const cut=prefix.indexOf("poison"), active=cut<0?prefix:prefix.slice(0,cut);
      const offer=active.indexOf("offer");
      const terminal=offer<0?undefined:active.slice(offer+1).find(x=>x==="claim"||x==="cancel");
      const expected=offer<0?"Local":terminal==="claim"?"Claimed":terminal==="cancel"?"Returned":"Offered";
      if(phase!==expected)throw Error("oracle mismatch");
      if(old==="Claimed"||old==="Returned"){if(phase!==old)throw Error("terminal reopened");}
      if(!poison&&old==="Claimed"&&a==="cancel")mutant++;
      transitions++;
    }
    traces++;claimed+=phase==="Claimed";returned+=phase==="Returned";poisoned+=poison;
  }
  function walk(prefix){if(prefix.length===7){run(prefix);return;}for(const a of actions)walk([...prefix,a]);}
  walk([]);
  if(!claimed||!returned||!mutant)throw Error("vacuous");
  return {traces,transitions,claimed,returned,poisoned,replayCancellationMutantDecisions:mutant};
}
console.log(JSON.stringify(verify()));
