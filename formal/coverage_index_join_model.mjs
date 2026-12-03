// Independent finite relation oracle; not execution of the Rust verifier.
import assert from 'node:assert/strict';
function verify(records, sites) {
  const byIndex=new Map(), names=new Map();
  for (const r of records) {
    if(r.rejected || byIndex.has(r.index)) return false;
    byIndex.set(r.index,r);
    names.set(r.base,(names.get(r.base)||0)+1);
  }
  const entries=new Set(), referenced=new Set(), keys=new Set();
  for(const s of sites) {
    const r=byIndex.get(s.index);
    if(!r || s.body!==r.base+(names.get(r.base)>1?'~'+r.index:'')) return false;
    referenced.add(s.index);
    if (!['function','region','branch','error','cleanup'].includes(s.kind) || (s.kind==='region' && s.statement===null)) return false;
    let suffix;
    if(s.kind==='function') {
      if(s.statement!==null || s.pos!==r.pos || entries.has(s.index)) return false;
      entries.add(s.index); suffix='';
    } else if(s.statement!==null) {
      if(!['region','error'].includes(s.kind) || !Number.isInteger(s.statement) || s.statement<0 || r.sites[s.statement]!==s.pos) return false;
      suffix='/site/'+s.statement;
    } else suffix='/coverage/'+s.event;
    const key=s.body+suffix;
    if(keys.has(key)) return false;
    keys.add(key);
  }
  return sites.length>0 && [...referenced].every(i=>entries.has(i));
}
let good=0, bad=0;
for(let n=1;n<=3;n++) for(let same=0;same<=1;same++) for(let repeated=0;repeated<=1;repeated++) {
  const records=Array.from({length:n},(_,index)=>({index,base:same?'f/1':`f${index}/1`,pos:1,sites:[2,repeated?2:3],rejected:false}));
  const sites=records.flatMap(r=>{
    const body=r.base+(same&&n>1?'~'+r.index:'');
    return [{index:r.index,body,kind:'function',statement:null,event:0,pos:r.pos},
      ...r.sites.map((pos,statement)=>({index:r.index,body,kind:'region',statement,event:statement+1,pos})),
      {index:r.index,body,kind:'cleanup',statement:null,event:3,pos:4}];
  });
  assert.ok(verify(records,sites)); good++;
  assert.ok(verify([...records].reverse(),[...sites].reverse())); good++;
  const replace=(index,fields)=>sites.map((s,i)=>i===index?{...s,...fields}:s);
  const mutants=[
    [records,replace(1,{statement:null})],
    [records,replace(3,{kind:'unknown'})],
    [records,replace(1,{body:'wrong'})],
    [records,replace(1,{index:99})],
    [records,replace(1,{statement:2})],
    [records,replace(1,{pos:99})],
    [records,replace(1,{kind:'cleanup'})],
    [records,sites.slice(1)],
    [records,[...sites,sites[1]]],
    [[...records,records[0]],sites],
    [records.map((r,i)=>i===0?{...r,rejected:true}:r),sites],
  ];
  for(const [r,s] of mutants) {assert.equal(verify(r,s),false);bad++;}
}
console.log(`${good} accepted identity cases; ${bad} rejected identity mutations`);
