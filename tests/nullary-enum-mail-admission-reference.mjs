// Host-only reference candidate. NOT a registered ABI or production runtime.
// Input schema/image binding is trusted host configuration, not guest authentication.
// No CONTROL authority, remote serialization, or compiled guest lowering.
function createEnumAdmission(image, schemas, maxMail=16) {
  const max = 256;
  const uint = (n, limit) => Number.isSafeInteger(n) && n >= 0 && n < limit;
  if (!/^[0-9a-f]{64}$/.test(image) || !Array.isArray(schemas) || schemas.length<1 || schemas.length>max || !uint(maxMail,max+1) || maxMail===0) throw Error("invalid host image profile");
  const families=new Map();
  for(const schema of schemas) {
    if (!uint(schema.family,max) || families.has(schema.family) || !Array.isArray(schema.variants) || schema.variants.length<1 || schema.variants.length>max) throw Error("invalid family");
    const tags=new Set();
    for(const tag of schema.variants) {
      if (!uint(tag,max) || tags.has(tag)) throw Error("invalid variant");
      tags.add(tag);
    }
    families.set(schema.family,tags);
  }
  const records=new Map(), tickets=new WeakMap();
  const validId=id=>typeof id==="string"&&/^[A-Za-z0-9_-]{1,64}$/.test(id);
  function issue(id,gen,receives,sends) {
    if (!validId(id)||!Number.isSafeInteger(gen)||gen<1||!families.has(receives)||(sends!==null&&!families.has(sends))) throw Error("invalid host registration");
    const previous=records.get(id);
    if(previous && (previous.live||gen<=previous.generation)) throw Error("generation must advance after retirement");
    if (!previous && records.size>=max) throw Error("actor registry capacity");
    const ticket=Object.freeze(Object.create(null));
    const record={id,generation:gen,receives,sends,live:true,mail:[],next:0};
    records.set(id,record);tickets.set(ticket,record);
    return ticket;
  }
  const resolve=ticket=>{
    const record=tickets.get(ticket);
    return record&&record.live&&records.get(record.id)===record?record:null;
  };
  function admit(senderTicket,targetTicket,frame) {
    const sender=resolve(senderTicket), target=resolve(targetTicket);
    if(!sender||!target) return "STALE_CAPABILITY";
    if(!Array.isArray(frame)||frame.length!==2) return "BAD_FRAME";
    const [family,tag]=frame;
    if(!uint(family,max)||!uint(tag,max)||!families.get(family)?.has(tag)) return "BAD_FRAME";
    if(sender.sends!==family||target.receives!==family) return "WRONG_FAMILY";
    if(target.mail.length>=maxMail) return "FULL";
    if(target.next===Number.MAX_SAFE_INTEGER) return "EXHAUSTED";
    const notice=Object.freeze({family,tag,sequence:target.next,generation:target.generation});
    target.mail.push(notice);target.next++;
    return "ACCEPTED";
  }
  function drain(ticket) {
    const r=resolve(ticket);
    return r?r.mail.shift()??null:null;
  }
  function retire(ticket) {
    const r=resolve(ticket);
    if(!r)return null;
    r.live=false;
    const discarded=r.mail.length;
    r.mail.length=0;
    return discarded;
  }
  return Object.freeze({issue,admit,drain,retire});
}
function runReferenceTests(make) {
  let count=0;
  const eq=(actual,expected)=>{count++;if(JSON.stringify(actual)!==JSON.stringify(expected))throw Error(`expected ${JSON.stringify(expected)} got ${JSON.stringify(actual)}`)};
  const throws=f=>{let failed=false;try{f()}catch{failed=true}eq(failed,true)};
  const image="a".repeat(64), schemas=[{family:1,variants:[0,2]},{family:2,variants:[0,2]}];
  const gate=make(image,schemas,2);
  const sender=gate.issue("sender",1,2,1), receiver=gate.issue("receiver",1,1,null), wrong=gate.issue("wrong",1,2,2);
  schemas[0].variants.push(9);
  eq(gate.admit(sender,receiver,[1,9]),"BAD_FRAME");
  eq(gate.admit(wrong,receiver,[2,0]),"WRONG_FAMILY");
  eq(gate.admit(sender,receiver,[2,0]),"WRONG_FAMILY");
  eq(gate.admit(receiver,receiver,[1,0]),"WRONG_FAMILY");
  eq(gate.admit({},receiver,[1,0]),"STALE_CAPABILITY");
  eq(gate.admit(sender,{},[1,0]),"STALE_CAPABILITY");
  const other=make(image,[{family:1,variants:[0,2]}],2);
  eq(gate.admit(other.issue("sender",1,1,1),receiver,[1,0]),"STALE_CAPABILITY");
  for(const bad of [null,[],[1],[1,0,"CONTROL"],["1",0],[1,"0"],[1,-1],[1,1.5],[1,NaN],[1,256],[1,1],[3,0],[-1,0],[1n,0],[1,0n],{family:1,tag:0}])eq(gate.admit(sender,receiver,bad),"BAD_FRAME");
  eq(gate.drain(receiver),null);
  eq(gate.admit(sender,receiver,[1,0]),"ACCEPTED");
  eq(gate.admit(sender,receiver,[1,2]),"ACCEPTED");
  eq(gate.admit(sender,receiver,[1,0]),"FULL");
  eq(gate.drain(receiver),{family:1,tag:0,sequence:0,generation:1});
  eq(gate.admit(sender,receiver,[1,0]),"ACCEPTED");
  eq(gate.drain(receiver),{family:1,tag:2,sequence:1,generation:1});
  eq(gate.retire(receiver),1);
  eq(gate.drain(receiver),null);
  eq(gate.admit(sender,receiver,[1,2]),"STALE_CAPABILITY");
  throws(()=>gate.issue("receiver",1,1,null));
  const replacement=gate.issue("receiver",2,1,null);
  eq(gate.admit(sender,replacement,[1,2]),"ACCEPTED");
  eq(gate.drain(replacement),{family:1,tag:2,sequence:0,generation:2});
  eq(gate.retire(sender),0);
  eq(gate.admit(sender,replacement,[1,0]),"STALE_CAPABILITY");
  throws(()=>make("not-a-digest",[{family:1,variants:[0]}]));
  throws(()=>make(image,[{family:1,variants:[0,0]}]));
  throws(()=>make(image,[{family:1,variants:[0]},{family:1,variants:[0]}]));
  throws(()=>make(image,[{family:1,variants:[]}]));
  throws(()=>make(image,[{family:1,variants:[0]}],0));
  const small=make(image,[{family:1,variants:[0]}],1);
  const tickets=Array.from({length:256},(_,i)=>small.issue(`id${i}`,1,1,1));
  throws(()=>small.issue("overflow",1,1,1));
  eq(small.admit(tickets[0],tickets[255],[1,0]),"ACCEPTED");
  eq(small.admit(tickets[0],tickets[255],[1,0]),"FULL");
  return count;
}
console.log("PASS: "+runReferenceTests(createEnumAdmission)+" nullary enum DATA admission reference assertions");
