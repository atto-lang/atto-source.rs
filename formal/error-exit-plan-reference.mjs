// Source-free bounded reference, not compiler/guest evidence.
function verifyExitPlanReference() {
  const slots=4, budget=4;
  let histories=0,edges=0,checks=0,exits=0,accepted=0,rejected=0;
  const assert=(b,msg)=>{checks++;if(!b)throw Error(msg)};
  const defects=["retain_moved","release_outgoing","forward_release","omit_release"];
  let failures=Object.fromEntries(defects.map(d=>[d,0]));
  const historiesQueue=[{events:[],used:0,active:[]}];
  for(let q=0;q<historiesQueue.length;q++){
    const {events,used,active}=historiesQueue[q];histories++;
    // Independent oracle: determine final live slots from the last touch of
    // each slot, not by replaying the implementation's active vector.
    const touches=Array.from({length:slots},()=>null);
    for(let i=0;i<events.length;i++){
      const e=events[i];if(e.kind==="move")touches[e.src]={live:false,at:i};
      touches[e.dst]={live:true,at:i};
    }
    const logical=touches.flatMap((t,i)=>t?.live?[{slot:i,at:t.at}]:[]).sort((a,b)=>b.at-a.at).map(t=>t.slot);
    assert(JSON.stringify(active.slice().reverse())===JSON.stringify(logical),"live order");
    for(const outgoing of [-1,0,1,2,3]){
      exits++;
      const ok=outgoing===-1||logical.includes(outgoing);
      const got=outgoing===-1||active.includes(outgoing);
      assert(ok===got,"exit admission");
      if(!ok){rejected++;continue;}accepted++;
      const expected=logical.filter(x=>x!==outgoing);
      const actual=active.filter(x=>x!==outgoing).reverse();
      assert(JSON.stringify(actual)===JSON.stringify(expected),"cleanup order");
      const mutants={
        retain_moved:events.map(e=>e.dst).filter(x=>x!==outgoing).reverse(),
        release_outgoing:active.slice().reverse(),
        forward_release:active.filter(x=>x!==outgoing),
        omit_release:actual.slice(1)
      };
      for(const d of defects)if(JSON.stringify(mutants[d])!==JSON.stringify(expected))failures[d]++;
    }
    if(events.length===budget)continue;
    for(let dst=0;dst<slots;dst++){
      for(const src of [-1,0,1,2,3]){
        edges++;
        const ok=(used&(1<<dst))===0&&(src===-1||active.includes(src));
        const oracle=touches[dst]===null&&(src===-1||logical.includes(src));
        assert(ok===oracle,"event admission");
        if(!ok)continue;
        historiesQueue.push({events:[...events,{kind:src===-1?"allocate":"move",src,dst}],used:used|(1<<dst),active:[...active.filter(x=>x!==src),dst]});
      }
    }
  }
  assert(Object.values(failures).every(n=>n>0),"mutation coverage");
  return {histories,edges,exits,accepted,rejected,checks,failures};
}
console.log(JSON.stringify(verifyExitPlanReference()));
