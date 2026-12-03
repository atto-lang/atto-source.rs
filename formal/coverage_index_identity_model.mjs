// Bounded reference model; not a proof of compiler traversal refinement.
function contract(records, events, unit) {
  const bodies = new Map(), counts = new Map();
  for (const b of records) {
    const key = JSON.stringify([b.index,b.name]);
    if (bodies.has(key)) throw Error("duplicate body");
    bodies.set(key,b);
    counts.set(b.name,(counts.get(b.name)||0)+1);
  }
  const ids = new Set(), result=[];
  for (const e of events) {
    const b=bodies.get(JSON.stringify([e.index,e.name]));
    if(!b)throw Error("unknown body");
    const f=b.name+(counts.get(b.name)>1?"~"+b.index:"");
    if(!Number.isSafeInteger(e.ordinal)||e.ordinal<0)throw Error("bad event ordinal");
    let key;
    if(e.kind==="function"){if(e.statement!==null)throw Error("entry has statement");key=unit+"::"+f;}
    else if(e.statement!==null){
      if(!["region","error"].includes(e.kind)||!Number.isSafeInteger(e.statement)||e.statement<0||e.statement>=b.statements)throw Error("bad shared statement");
      key=unit+"::"+f+"/site/"+e.statement;
    }else key=unit+"::"+f+"/coverage/"+e.ordinal;
    if(ids.has(key))throw Error("duplicate obligation");ids.add(key);
    result.push(key);
  }
  return result.sort();
}
function exercise(){
  let cases=0, negatives=0;
  for(let count=1;count<=3;count++)for(let n=0;n<=3;n++)for(let same=0;same<=1;same++){
    const bodies=Array.from({length:count},(_,index)=>({index,name:same?"f/1":"f"+index+"/1",statements:n}));
    const events=bodies.flatMap(b=>[{index:b.index,name:b.name,ordinal:0,kind:"function",statement:null},...Array.from({length:n},(_,i)=>({index:b.index,name:b.name,ordinal:i+1,kind:i%2?"error":"region",statement:i})),{index:b.index,name:b.name,ordinal:n+1,kind:"cleanup",statement:null}]);
    const ids=contract(bodies,events,"src/x.atto");
    if(ids.length!==events.length||JSON.stringify(ids)!==JSON.stringify(contract([...bodies].reverse(),[...events].reverse(),"src/x.atto")))throw Error("order/injectivity");
    for(const e of events){cases++;const expected=e.statement!==null?"/site/"+e.statement:e.kind==="function"?null:"/coverage/"+e.ordinal;const f=e.name+(same&&count>1?"~"+e.index:"");if(!ids.includes("src/x.atto::"+f+(expected||"")))throw Error("wrong key");}
    for(const mutant of [[...events,events[0]],[...events,{...events[0],index:999}],[...events,{...events[0],kind:"region",statement:n,ordinal:999}]]){
      let rejected=false;try{contract(bodies,mutant,"src/x.atto")}catch{rejected=true}if(!rejected)throw Error("mutant survived");negatives++;
    }
  }
  return {cases,negatives};
}
console.log(JSON.stringify(exercise()));
