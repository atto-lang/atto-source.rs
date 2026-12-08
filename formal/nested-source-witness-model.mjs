// Abstract finite tree oracle, not executed Rust parser or compiler evidence.
function run(){
  // Fixed seven-slot tree; tags 0 leaf, 1 unary, 2 binary,
  // 3 call (two args), 4 forbidden ownership. Only reachable sites count.
  function walk(a,i=0,depth=0,budget={left:100},mutant=false){
    if(--budget.left<0||depth>=128||i>=a.length)return false;
    if(a[i]===4)return mutant&&depth>0;
    if(a[i]===0)return true;
    if(a[i]===1)return walk(a,2*i+1,depth+1,budget,mutant);
    if(a[i]===2||a[i]===3)return walk(a,2*i+1,depth+1,budget,mutant)&&walk(a,2*i+2,depth+1,budget,mutant);
    return false;
  }
  function oracle(a){
    const live=[true];
    for(let i=0;i<7;i++){
      if(!live[i])continue;
      const t=a[i];
      if(t===4)return false;
      if(t===0)continue;
      if(2*i+1>=7)return false;
      live[2*i+1]=true;
      if(t!==1)live[2*i+2]=true;
    }
    return true;
  }
  let checked=0,accepted=0,mutants=0;
  for(let code=0;code<78125;code++){
    const a=Array.from({length:7},(_,i)=>Math.floor(code/5**i)%5);
    const expected=oracle(a),actual=walk(a);
    if(expected!==actual)throw Error("oracle mismatch");
    checked++;if(actual)accepted++;
    if(walk(a,0,0,{left:100},true)!==expected)mutants++;
  }
  if(walk([2,0,0],0,0,{left:2})||!walk([2,0,0],0,0,{left:3})||walk([0],0,128)||!mutants)throw Error("bound or mutation control");
  return {checked,accepted,rejected:checked-accepted,hiddenOwnershipMutant:mutants,budgetControls:3};
}
console.log(JSON.stringify(run()));
