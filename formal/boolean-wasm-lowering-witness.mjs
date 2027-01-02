// Source-free execution of abstract Boolean lowering patterns in actual WebAssembly.
// This does NOT run the Atto compiler, prove its checker, or certify guest parity.
import assert from 'node:assert/strict';
const ops=['And','Or','Xor'], forms=['scalar','pack'];
const symbols=['T','F','E','I']; // E: typed bool evaluation fails; I: static invalid
const words=[[]];
for(let n=1;n<=6;n++) for(const w of words.filter(x=>x.length===n-1))
 for(const x of symbols) words.push([...w,x]);
const uleb=n=>{const b=[];do{const d=n%128;n=Math.floor(n/128);b.push(d+(n?128:0))}while(n);return b;};
const str=s=>[...uleb(s.length),...Buffer.from(s,'ascii')];
const section=(id,data)=>[id,...uleb(data.length),...data];
const constant=v=>[0x41,v?1:0];
const call=i=>[0x41,i,0x10,0]; // i32.const index; call imported operand
const bitop={And:0x71,Or:0x72,Xor:0x73};
function lower(op,form,w,mutant='none'){
  if(w.includes('I')||(form==='scalar'&&w.length<2))return null;
  if(w.length===0)return constant(op==='And');
  let order=[...w.keys()];if(mutant==='reverse')order.reverse();
  const operand=i=>mutant==='twice'?[...call(i),0x1a,...call(i)]:call(i);
  let code=operand(order[0]);
  for(const i of order.slice(1)){
    const lazy=(form==='scalar'&&mutant!=='eagerScalar'||form==='pack'&&mutant==='lazyPack')&&op!=='Xor';
    if(lazy)code=op==='And'?[...code,0x04,0x7f,...operand(i),0x05,...constant(false),0x0b]:[...code,0x04,0x7f,...constant(true),0x05,...operand(i),0x0b];
    else code=[...code,...operand(i),mutant==='xorAsOr'&&op==='Xor'?0x72:bitop[op]];
  }
  return code;
}
function execute(op,form,w,mutant='none'){
  const code=lower(op,form,w,mutant);if(code===null)return {kind:'reject',trace:[]};
  const body=[0,...code,0x0b]; // no declared locals, end
  const bytes=Uint8Array.from([
    0,97,115,109,1,0,0,0,
    ...section(1,[2,0x60,1,0x7f,1,0x7f,0x60,0,1,0x7f]),
    ...section(2,[1,...str('host'),...str('operand'),0,0]),
    ...section(3,[1,1]),
    ...section(7,[1,...str('run'),0,1]),
    ...section(10,[1,...uleb(body.length),...body]),
  ]);
  const trace=[];
  const fault=new Error('modeled operand failure');
  const instance=new WebAssembly.Instance(new WebAssembly.Module(bytes),{host:{operand(i){
    assert.ok(i>=0&&i<w.length);trace.push(i);if(w[i]==='E')throw fault;return Number(w[i]==='T');
  }}});
  try{const v=instance.exports.run();assert.ok(v===0||v===1);return {kind:'value',value:Boolean(v),trace};}
  catch(e){if(e!==fault)throw e;return {kind:'fault',trace};}
}
function expected(op,form,w){
  if(w.includes('I')||(form==='scalar'&&w.length<2))return {kind:'reject',trace:[]};
  const f=w.indexOf('E');
  const d=form==='scalar'&&op!=='Xor'?w.indexOf(op==='And'?'F':'T'):-1;
  const n=Math.min(w.length,Math.min(f<0?w.length:f,d<0?w.length:d)+1);
  const reached=w.slice(0,n),trace=[...reached.keys()];
  if(reached.includes('E'))return {kind:'fault',trace};
  return {kind:'value',value:op==='And'?reached.every(x=>x==='T'):op==='Or'?reached.includes('T'):reached.filter(x=>x==='T').length%2===1,trace};
}
const counts={reject:0,fault:0,value:0};let comparisons=0;
for(const w of words)for(const op of ops)for(const form of forms){
  const want=expected(op,form,w),got=execute(op,form,w);
  assert.deepEqual(got,want,`${op} ${form} ${w.join('')}`);counts[want.kind]++;comparisons++;
}
const controls=[['And','scalar',['F','E'],'eagerScalar'],['And','pack',['F','E'],'lazyPack'],['Or','pack',['T','E'],'lazyPack'],['Xor','scalar',['T','T'],'xorAsOr'],['Xor','pack',['T','F','T'],'reverse'],['Or','pack',['F','T'],'twice']];
for(const [op,form,w,m] of controls) assert.notDeepEqual(execute(op,form,w,m),expected(op,form,w),m);
assert.equal(comparisons,32766);
console.log(JSON.stringify({sequences:words.length,comparisons,actualWasmInvocations:counts.fault+counts.value,hostStaticRejections:counts.reject,completed:counts.value,operandFaults:counts.fault,mutationsDetected:controls.length,scope:'standalone lowering witness, not Atto compiler/guest CI'},null,2));
