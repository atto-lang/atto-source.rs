// Independent bounded serial slot/physical partition/index transition model.
function stableStateModel() {
  const C=3, LIMIT=248, MAX=4, sizes=[56,64,128], key=JSON.stringify;
  const empty=()=>({slots:Array(C).fill(null),order:[],vacant:[2,1,0],index:Array.from({length:17},()=>[]),gen:0,tail:8,live:0,requested:0});
  const cls=n=>(n-56)/8;
  const erase=(s,id)=>{const a=s.index[cls(s.slots[id].size)];const i=a.indexOf(id);if(i<0)throw Error("missing index");a.splice(i,1)};
  const insert=(s,id)=>s.index[cls(s.slots[id].size)].unshift(id);
  function append(s,pos,e){const id=s.vacant.pop();s.slots[id]=e;s.order.splice(pos,0,id);return id}
  function unlink(s,id){s.order.splice(s.order.indexOf(id),1);s.slots[id]=null;s.vacant.push(id)}
  function merge(s,l,r){s.slots[l].size+=s.slots[r].size;unlink(s,r)}
  function audit(s){
    let end=8,live=0,requested=0;const seen=new Set(),gens=new Set(),indexed=new Set();
    for(let k=0;k<17;k++)for(const id of s.index[k]){
      const e=s.slots[id];if(!e||e.req!==0||cls(e.size)!==k||indexed.has(id))return "index correspondence";indexed.add(id)
    }
    for(const id of s.order){
      const e=s.slots[id];if(!e||seen.has(id)||e.offset!==end||e.size<56||e.size>184||e.size%8!==0)return "physical partition";
      const prev=s.slots[s.order[s.order.indexOf(id)-1]];
      if(prev&&prev.req===0&&e.req===0&&prev.size+e.size<=184)return "adjacency";
      if(e.req){
        if(e.req>e.size||e.g<=0||e.g>s.gen||gens.has(e.g)||indexed.has(id))return "live authority";
        gens.add(e.g);live+=e.size;requested+=e.req;
      }else if(e.g!==0||!indexed.has(id)||e.dirty)return "free backing/index";
      seen.add(id);end+=e.size;
    }
    if(end!==s.tail||end>LIMIT||live!==s.live||requested!==s.requested)return "accounting";
    if(s.gen>MAX)return "generation exhaustion";
    for(let id=0;id<C;id++){
      const n=s.vacant.filter(x=>x===id).length;
      if(s.slots[id]!==null?(!seen.has(id)||n!==0):(n!==1||seen.has(id)||indexed.has(id)))return "slot census";
    }
    return null;
  }
  function transition(s,op,mut=""){
    let t=JSON.parse(key(s));const [kind,a,b,c]=op;
    if(kind==="alloc"){
      if(t.gen===MAX)return null;
      let id=null;for(let k=cls(a);k<17;k++)if(t.index[k].length){id=t.index[k][0];break}
      const eligible=t.order.filter(i=>t.slots[i].req===0&&t.slots[i].size>=a).map(i=>t.slots[i].size);
      if((id===null?Infinity:t.slots[id].size)!==Math.min(...eligible))throw Error("selection oracle");
      if(id===null){if(t.tail+a>LIMIT||!t.vacant.length)return null;id=append(t,t.order.length,{offset:t.tail,size:a,req:0,g:0,dirty:false});t.tail+=a}
      else erase(t,id);
      const e=t.slots[id],rem=e.size-a;
      if(rem>=56&&t.vacant.length){e.size=a;const rid=append(t,t.order.indexOf(id)+1,{offset:e.offset+a,size:rem,req:0,g:0,dirty:false});const n=t.order[t.order.indexOf(rid)+1];
        if(n!==undefined&&t.slots[n].req===0&&t.slots[rid].size+t.slots[n].size<=184){erase(t,n);merge(t,rid,n)}
        if(mut!=="omit-index")insert(t,rid);
      }
      e.req=a;e.g=++t.gen;t.live+=e.size;t.requested+=a;
    }else if(kind==="trim"){
      const id=t.order[t.order.length-1];if(id===undefined||t.slots[id].req)return null;
      const e=t.slots[id];if(mut!=="trim-index")erase(t,id);t.tail=e.offset;unlink(t,id);
    }else{
      const e=t.slots[a];const authorized=!!(e&&e.req&&b===e.g&&c===1);
      const accepted=!!(e&&e.req&&(b===e.g||mut==="stale")&&(c===1||mut==="foreign"));
      if(accepted!==authorized)return {defect:"receipt authorization"};
      if(!accepted)return null;
      if(kind==="write"){e.dirty=true;return t}
      if(kind==="read")return t;
      t.live-=e.size;t.requested-=e.req;e.req=0;e.g=0;if(mut!=="no-scrub")e.dirty=false;
      let id=a,p=t.order[t.order.indexOf(id)-1];if(p!==undefined&&!t.slots[p].req&&t.slots[p].size+t.slots[id].size<=184){erase(t,p);merge(t,p,id);id=p}
      const n=t.order[t.order.indexOf(id)+1];if(n!==undefined&&!t.slots[n].req&&t.slots[n].size+t.slots[id].size<=184){erase(t,n);merge(t,id,n)}
      if(mut!=="omit-index")insert(t,id);
      if(mut==="early-accounting")t.live++;
    }
    return t;
  }
  const ops=[...sizes.map(n=>["alloc",n]),["trim"]];
  for(let i=0;i<C;i++)for(let g=0;g<=MAX;g++)for(let a=1;a<=2;a++)for(const k of ["read","write","close"])ops.push([k,i,g,a]);
  const q=[empty()],seen=new Set([key(q[0])]);let edges=0,denied=0,stale=0,foreign=0,trim=0,split=0,coalesce=0,exhausted=0;
  const defects={};const mutants=["omit-index","trim-index","stale","foreign","no-scrub","early-accounting"];
  for(let ix=0;ix<q.length;ix++){
    const s=q[ix];const inv=audit(s);if(inv)throw Error(inv);
    for(const op of ops){
      edges++;const t=transition(s,op);
      if(!t){denied++;if(op[0]==="alloc"&&s.gen===MAX)exhausted++;if(["read","write","close"].includes(op[0])&&s.slots[op[1]]?.req){if(op[3]===2)foreign++;else if(op[2]!==s.slots[op[1]].g)stale++}}
      else{
        if(t.defect)throw Error(t.defect);const bad=audit(t);if(bad)throw Error(bad);
        if(op[0]==="trim")trim++;
        if(op[0]==="alloc"&&t.tail===s.tail&&t.order.length>s.order.length)split++;
        if(op[0]==="close"&&t.order.length<s.order.length)coalesce++;
        const k=key(t);if(!seen.has(k)){seen.add(k);q.push(t)}
      }
      for(const mut of mutants)if(!defects[mut]){
        const m=transition(s,op,mut);const bad=m&&(m.defect||audit(m));if(bad)defects[mut]=bad;
      }
    }
  }
  if(mutants.some(m=>!defects[m])||!split||!coalesce||!trim||!stale||!foreign||!exhausted)throw Error("missing coverage");
  return {scope:"bounded serial abstract slot/index model; no Rust refinement",bounds:{slots:C,bytes:LIMIT,generations:MAX,requests:sizes},states:q.length,edges,denied,stale,foreign,trim,split,coalesce,exhausted,defects};
}
console.log(JSON.stringify(stableStateModel()));
