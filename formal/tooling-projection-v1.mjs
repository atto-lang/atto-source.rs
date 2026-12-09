// Standalone source-free finite model; not a production compiler proof.
function main(){
  function check(ok,message){if(!ok)throw Error(message)}
  // Abstract typed source: 0 ordinary, 1 establishes fact, 2 requires predecessor,
  // 3 terminates. Probes are separate and cannot enter logical projection.
  const P=4;
  function analyze(xs){return xs.map((x,i)=>x===2&&xs[i-1]===1)}
  function lower(xs,mask){return xs.flatMap((x,i)=>(mask&(1<<i))?[P,x]:[x])}
  function interpret(xs,cap){let value=0,count=0,overflow=false;for(const x of xs){if(x===P){if(count===cap)overflow=true;else count++;continue}if(x===3)return {value,stopped:true,count,overflow};value+=x+1}return {value,stopped:false,count,overflow}}
  let cases=0,mutants=0,executions=0;
  for(let n=0;n<=5;n++)for(let seq=0;seq<4**n;seq++){
    const xs=Array.from({length:n},(_,i)=>Math.floor(seq/4**i)%4), facts=analyze(xs);
    for(let mask=0;mask<2**n;mask++){
      const ys=lower(xs,mask), projected=ys.filter(x=>x!==P);
      check(JSON.stringify(projected)===JSON.stringify(xs),"projection changed");
      check(JSON.stringify(analyze(projected))===JSON.stringify(facts),"logical predecessor changed");
      const naive=ys.map((x,i)=>x===2&&ys[i-1]===1).filter((_,i)=>ys[i]!==P);
      if(JSON.stringify(naive)!==JSON.stringify(facts))mutants++;
      const plain=interpret(xs,0), stop=xs.indexOf(3), limit=stop<0?n:stop+1;
      const hits=xs.slice(0,limit).filter((_,i)=>mask&(1<<i)).length;
      for(let cap=0;cap<=3;cap++){
        const actual=interpret(ys,cap);
        check(actual.value===plain.value&&actual.stopped===plain.stopped,"observable semantics changed");
        check(actual.count===Math.min(cap,hits)&&actual.overflow===(hits>cap),"incorrect saturated count or loss");
        executions++;
      }
      cases++;
    }
  }
  check(cases===37449&&executions===149796&&mutants>0,"unexpected census");
  return {cases,executions,mutants};
}
console.log(JSON.stringify(main()));
