// Independent ordered-vector, scan-based oracle for stable generator arena policy.
function generate(){
 const lines=["# stable-arena-v1: operation result followed by requested/live/reusable/committed bytes"];
 const stats={profiles:0,operations:0,alloc:0,deniedAlloc:0,close:0,deniedClose:0,read:0,deniedRead:0,write:0,deniedWrite:0,trim:0,trimmedBytes:0,foreign:0,split:0,merge:0,retained:0};
 for(const [limit,cap] of [[248,3],[8+184*16,16],[8+184*64,64],[64,1],[8,0]]){
  stats.profiles++;lines.push(`arena ${limit} ${cap}`);
  let ext=[],stamp=0,serial=0,seed=0x12345678,active=[],old=[];
  const size=c=>56+8*c;
  const live=id=>ext.find(e=>e.id===id);
  const emit=(op,result)=>{
   const t=ext.reduce((a,e)=>[a[0]+(e.id===null?0:size(e.cls)),a[1]+(e.id===null?0:e.size),a[2]+(e.id===null?e.size:0),a[3]+e.size],[0,0,0,0]);
   if(t[1]+t[2]!==t[3]||t[3]+8>limit||ext.length>cap)throw Error("oracle census");
   for(let i=1;i<ext.length;i++)if(ext[i-1].id===null&&ext[i].id===null&&ext[i-1].size+ext[i].size<=184)throw Error("oracle adjacency");
   lines.push(`${op} ${result} ${t.join(" ")}`);stats.operations++;
  };
  function alloc(c){
   const id=serial++;stats.alloc++;let i=-1;
   if(c>=0&&c<17){
    for(let k=0;k<ext.length;k++){const e=ext[k];if(e.id===null&&e.size>=size(c)&&(i<0||e.size<ext[i].size||(e.size===ext[i].size&&e.stamp>ext[i].stamp)))i=k}
    if(i<0&&ext.length<cap&&ext.reduce((n,e)=>n+e.size,8)+size(c)<=limit){i=ext.length;ext.push({id:null,size:size(c),stamp:0})}
   }
   if(i<0){stats.deniedAlloc++;emit(`alloc ${id} ${c}`,0);return id}
   const e=ext[i],rem=e.size-size(c);
   if(rem>=56&&ext.length<cap){
    stats.split++;e.size=size(c);const r={id:null,size:rem,stamp:++stamp};ext.splice(i+1,0,r);
    if(ext[i+2]?.id===null&&r.size+ext[i+2].size<=184){r.size+=ext[i+2].size;ext.splice(i+2,1);stats.merge++}
   }else if(rem>=56)stats.retained++;
   e.id=id;e.cls=c;e.values=Array(c).fill(0);active.push(id);emit(`alloc ${id} ${c}`,1);return id;
  }
  function close(id){
   stats.close++;let i=ext.findIndex(e=>e.id===id);
   if(i<0){stats.deniedClose++;emit(`close ${id}`,0);return}
   active=active.filter(x=>x!==id);old.push(id);
   let e=ext[i];e.id=null;delete e.cls;delete e.values;
   if(i>0&&ext[i-1].id===null&&ext[i-1].size+e.size<=184){ext[i-1].size+=e.size;ext.splice(i,1);e=ext[--i];stats.merge++}
   if(i+1<ext.length&&ext[i+1].id===null&&ext[i+1].size+e.size<=184){e.size+=ext[i+1].size;ext.splice(i+1,1);stats.merge++}
   e.stamp=++stamp;emit(`close ${id}`,1);
  }
  function rw(k,id,slot,value=0){
   const e=live(id),ok=!!e&&slot<e.cls;
   stats[k]++;if(!ok)stats[k==="read"?"deniedRead":"deniedWrite"]++;
   if(k==="write"){if(ok)e.values[slot]=value;emit(`write ${id} ${slot} ${value}`,ok?1:0)}
   else emit(`read ${id} ${slot}`,ok?e.values[slot]:"-");
  }
  function trim(){stats.trim++;const n=ext.length&&ext.at(-1).id===null?ext.pop().size:0;stats.trimmedBytes+=n;emit("trim",n)}
  if(cap===3){const a=alloc(16),b=alloc(0);close(a);close(b);const r=alloc(1),t=alloc(15);rw("write",t,14,123);close(t);trim();const q=alloc(15);rw("read",q,14);rw("read",t,14);close(t);close(q);close(r);trim();trim()}
  alloc(17);alloc(255);stats.foreign++;emit("foreign",0);
  for(let step=0;step<2048;step++){
   seed=(Math.imul(seed,1664525)+1013904223)>>>0;
   const pick=(arr)=>arr.length?arr[(seed>>>8)%arr.length]:serial+100;
   const k=seed%11;
   if(k<4)alloc((seed>>>16)%17);
   else if(k<6)close(pick(active));
   else if(k===6)close(pick(old));
   else if(k===7)rw("write",pick(active),(seed>>>24)%18,seed);
   else if(k===8)rw("read",pick(active),(seed>>>24)%18);
   else if(k===9)rw("read",pick(old),0);
   else trim();
  }
  for(const id of [...active])close(id);
  while(ext.length)trim();
 }
 return {fixture:lines.join("\n")+"\n",stats};
}
const r=generate();
process.stdout.write(r.fixture);
console.error(JSON.stringify(r.stats));
