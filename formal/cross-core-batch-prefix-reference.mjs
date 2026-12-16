// Draft standalone bounded reference, not production runtime evidence.
// Run: node formal/cross-core-batch-prefix-reference.mjs
// Scope: test(runtime): model bounded cross-core batch FIFO with retry.
// Reconcile with existing contracts and connect to real runtime/guest traces before promotion.
const run = function(assert){let cases=0;for(let cap=1;cap<=4;cap++)for(let batch=1;batch<=5;batch++)for(let occupied=0;occupied<=cap;occupied++){const existing=Array.from({length:occupied},(_,i)=>i);const offered=Array.from({length:batch},(_,i)=>100+i);const n=Math.min(cap-occupied,batch);const queue=existing.concat(offered.slice(0,n)),retry=offered.slice(n);assert(queue.length<=cap,"capacity");assert(JSON.stringify(queue.slice(occupied).concat(retry))===JSON.stringify(offered),"ordered exact partition");assert(new Set(queue.concat(retry)).size===occupied+batch,"no loss or duplication");if(n<batch)assert(retry[0]===offered[n],"retry next prefix");cases++}const q=[1,2], offered=[3,4];assert(q.concat(offered).length>3,"negative control: unbounded batch");return {cases}};
console.log(JSON.stringify(run((ok,msg)=>{if(!ok)throw new Error(msg)})));
