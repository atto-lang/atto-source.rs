// Research draft: Explore region escape via transitive aggregate reachability
// Arena lifetime/reachability research and reference capabilities. Finite graph with explicit region lifetimes; no production ownership changes.
// Host-only finite oracle; NOT guest/compiler/runtime evidence or a general proof.
// Run: node formal/ResearchArenaEscapeClosureV1.mjs
// Wave 2: exhaustive finite model and regression assertions; not guest evidence.
(function suite(){
 const check=(x,m)=>{if(!x)throw Error(m)};
 // Abstract lifetime ranks are comparable only inside an explicit, common lifetime domain.
 function safe(root,g,required,domain){const seen=new Set(),todo=[root];while(todo.length){const k=todo.pop();if(seen.has(k))continue;seen.add(k);const n=g.get(k);if(!n||n.domain!==domain||!Number.isSafeInteger(n.lifetime)||n.lifetime<required)return false;todo.push(...n.edges);}return true;}
 let checked=0;
 for(let mask=0;mask<512;mask++)for(let ranks=0;ranks<8;ranks++){const g=new Map();for(let i=0;i<3;i++){const edges=[];for(let j=0;j<3;j++)if(mask&(1<<(3*i+j)))edges.push(j);g.set(i,{domain:"actor-a",lifetime:ranks&(1<<i)?2:1,edges});}
 const r=Array.from({length:3},(_,i)=>Array.from({length:3},(_,j)=>i===j||g.get(i).edges.includes(j)));
 for(let k=0;k<3;k++)for(let i=0;i<3;i++)for(let j=0;j<3;j++)r[i][j] ||= r[i][k]&&r[k][j];
 for(let i=0;i<3;i++){check(safe(i,g,2,"actor-a")===r[i].every((reachable,j)=>!reachable||!!(ranks&(1<<j))),"closure oracle");checked++;}}
 check(checked===12288,"coverage");
 const g=new Map([["a",{domain:"actor-a",lifetime:5,edges:["b"]}],["b",{domain:"actor-b",lifetime:10,edges:[]}]]);
 check(!safe("a",g,2,"actor-a"),"cross-domain rank incomparable");g.delete("b");check(!safe("a",g,2,"actor-a"),"missing edge");
})();
console.log("host model assertions passed");
