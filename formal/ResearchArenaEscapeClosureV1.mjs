// Research draft: Explore region escape via transitive aggregate reachability
// Arena lifetime/reachability research and reference capabilities. Finite graph with explicit region lifetimes; no production ownership changes.
// Host-only finite oracle; NOT guest/compiler/runtime evidence or a general proof.
// Run: node formal/ResearchArenaEscapeClosureV1.mjs
(function suite(){
 const check=(v,m)=>{if(!v)throw Error(m)};
 function safe(root,graph,required){const seen=new Set(),todo=[root];while(todo.length){const k=todo.pop();if(seen.has(k))continue;seen.add(k);const n=graph[k];if(!n||!Number.isInteger(n.lifetime)||n.lifetime<required)return false;todo.push(...n.edges);}return true;}
 const g={outer:{lifetime:3,edges:["inner"]},inner:{lifetime:1,edges:[]},a:{lifetime:3,edges:["b"]},b:{lifetime:3,edges:["a"]},bad:{lifetime:3,edges:["unknown"]}};
 check(!safe("outer",g,2),"nested shorter region escapes");
 check(safe("outer",g,1),"same extent");
 check(safe("a",g,3),"visited cycle");
 check(!safe("bad",g,1),"unknown reference");
 check(!safe("a",g,4),"outer lifetime bound");
})();
console.log("host model assertions passed");
