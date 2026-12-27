// Abstract sequential two-slot, three-generation model; no production implementation proof.
function finite(){
 const actions=[0,1,2,3,4,5]; // allocate, free first, free last, invalid release, failed allocation, retire
 let histories=0,checks=0,issued=0,quarantines=0,retiredChecks=0;
 for(let seq=0;seq<6**7;seq++){
  let n=seq, stopped=false, oracleStop=false;
  const slots=[{g:1,live:false,q:false},{g:1,live:false,q:false}],queue=[0,1],all=new Set(),live=[];
  const history=[[],[]],availability=[0,1],oracleLive=[];
  for(let step=0;step<7;step++){
   const op=actions[n%6];n=Math.floor(n/6);
   const before=JSON.stringify([slots,queue,live,stopped]);let result=null,expected=null;
   if(op===0&&!stopped&&queue.length){const i=queue.shift(),s=slots[i];s.live=true;result=(s.g<<2)|(i+1);if(all.has(result))throw Error("reissued");all.add(result);live.push(result);issued++}
   if(op===0&&!oracleStop&&availability.length){const i=availability.shift();const g=history[i].length+1;expected=g*4+i+1;history[i].push(expected);oracleLive.push(expected)}
   if((op===1||op===2)&&!stopped&&live.length){const pos=op===1?0:live.length-1;const h=live.splice(pos,1)[0];const i=(h&3)-1,s=slots[i];s.live=false;if(s.g===3){s.q=true;quarantines++}else{s.g++;queue.push(i)}result=h}
   if((op===1||op===2)&&!oracleStop&&oracleLive.length){const pos=op===1?0:oracleLive.length-1;expected=oracleLive.splice(pos,1)[0];const i=expected%4-1;if(history[i].length<3)availability.push(i)}
   if(op===5){stopped=true;oracleStop=true}
   if(result!==expected||JSON.stringify(queue)!==JSON.stringify(availability))throw Error("transition");
   if((op===3||op===4)&&JSON.stringify([slots,queue,live,stopped])!==before)throw Error("failed op mutated state");
   for(let g=1;g<=3;g++)for(let i=0;i<2;i++){const h=g*4+i+1,s=slots[i];const admitted=!stopped&&s.live&&s.g===g;if(admitted!==(!oracleStop&&oracleLive.includes(h)))throw Error("admission");if(all.has(h)&&!oracleLive.includes(h))retiredChecks++;checks++}
  }
  histories++;
 }
 return {histories,checks,issued,quarantines,retiredChecks};
}
console.log(JSON.stringify(finite()));
