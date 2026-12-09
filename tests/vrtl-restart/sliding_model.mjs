// Independent history oracle vs bounded scalar translation; not compiled guest proof.
function verifySliding(){
 const max=(1n<<63n)-1n;
 const alphabet=[-4n,-3n,-2n,-1n,0n,1n,8n,9n,10n,11n,18n,19n,20n,21n,29n,30n,max-10n,max-1n,max];
 const init={last:0n,live:[]},zero={last:0n,oldest:0n,newest:0n,used:0};
 function oracle(s,t){
   if(t===-1n)return [s,BigInt(s.live.length)];
   if(t===-2n)return [s,s.last];
   if(t===-3n)return [s,s.live[0]??0n];
   if(t<0n)return [s,-4n];
   if(t<s.last)return [s,-2n];
   const live=s.live.filter(x=>t-x<10n);
   if(live.length===2)return [{last:t,live},-3n];
   live.push(t);return [{last:t,live},BigInt(live.length)];
 }
 function candidate(s,t,mut="normal"){
   if(t===-1n)return [s,BigInt(s.used)];
   if(t===-2n)return [s,s.last];
   if(t===-3n)return [s,s.oldest];
   if(t<0n)return [s,-4n];
   if(t<s.last&&mut!=="regression")return [s,-2n];
   const n={...s,last:t},limit=mut==="late-expire"?11n:10n;
   if(n.used===2&&t-n.oldest>=limit){n.oldest=n.newest;n.newest=0n;n.used=1;}
   if(n.used===1&&t-n.oldest>=limit&&mut!=="expire-one-only"){n.oldest=0n;n.used=0;}
   if(n.used===2&&mut!=="over-admit")return [n,-3n];
   if(n.used===0)n.oldest=t;else n.newest=t;
   n.used++;return [n,BigInt(n.used)];
 }
 const eq=(a,b)=>a.last===b.last&&a.live.length===b.used&&(a.live[0]??0n)===b.oldest&&(a.live[1]??0n)===b.newest;
 const key=s=>`${s.last}:${s.live.join(",")}`;
 const q=[[init,zero]],seen=new Set([key(init)]),mutants={regression:0,"late-expire":0,"expire-one-only":0,"over-admit":0};
 let transitions=0;
 for(let i=0;i<q.length;i++){const [a,b]=q[i];for(const t of alphabet){
   const [na,oa]=oracle(a,t),[nb,ob]=candidate(b,t);
   if(oa!==ob||!eq(na,nb)||na.live.length>2||na.last<a.last||na.live.some(x=>x>na.last||na.last-x>=10n))throw Error("refinement invariant");
   transitions++;
   for(const m of Object.keys(mutants)){const [nm,om]=candidate(b,t,m);if(om!==oa||!eq(na,nm))mutants[m]++}
   const k=key(na);if(!seen.has(k)){seen.add(k);q.push([na,nb]);}
 }}
 if(Object.values(mutants).some(x=>!x))throw Error("missing mutation witness");
 const traces=[[9n,9n,10n,10n,-1n,-3n,19n,19n,19n,18n,-2n,29n,-4n],[max-10n,max-10n,max-1n,max,max,max,-3n,-2n,-1n],[0n,1n,10n,11n,11n,20n,21n,-1n,-3n]];
 let seed=0x7922cc31;
 for(let j=0;j<8;j++){let t=0n;const a=[];for(let i=0;i<96;i++){seed=(Math.imul(seed,1664525)+1013904223)>>>0;const mode=(seed>>>16)%9;if(mode<4)a.push(BigInt(-1-mode));else if(mode===4)a.push(t>0n?t-1n:0n);else{t+=BigInt((seed>>>8)%12);a.push(t);}}traces.push(a)}
 const vectors=traces.map(mail=>{let s=init;const out=[];for(const t of mail){const [n,r]=oracle(s,t);s=n;out.push(r.toString())}return {mail:mail.map(String),out}});
 return {states:q.length,transitions,mutants,vectors};
}
const r=verifySliding();
console.log(JSON.stringify({states:r.states,transitions:r.transitions,mutants:r.mutants,guestMessages:r.vectors.reduce((n,v)=>n+v.mail.length,0)}));
