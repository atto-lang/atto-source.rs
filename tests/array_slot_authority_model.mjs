// Abstract bounded host ownership model, not implementation refinement or guest execution.
function slotModel(){
 const key=JSON.stringify,clone=s=>JSON.parse(key(s));
 const actions=[];for(let i=0;i<3;i++){for(let j=0;j<3;j++)if(i!==j)for(const k of ["shallow","deep"])actions.push({k,i,j});for(const k of ["drop","replace","badReplace","write"])actions.push({k,i});}
 function step(s,a,m){const t=clone(s),{k,i,j}=a,slot=s.slots[i];if(slot<0)return t;
 const free=()=>t.data.findIndex(x=>x===-1);
 const release=()=>{const old=t.slots[i];t.slots[i]=-1;if(!t.slots.includes(old))t.data[old]=-1;};
 if(k==="drop"){release();return t;}
 if(k==="write"){if(s.slots.filter(x=>x===slot).length===1||m==="sharedWrite")t.data[slot]=1-s.data[slot];return t;}
 if(k==="badReplace"){if(m==="failedRelease")release();return t;}
 if(k==="replace"){if(s.fixed[i]&&m!=="fixedReplace")return t;release();const n=free();if(n<0)throw Error("capacity");t.data[n]=0;t.slots[i]=n;return t;}
 if(s.slots[j]!==-1)return t;
 if(k==="shallow"||m==="deepAliases"){t.slots[j]=slot;t.fixed[j]=s.fixed[i];return t;}
 const n=free();if(n<0)throw Error("capacity");t.data[n]=s.data[slot];t.slots[j]=n;t.fixed[j]=s.fixed[i];return t;
 }
 function violation(s,a,t){const {k,i,j}=a,slot=s.slots[i];if(t.slots.some(x=>x>=0&&t.data[x]===-1))return "dangling";if(t.data.some((v,n)=>v!==-1&&!t.slots.includes(n)))return "leak";if(slot<0)return key(s)===key(t)?null:"inactive slot changed";if(k==="write"){const shared=s.slots.filter(x=>x===slot).length>1;if(shared&&key(t)!==key(s))return "shared write";if(!shared&&t.data[slot]!==1-s.data[slot])return "unique write denied";}if(k==="badReplace"&&key(s)!==key(t))return "failed replace changed ownership";if(k==="replace"&&s.fixed[i]&&key(s)!==key(t))return "fixed slot replaced";if(k==="deep"&&s.slots[j]===-1&&(t.slots[j]===slot||t.data[t.slots[j]]!==s.data[slot]))return "deep copy aliases or loses value";return null;}
 function explore(m){let q=[false,true].map(fixed=>({s:{slots:[0,-1,-1],data:[1,-1,-1],fixed:[fixed,false,false]},trace:[]})),seen=new Set(q.map(x=>key(x.s))),transitions=0;for(let n=0;n<q.length;n++){const {s,trace}=q[n];for(const a of actions){const t=step(s,a,m);transitions++;const bad=violation(s,a,t);if(bad)return {bad,trace:[...trace,a],transitions};if(!seen.has(key(t))){seen.add(key(t));q.push({s:t,trace:[...trace,a]});}}}return {states:seen.size,transitions,bad:null};}
 const correct=explore(null);if(correct.bad)throw Error(key(correct));const controls={};for(const m of ["sharedWrite","failedRelease","fixedReplace","deepAliases"]){let r=explore(m);if(!r.bad)throw Error("surviving mutant "+m);controls[m]=r;}return {correct,controls,bounds:"3 slots, 3 backings, 2 cell values, both fixed and replaceable initial owners"};
}
console.log(JSON.stringify(slotModel(),null,2));
