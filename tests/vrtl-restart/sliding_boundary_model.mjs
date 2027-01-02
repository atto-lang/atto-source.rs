// Explicit endpoint profiles; neither is a production runtime qualification.
function verifyBoundary(){
 const max=(1n<<63n)-1n,alphabet=[-4n,-3n,-2n,-1n,0n,1n,8n,9n,10n,11n,18n,19n,20n,21n,29n,30n,max-11n,max-10n,max-1n,max];
 const init={last:0n,live:[]},zero={last:0n,oldest:0n,newest:0n,used:0};
 function oracle(s,t,inclusive){
   if(t===-1n)return [s,BigInt(s.live.length)];
   if(t===-2n)return [s,s.last];
   if(t===-3n)return [s,s.live[0]??0n];
   if(t<0n)return [s,-4n];
   if(t<s.last)return [s,-2n];
   const live=s.live.filter(x=>inclusive?t-x<=10n:t-x<10n);
   if(live.length===2)return [{last:t,live},-3n];
   live.push(t);return [{last:t,live},BigInt(live.length)];
 }
 function scalar(s,t,inclusive,mut="normal"){
   if(t===-1n)return [s,BigInt(s.used)];
   if(t===-2n)return [s,s.last];
   if(t===-3n)return [s,s.oldest];
   if(t<0n)return [s,-4n];
   if(t<s.last&&mut!=="regression")return [s,-2n];
   const n={...s,last:t},expire=x=>mut==="flip-boundary"?(inclusive?t-x>=10n:t-x>10n):(inclusive?t-x>10n:t-x>=10n);
   if(n.used===2&&expire(n.oldest)){n.oldest=n.newest;n.newest=0n;n.used=1;}
   if(n.used===1&&expire(n.oldest)&&mut!=="incomplete-expiry"){n.oldest=0n;n.used=0;}
   if(n.used===2&&mut!=="over-admit")return [n,-3n];
   if(n.used===0)n.oldest=t;else n.newest=t;
   n.used++;return [n,BigInt(n.used)];
 }
 const eq=(a,b)=>a.last===b.last&&a.live.length===b.used&&(a.live[0]??0n)===b.oldest&&(a.live[1]??0n)===b.newest;
 const key=s=>`${s.last}:${s.live.join(",")}`,results={};
 for(const inclusive of [false,true]){
   const q=[[init,zero]],seen=new Set([key(init)]),mutants={"flip-boundary":0,regression:0,"incomplete-expiry":0,"over-admit":0};
   let transitions=0;
   for(let i=0;i<q.length;i++){const [a,b]=q[i];for(const t of alphabet){
     const [na,o]=oracle(a,t,inclusive),[nb,p]=scalar(b,t,inclusive);
     if(o!==p||!eq(na,nb)||na.live.length>2||na.last<a.last||na.live.some(x=>x>na.last||(inclusive?na.last-x>10n:na.last-x>=10n)))throw Error("refinement invariant");
     transitions++;
     for(const m of Object.keys(mutants)){const [nm,om]=scalar(b,t,inclusive,m);if(om!==o||!eq(na,nm))mutants[m]++;}
     const k=key(na);if(!seen.has(k)){seen.add(k);q.push([na,nb]);}
   }}
   if(Object.values(mutants).some(x=>!x))throw Error("missing mutation witness");
   results[inclusive?"closed":"openLower"]={states:q.length,transitions,mutants};
 }
 const traces=[[0n,0n,9n,10n,-1n,-3n,11n,11n,12n,-2n],[0n,1n,10n,11n,11n,12n,-1n,-3n],[max-11n,max-10n,max-1n,max,max,-1n,-2n,-3n],[max-10n,max-10n,max,max,-1n,-3n],[9n,9n,10n,10n,19n,20n,19n,-1n,-2n,-3n]];
 for(const start of [0n,1n,8n,9n,10n,19n,max-11n])traces.push([start,start,start+9n,start+10n,-1n,-3n,start+11n,-1n,-3n]);
 let differences=0;
 const vectors=traces.map(mail=>{const outs=[false,true].map(inclusive=>{let s=init;const out=[];for(const t of mail){const [n,r]=oracle(s,t,inclusive);s=n;out.push(String(r));}return out;});for(let i=0;i<mail.length;i++)if(outs[0][i]!==outs[1][i])differences++;return {mail:mail.map(String),open:outs[0],closed:outs[1]};});
 if(!differences)throw Error("no boundary discriminators");
 return {results,differences,vectors};
}
const r=verifyBoundary();
console.log(JSON.stringify({results:r.results,differences:r.differences,guestMessages:r.vectors.reduce((n,v)=>n+2*v.mail.length,0)}));
