// SOURCE_FREE_MODEL_ONLY: bounded numeric slot claim abstraction, not Rust execution.
// Tests all parameter/local count combinations and pairs of distinct slot extents.
function verifyTaskSlotLayout() {
 const assert=(ok,msg)=>{if(!ok)throw Error(msg)};
 const slots=[...Array.from({length:66},(_,i)=>i),0xffffffff];
 const types=["int","bool","float"];
 const extent=i=>i<64?40+8*i:null;
 const claim=(mask,params,locals,slot,ty)=>{
  if(slot<params||slot>=params+locals.length||slot>=64||locals[slot-params]!==ty)return null;
  const bit=1n<<BigInt(slot);
  if(mask&bit)return null;
  return {mask:mask|bit,offset:extent(slot)};
 };
 let single=0,pairs=0,accepted=0,rejected=0,extentPairs=0;
 for(let params=0;params<=64;params++)for(let n=0;n<=64-params;n++){
  const locals=Array.from({length:n},(_,i)=>types[i%3]);
  const legal=new Map(locals.map((t,i)=>[params+i,t]));
  for(const slot of slots)for(const ty of types){
   const out=claim(0n,params,locals,slot,ty);
   assert(!!out===(legal.get(slot)===ty),"single claim disagreement");
   if(out){accepted++;assert(out.offset>=40&&out.offset%8===0&&out.offset+8<=552,"bad extent");}
   else rejected++;
   single++;
  }
 }
 const locals=Array.from({length:64},(_,i)=>types[i%3]);
 for(let a=0;a<64;a++){
  const first=claim(0n,0,locals,a,locals[a]);assert(first,"first claim");
  for(const b of slots)for(const ty of types){
   const out=claim(first.mask,0,locals,b,ty);
   const oracle=b!==a&&b<64&&locals[b]===ty;
   assert(!!out===oracle,"pair claim disagreement");
   if(out){accepted++;assert(out.offset+8<=first.offset||first.offset+8<=out.offset,"overlap");}
   else rejected++;
   pairs++;
  }
  for(let b=0;b<64;b++){
   const x=extent(a),y=extent(b);
   assert((x<y+8&&y<x+8)===(a===b),"extent identity");
   extentPairs++;
  }
 }
 assert(extent(64)===null&&extent(0xffffffff)===null,"invalid offset");
 return {single_claims:single,pair_claims:pairs,accepted,rejected,extent_pairs:extentPairs};
}
console.log(JSON.stringify(verifyTaskSlotLayout()));
