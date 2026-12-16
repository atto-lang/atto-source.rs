// Abstract finite checker, not compiler refinement or runtime loan machinery.
// Six path cells: two source, two vacant destination, two unrelated.
// Group zero means absent; nonzero means modeled shared descendant identity.
// Snapshot/epoch and exact field coverage are required, and active loans/send deny.
function check(){
  const same=(x,y)=>x.length===y.length&&x.every((v,i)=>v===y[i]);
  const count=(x,g)=>x.filter(v=>v===g).length;
  const valid=(a,b,r,mutant="none")=>{
    if(r.send||r.loan||r.epoch>=3||r.mask!==3&&mutant!=="missingCoverage")return false;
    if((r.epoch!==r.claimEpoch||!same(a,r.snapshot))&&mutant!=="stale")return false;
    if(!a[0]||!a[1]||a[2]||a[3])return false;
    const expected=[a[0],a[1],a[0],a[1],a[4],a[5]];
    if(mutant==="partialInstall")expected[3]=0;
    if(mutant==="unrelatedWrite")expected[4]=(a[4]+1)%4;
    return same(expected,b);
  };
  let cases=0,admitted=0,denied=0,violations=0,decisions=0;
  const mutants={missingCoverage:0,stale:0,partialInstall:0,unrelatedWrite:0};
  for(let layout=0;layout<4096;layout++){
    const a=Array.from({length:6},(_,i)=>(layout>>(2*i))&3);
    const good=[a[0],a[1],a[0],a[1],a[4],a[5]];
    const proposals=[good,[a[0],a[1],a[0],0,a[4],a[5]],[a[0],a[1],a[0],a[1],(a[4]+1)%4,a[5]]];
    for(let epoch=0;epoch<=3;epoch++)for(let flags=0;flags<16;flags++)for(let variant=0;variant<3;variant++){
      const r={epoch,claimEpoch:flags&1?(epoch+1)%4:epoch,snapshot:flags&2?[(a[0]+1)%4,...a.slice(1)]:a.slice(),mask:flags&4?1:3,loan:false,send:false};
      // Alternating request families separately exercise live-loan and send denials.
      if(flags&8){if(layout&1)r.loan=true;else r.send=true;}
      const b=proposals[variant];
      const expected=epoch<3 && r.claimEpoch===epoch && same(r.snapshot,a) && r.mask===3 && !r.loan && !r.send && a[0]>0 && a[1]>0 && a[2]===0 && a[3]===0 && b.every((v,i)=>v===a[i===2?0:i===3?1:i]);
      const actual=valid(a,b,r);
      cases++;
      if(actual!==expected)decisions++;
      if(actual){
        admitted++;
        if([0,1,2,3].some(i=>count(b,b[i])<2)||b[4]!==a[4]||b[5]!==a[5])violations++;
        for(let g=1;g<=3;g++)if(count(b,g)!==count(a,g)+(a[0]===g?1:0)+(a[1]===g?1:0))violations++;
        if(!same([b[0],b[1],0,0,b[4],b[5]],a))violations++;
      }else denied++;
      for(const m of Object.keys(mutants))if(valid(a,b,r,m)!==expected)mutants[m]++;
    }
  }
  if(decisions||violations||Object.values(mutants).some(n=>n===0))throw Error("bounded witness invariant failed");
  return {cases,admitted,denied,decisionMismatches:decisions,invariantViolations:violations,mutants};
}
const result = check();
console.log(JSON.stringify(result));
