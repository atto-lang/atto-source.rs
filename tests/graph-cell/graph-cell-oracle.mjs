import assert from 'node:assert/strict';
export function verifyGraphCell(graphCell){
 const sat=v=>Math.max(-128,Math.min(127,v));
 let cells=0, rejected=0;
 for(let mask=0;mask<65536;mask++){
  const input=Array.from({length:16},(_,i)=>(mask>>i)&1);
  const depth=Array(16).fill(-1), pool=Array(4).fill(-128);
  for(let i=0;i<16;i++){
   depth[i]+=2*input[i];
   if(i<12)depth[i+4]-=input[i];
   if(i%4)depth[i-1]+=input[i];
  }
  for(let i=0;i<16;i++){
   depth[i]=sat(depth[i]);const j=Math.floor(i/8)*2+Math.floor((i%4)/2);
   pool[j]=Math.max(pool[j],depth[i]);
  }
  for(let c=0;c<2;c++)for(let i=0;i<16;i++){
   const d=depth[i],p=pool[Math.floor(i/8)*2+Math.floor((i%4)/2)];
   const a=3*sat(c?-2*d+3*p-1:3*d-2*p+1);
   const q=Math.trunc(a/2)+(a%2===0?0:Math.sign(a));
   assert.equal(graphCell(BigInt(mask),BigInt(c),BigInt(i>>2),BigInt(i%4)),BigInt(sat(q-2)),`mask=${mask} c=${c} i=${i}`);cells++;
  }
 }
 const low=-(1n<<63n),high=(1n<<63n)-1n;
 for(let i=0;i<4;i++)for(const bad of [-1n,[65536n,2n,4n,4n][i],low,high]){
  const args=[0n,0n,0n,0n];args[i]=bad;assert.equal(graphCell(...args),-129n);rejected++;
 }
 return {binaryInputs:65536,cells,rejected};
}
