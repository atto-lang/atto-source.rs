// Host-only independent generation-aware activation model.
function verify(){
 const totals={states:0,edges:0,mutants:{stale:0,early:0,order:0,wrongGen:0,skip:0}};
 for(let n=1;n<=4;n++){
 const init={phase:"staging",slots:[]};
 const ops=[["commit",0,7,0],["commit",0,6,0],["abort",0,7,0],["abort",0,6,0]];
 for(let i=0;i<n;i++)for(const e of [6,7])for(const g of [1,2,3])ops.push(["stage",i,e,g],["retire",i,e,g]);
 const oracle=(s,[op,i,e,g])=>{
  if(e!==7)return s;
  if(s.phase==="staging"){
   if(op==="stage"&&i===s.slots.length&&i<n&&g>1)return {phase:s.phase,slots:[...s.slots,g]};
   if(op==="commit"&&s.slots.length===n)return {phase:"active",slots:s.slots};
   if(op==="abort")return {phase:s.slots.length?"rollback":"escalated",slots:s.slots};
  }else if(s.phase==="rollback"&&op==="retire"&&i===s.slots.length-1&&s.slots[i]===g){
   return {phase:i===0?"escalated":"rollback",slots:s.slots.slice(0,-1)};
  }return s;
 };
 const scalar=(s,[op,i,e,g],m="normal")=>{
  if(e!==7&&m!=="stale")return s;
  let phase=s.phase,slots=s.slots.slice(),count=slots.length;
  if(op==="stage"&&phase==="staging"&&count<n&&(i===count||m==="order")&&g>1)slots.push(g);
  else if(op==="commit"&&phase==="staging"&&(count===n||m==="early"))phase="active";
  else if(op==="abort"&&phase==="staging")phase=count&&m!=="skip"?"rollback":"escalated";
  else if(op==="retire"&&phase==="rollback"&&i===count-1&&(g===slots[i]||m==="wrongGen")){slots.pop();if(!slots.length)phase="escalated";}
  return {phase,slots};
 };
 const key=JSON.stringify,q=[init],seen=new Set([key(init)]);
 for(let j=0;j<q.length;j++)for(const op of ops){
  const s=q[j],a=oracle(s,op),b=scalar(s,op);
  if(key(a)!==key(b)||a.slots.length>n||(a.phase==="active"&&a.slots.length!==n)||(a.phase==="escalated"&&a.slots.length))throw Error("invariant");
  totals.edges++;
  for(const m of Object.keys(totals.mutants))if(key(a)!==key(scalar(s,op,m)))totals.mutants[m]++;
  const k=key(a);if(!seen.has(k)){seen.add(k);q.push(a)}
 }totals.states+=q.length;
 }if(Object.values(totals.mutants).some(x=>!x))throw Error("missing controls");return totals;
}
console.log(JSON.stringify(verify()));
