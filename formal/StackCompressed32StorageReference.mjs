// Abstract storage policy and compressed32 reference. Not implementation refinement.
function verifyStorageContract(){
 const max=0xffffffffn,span=max*8n,offMax=(max-1n)*8n;
 const words=[0n,1n,2n,0x7fffffffn,0x80000000n,0xfffffffen,max,max+1n];
 const offsets=[-8n,-1n,0n,1n,7n,8n,16n,offMax-8n,offMax,offMax+1n,offMax+8n];
 const spans=[0n,1n,7n,8n,16n,span-8n,span,span+1n];
 const widths=[-1n,0n,1n,7n,8n,9n,16n,span];
 let codec=0,accepted=0,placement=0,mutants={signedWord:0,missingDomain:0,stackAcrossSuspend:0,missingEpoch:0};
 for(const o of offsets){
  const valid=o>=0n&&o<=offMax&&o%8n===0n;
  if(valid){const w=o/8n+1n;if(w<1n||w>max||(w-1n)*8n!==o)throw Error("roundtrip");}
  codec++;
 }
 for(const w of words)for(const s of spans)for(const a of widths){
  const o=(w-1n)*8n;
  const oracle=w>=1n&&w<=max&&s>=0n&&s<=span&&a>0n&&o+a<=s;
  const guard=w>=1n&&w<=max&&s>=0n&&s<=span&&a>0n&&o<=s&&a<=s-o;
  if(oracle!==guard)throw Error("bounds");
  if(guard){accepted++;if(w>=0x80000000n)mutants.signedWord++;}
  codec++;
 }
 for(let actor=0;actor<3;actor++)for(let other=0;other<3;other++)for(let epoch=0;epoch<3;epoch++)for(let otherEpoch=0;otherEpoch<3;otherEpoch++)for(let mask=0;mask<32;mask++){
  const escapes=!!(mask&1),suspends=!!(mask&2),addressTaken=!!(mask&4),fixedSize=!!(mask&8),live=!!(mask&16);
  const stack=fixedSize&&!escapes&&!suspends&&!addressTaken;
  const same=actor===other&&epoch===otherEpoch&&live;
  const stackOracle=fixedSize&&!(escapes||suspends||addressTaken);
  if(stack!==stackOracle||same!== (actor===other&&epoch===otherEpoch&&live))throw Error("placement");
  if(actor!==other&&epoch===otherEpoch&&live)mutants.missingDomain++;
  if(actor===other&&epoch!==otherEpoch&&live)mutants.missingEpoch++;
  if(fixedSize&&!escapes&&suspends&&!addressTaken)mutants.stackAcrossSuspend++;
  placement++;
 }
 for(const n of Object.values(mutants))if(!n)throw Error("missing control");
 return {codec,accepted,placement,mutants};
}
const result=verifyStorageContract();
const expected={"codec":523,"accepted":66,"placement":2592,"mutants":{"signedWord":21,"missingDomain":288,"stackAcrossSuspend":162,"missingEpoch":288}};
if(JSON.stringify(result)!==JSON.stringify(expected))throw Error('inventory mismatch');
console.log(JSON.stringify(result));
