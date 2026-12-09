// Finite abstract occupancy model, not Rust implementation refinement.
function verify(){
  const result={cases:0,admitted:0,denied:0,decisionMismatches:0,invariantViolations:0,mutants:{vacancyFromCells:0,orphanCell:0,missingRootInstall:0}};
  const has=(mask,i)=>(mask&(1<<i))!==0;
  for(let encoded=0;encoded<4096;encoded++){
    const cells=Array.from({length:6},(_,i)=>(encoded>>(2*i))&3);
    for(let roots=0;roots<8;roots++)for(let src=0;src<3;src++)for(let dst=0;dst<3;dst++){
      if(src===dst)continue;
      for(let loan=0;loan<4;loan++){
        const source=cells.slice(src*2,src*2+2),dest=cells.slice(dst*2,dst*2+2);
        const validLoan=loan===0||cells.includes(loan);
        const noSourceLoan=loan===0||!source.includes(loan);
        const consistent=cells.every((g,i)=>g===0||has(roots,Math.floor(i/2)));
        const expected=has(roots,src)&&!has(roots,dst)&&consistent&&validLoan&&noSourceLoan&&source.some(Boolean);
        const plan=(mutant)=>{
          if(!has(roots,src)||!(mutant==="vacancyFromCells"?dest.every(g=>g===0):!has(roots,dst)))return null;
          if(!consistent&&mutant!=="orphanCell"||!validLoan||!noSourceLoan||!source.some(Boolean))return null;
          const after=cells.slice();after[2*dst]=source[0];after[2*dst+1]=source[1];
          return {roots:mutant==="missingRootInstall"?roots:roots|(1<<dst),cells:after};
        };
        const ok=(p)=>p!==null&&p.roots===(roots|(1<<dst))&&p.cells.every((g,i)=>g===(Math.floor(i/2)===dst?source[i%2]:cells[i]));
        const actual=plan("");
        result.cases++;if(Boolean(actual)!==expected)result.decisionMismatches++;
        if(actual){result.admitted++;if(!ok(actual)||!actual.cells.every((g,i)=>!g||has(actual.roots,Math.floor(i/2))))result.invariantViolations++;}
        else result.denied++;
        for(const m of Object.keys(result.mutants)){const v=plan(m);if(Boolean(v)!==expected||v!==null&&!ok(v))result.mutants[m]++;}
      }
    }
  }
  if(result.decisionMismatches||result.invariantViolations||Object.values(result.mutants).some(n=>!n))throw Error(JSON.stringify(result));
  return result;
}
console.log(JSON.stringify(verify(),null,2));
