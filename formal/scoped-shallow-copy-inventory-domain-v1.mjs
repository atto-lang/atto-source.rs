// Independent finite abstraction of loan inventory and exact snapshot identity.
// Not executable Rust refinement or a proof of authenticated compiler provenance.
function verify() {
  let cases=0, layout=0, live=0, admitted=0, mutantMisses=0;
  for(let a=1;a<=3;a++) for(let b=1;b<=3;b++) for(let other=1;other<=3;other++) for(let loan=0;loan<=3;loan++) {
    const cells=[a,b,other], active=loan!==0;
    const expect=active&&!cells.includes(loan)?"Layout":active&&(loan===a||loan===b)?"LiveLoan":"Ok";
    const actual=active&&cells.every(g=>g!==loan)?"Layout":active&&cells.slice(0,2).includes(loan)?"LiveLoan":"Ok";
    if(actual!==expect)throw Error("decision mismatch");
    cases++;if(actual==="Layout")layout++;else if(actual==="LiveLoan")live++;else admitted++;
    if(actual!==(loan===a||loan===b?"LiveLoan":"Ok"))mutantMisses++;
  }
  let pairs=0, foreign=0, stale=0, equal=0, wrongInventory=0;
  const snapshots=[];
  for(let domain=1;domain<=2;domain++)for(let epoch=0;epoch<=2;epoch++)for(let field=1;field<=3;field++)for(let loan=0;loan<=1;loan++)snapshots.push({domain,epoch,field,loan});
  for(const a of snapshots)for(const b of snapshots){
    const exact=a.domain===b.domain&&a.epoch===b.epoch&&a.field===b.field&&a.loan===b.loan;
    const actual=JSON.stringify(a)===JSON.stringify(b);
    if(exact!==actual)throw Error("identity mismatch");
    pairs++;
    if(actual)equal++;else if(a.domain!==b.domain)foreign++;else if(a.epoch!==b.epoch)stale++;else wrongInventory++;
  }
  if(!mutantMisses||cases!==108||pairs!==1296)throw Error("coverage");
  return {cases,layout,live,admitted,mutantMisses,pairs,foreign,stale,equal,wrongInventory};
}
console.log(JSON.stringify(verify(),null,2));
