// Restricted, fail-closed scanner. Caller must first validate actual Wasm and enforce import allowlist.
export function checkReachable(bytes, importCount) {
 const bad=m=>{throw Error(m)}, need=(c,m)=>{if(!c)bad(m)};
 let p=0, end=bytes.length;
 const byte=()=>{need(p<end,"truncated");return bytes[p++]};
 const u=()=>{let n=0;for(let k=0;k<5;k++){const b=byte();need(k!==4||b<=15,"u32 overflow");n+=(b&127)*2**(7*k);if(!(b&128))return n}bad("bad u32")};
 const skip=n=>{need(n<=end-p,"truncated span");p+=n};
 const signed=max=>{for(let i=0;i<max;i++)if(!(byte()&128))return;bad("bad signed leb")};
 need([0,97,115,109,1,0,0,0].every(x=>byte()===x),"header");
 const bodies=[];let main=null,codeSeen=false,exportSeen=false;
 while(p<end){const id=byte(),n=u(),outer=end;need(n<=outer-p,"section length");end=p+n;
  need(![4,8,9].includes(id),"table/start/element section");
  if(id===7){need(!exportSeen,"duplicate export");exportSeen=true;const count=u();for(let i=0;i<count;i++){const len=u(),start=p;skip(len);const isMain=len===4&&[109,97,105,110].every((x,j)=>bytes[start+j]===x);const kind=byte(),index=u();if(isMain){need(kind===0&&main===null,"main export");main=index}}}
  else if(id===10){need(!codeSeen,"duplicate code");codeSeen=true;const count=u();for(let i=0;i<count;i++){const n=u(),start=p;skip(n);bodies.push([start,p])}}
  else p=end;
  need(p===end,"section trailing bytes");end=outer;
 }
 need(main!==null&&main>=importCount&&codeSeen,"defined main");
 const visited=new Set(),pending=[main];let directCalls=0,locals=0;
 while(pending.length){const f=pending.pop();if(f<importCount||visited.has(f))continue;visited.add(f);const body=bodies[f-importCount];need(body,"call target");[p,end]=body;const groups=u();for(let i=0;i<groups;i++){locals+=u();need([0x7f,0x7e,0x7d,0x7c].includes(byte()),"non-scalar local")}
  while(p<end){const op=byte();
   if([0x02,0x03,0x04,0x06].includes(op)){need([0x40,0x7f,0x7e,0x7d,0x7c].includes(byte()),"block type");continue}
   if(op===0x10){const target=u();need(target<importCount+bodies.length,"call target");pending.push(target);directCalls++;continue}
   if([0x07,0x08,0x09,0x0c,0x0d,0x18,0x20,0x21,0x22,0x23,0x24].includes(op)){u();continue}
   if(op===0x41||op===0x42){signed(op===0x41?5:10);continue}
   if(op===0x43||op===0x44){skip(op===0x43?4:8);continue}
   if([0,1,5,0x0b,0x0f,0x19,0x1a,0x1b].includes(op)||(op>=0x45&&op<=0xc4))continue;
   bad("forbidden or unsupported reachable opcode 0x"+op.toString(16));
  }
  need(bytes[end-1]===0x0b,"missing function end");
 }
 return {functions:visited.size,directCalls,locals};
}
export function selfTest(){
 const header=[0,97,115,109,1,0,0,0],section=(id,a)=>[id,a.length,...a], module=(bodies)=>Uint8Array.from([...header,...section(7,[1,4,109,97,105,110,0,0]),...section(10,[bodies.length,...bodies.flatMap(b=>[b.length,...b])])]);
 const expect=(b,m)=>{if(!b)throw Error(m)};
 const good=checkReachable(module([[0,0x10,1,0x0b],[1,1,0x7e,0x42,0x36,0x1a,0x0b],[0,0x40,0,0x0b]]),0);
 expect(good.functions===2&&good.directCalls===1&&good.locals===1,"reachable closure");
 let rejected=0;
 for(const op of [0x28,0x36,0x3f,0x40,0xfc,0xfd,0xfb,0x11,0x14,0xd0]){
   try{checkReachable(module([[0,0x10,1,0x0b],[0,op,0,0x0b]]),0)}catch(e){expect(e.message.includes("forbidden"),e.message);rejected++}
 }
 expect(rejected===10,"mutants");
 return {good,rejected};
}

export function testValidatedModules(){
 const check=(b,m)=>{if(!b)throw Error(m)};
 const header=[0,97,115,109,1,0,0,0],section=(id,a)=>[id,a.length,...a];
 const module=bodies=>Uint8Array.from([...header,...section(1,[1,0x60,0,0]),...section(3,[bodies.length,...bodies.map(()=>0)]),...section(5,[1,0,1]),...section(7,[1,4,109,97,105,110,0,0]),...section(10,[bodies.length,...bodies.flatMap(b=>[b.length,...b])])]);
 const main=[0,0x10,1,0x0b], leaf=[1,1,0x7e,0x42,0x36,0x1a,0x0b], store=[0,0x41,0,0x41,42,0x36,2,0,0x0b];
 const positive=module([main,leaf,store]);
 check(WebAssembly.validate(positive),"positive must be valid Wasm");
 new WebAssembly.Instance(new WebAssembly.Module(positive),{}).exports.main();
 check(checkReachable(positive,0).functions===2,"unreachable memory writer excluded");
 const negative=[
   store,
   [0,0x41,0,0x28,2,0,0x1a,0x0b],
   [0,0x3f,0,0x1a,0x0b],
   [0,0x41,1,0x40,0,0x1a,0x0b],
   [0,0x41,0,0x41,0,0x41,1,0xfc,11,0,0x0b]
 ];
 let rejected=0;
 for(const b of negative){
   const actual=module([main,b]);
   check(WebAssembly.validate(actual),"negative control must be valid Wasm");
   try{checkReachable(actual,0)}catch(e){check(e.message.includes("forbidden"),e.message);rejected++}
 }
 check(rejected===negative.length,"all reachable memory operations rejected");
 return {validPositive:1,validNegative:rejected};
}
