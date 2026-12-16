// Independent bounded Error lifetime reference; not production implementation.
function errorLifetimeReference(mutant = "none") {
  // Bounded, source-free reference. Two physical slots, generations 1..2.
  // Roots: owner A, owner B, in-flight exception, catch, Result.Err.
  const initial = { roots: [null,null,null,null,null], cells: [{g:0,n:0,m:0},{g:0,n:0,m:0}] };
  const key = s => JSON.stringify(s);
  const copy = s => JSON.parse(key(s));
  const same = (a,b) => a !== null && b !== null && a[0]===b[0] && a[1]===b[1];
  const valid = (s,h) => h!==null && s.cells[h[0]].n>0 && (mutant==="ignore_generation" || s.cells[h[0]].g===h[1]);
  function check(s) {
    for (let i=0;i<2;i++) {
      const cell=s.cells[i];
      const count=s.roots.filter(h=>h!==null&&h[0]===i&&h[1]===cell.g).length;
      if(cell.n!==count || s.roots.some(h=>h!==null&&h[0]===i&&h[1]!==cell.g)) return "root/refcount conservation";
      for(let g=1;g<=2;g++) if(valid(s,[i,g])!==(cell.n>0&&cell.g===g)) return "generation fence";
    }
    for(const a of s.roots) for(const b of s.roots) if(a&&b) {
      const observed=mutant==="message_identity"?s.cells[a[0]].m===s.cells[b[0]].m:same(a,b);
      if(observed!==same(a,b))return "nominal identity";
    }
    return null;
  }
  const queue=[initial], visited=new Set([key(initial)]);
  let transitions=0;
  for(let q=0;q<queue.length;q++){
    const s=queue[q], failure=check(s); if(failure)return {states:visited.size,transitions,failure};
    const next=[];
    for(let dst=0;dst<2;dst++) if(s.roots[dst]===null) {
      for(let i=0;i<2;i++)if(s.cells[i].n===0&&s.cells[i].g<2)for(let m=0;m<2;m++){
        const n=copy(s);n.cells[i]={g:s.cells[i].g+1,n:1,m};n.roots[dst]=[i,n.cells[i].g];next.push(n);
      }
    }
    // Transfer existing root with no allocation; aliases arise only from pin.
    for(const [src,dst] of [[0,1],[1,0],[2,3],[3,2],[2,4],[4,2]])if(s.roots[src]&&s.roots[dst]===null){
      const n=copy(s);n.roots[dst]=n.roots[src];if(mutant!=="duplicate_move")n.roots[src]=null;next.push(n);
    }
    // Throw retains an independent in-flight reference to an owned identity.
    for(let src=0;src<2;src++)if(s.roots[src]&&s.roots[2]===null){
      const n=copy(s),h=n.roots[src];n.roots[2]=h;if(mutant!=="omit_pin")n.cells[h[0]].n++;next.push(n);
    }
    for(let src=0;src<5;src++)if(s.roots[src]){
      const n=copy(s),h=n.roots[src];n.roots[src]=null;
      if(mutant==="early_free")n.cells[h[0]].n=0;else n.cells[h[0]].n--;
      next.push(n);
    }
    for(const n of next){transitions++;const k=key(n);if(!visited.has(k)){visited.add(k);queue.push(n);}}
  }
  return {states:visited.size,transitions,failure:null};
}
const baseline=errorLifetimeReference();
const mutants=["ignore_generation","message_identity","duplicate_move","omit_pin","early_free"].map(m=>({m,...errorLifetimeReference(m)}));
if(baseline.failure||mutants.some(m=>!m.failure))throw Error("reference controls failed");
console.log(JSON.stringify({baseline,mutants}));
