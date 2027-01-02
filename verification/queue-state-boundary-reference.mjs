// Finite-domain independent reference audit; no production or guest certification.
function run() {
  // Abstract, serialized lease state machine. Not a broker or a compiler guest.
  const M=(1n<<63n)-1n;
  const D=[-1n,0n,1n,2n,3n,M-2n,M-1n,M], S=D.slice(1);
  const eq=(a,b)=>a.w===b.w&&a.d===b.d&&a.e===b.e&&a.s===b.s;
  const same=(a,b)=>a.ok===b.ok&&eq(a.state,b.state);
  function step(x,op,n,t,p,mut=0) {
    const no=()=>({ok:false,state:mut===4&&n>x.w?{...x,w:n}:x});
    if(n<0n||n<x.w||(x.s&&mut!==5))return no();
    if(op==="claim"){
      if(t<=0n||(mut===1?x.d>n+1n:x.d>n))return no();
      if(x.e===M&&mut!==2)return no();
      if(t>M-n&&mut!==3)return no();
      return {ok:true,state:{...x,w:n,d:BigInt.asIntN(64,n+t),e:BigInt.asIntN(64,x.e+1n)}};
    }
    if(t<=0n||(mut!==7&&t!==x.e)||(mut===6?n>x.d:n>=x.d))return no();
    if(op==="complete")return {ok:true,state:{...x,w:n,s:true}};
    if(mut===8?p<x.d:p<=x.d)return no();
    return {ok:true,state:{...x,w:n,d:p}};
  }
  function oracle(x,op,n,t,p){
    const live=!x.s&&n>=0n&&n>=x.w;
    const expired=x.d<=n;
    const claim=live&&expired&&t>0n&&x.e<M&&n+t<=M;
    const owns=live&&!expired&&t>0n&&t===x.e;
    const permitted=op==="claim"?claim:op==="complete"?owns:owns&&p>x.d;
    if(!permitted)return {ok:false,state:x};
    if(op==="claim")return {ok:true,state:{w:n,d:n+t,e:x.e+1n,s:false}};
    if(op==="complete")return {ok:true,state:{w:n,d:x.d,e:x.e,s:true}};
    return {ok:true,state:{w:n,d:p,e:x.e,s:false}};
  }
  const count={claim:0,complete:0,renew:0,accepted:0,denied:0,mutants:Array(8).fill(0)};
  function check(x,op,n,t,p){
    const a=step(x,op,n,t,p),b=oracle(x,op,n,t,p);
    if(!same(a,b))throw Error("oracle disagreement");
    count[op]++;
    if(a.ok){
      count.accepted++;
      if(a.state.w<x.w||a.state.e<x.e||a.state.d<0n||a.state.d>M||a.state.e>M||x.s)throw Error("state invariant");
      if(op==="claim"&&(a.state.e!==x.e+1n||a.state.d<=n))throw Error("claim invariant");
      if(op==="renew"&&(a.state.d<=x.d||a.state.e!==x.e))throw Error("renew invariant");
      if(op==="complete"&&!a.state.s)throw Error("terminal invariant");
    } else {count.denied++;if(!eq(x,a.state))throw Error("failure atomicity");}
    for(let i=1;i<=8;i++)if(!same(step(x,op,n,t,p,i),b))count.mutants[i-1]++;
  }
  for(const w of S)for(const d of S)for(const e of S)for(const s of [false,true]){
    const x={w,d,e,s};
    for(const n of D)for(const t of D){
      check(x,"claim",n,t,0n);check(x,"complete",n,t,0n);
      for(const p of D)check(x,"renew",n,t,p);
    }
  }
  if(count.mutants.some(n=>n===0))throw Error("undetected mutation");
  return count;
}
console.log("QUEUE_STATE_REFERENCE_PASS "+JSON.stringify(run()));
