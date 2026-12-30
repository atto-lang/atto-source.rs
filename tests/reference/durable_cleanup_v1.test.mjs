// REFERENCE_ONLY: execute C-compiled Wasm, not attoc-generated guest.
import assert from 'node:assert/strict';
import fs from 'node:fs';
const mod = new WebAssembly.Module(fs.readFileSync(process.argv[2] ?? 'durable_cleanup_v1.wasm'));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
const sequences = [[]];
for (const a of [1,2,3]) { sequences.push([a]); for(const b of [1,2,3]) if(b!==a){sequences.push([a,b]);for(const c of [1,2,3])if(c!==a&&c!==b)sequences.push([a,b,c]);}}
let cases=0,drained=0,rejected=0,retirements=0,suspensions=0;
for(const sites of sequences) for(const cause of [1,2,3]) for(let parks=0;parks<4;parks++) for(const pin of [false,true]) {
  const x=new WebAssembly.Instance(mod,{}).exports;
  const a=x.dc_admit(0),b=x.dc_admit(1);
  assert.ok(a&&b&&a!==b);
  const snapshot=()=>Buffer.from(new Uint8Array(x.memory.buffer,x.dc_storage(),x.dc_storagebytes()));
  const no=(fn,...args)=>{const before=snapshot();assert.equal(fn(...args),0);assert.deepEqual(snapshot(),before);rejected++;};
  const yes=(fn,...args)=>assert.equal(fn(...args),1);
  no(x.dc_admit,0);no(x.dc_register,a,0,0n);no(x.dc_register,a,4,0n);
  yes(x.dc_register,b,1,91n);
  const values=sites.map((site,i)=>[0n,-1n,9223372036854775807n][i]+BigInt(site));
  sites.forEach((site,i)=>{yes(x.dc_register,a,site,values[i]);no(x.dc_register,a,site,123n);});
  if(pin){yes(x.dc_pin,a);no(x.dc_pin,a);}
  for(let i=0;i<parks;i++){yes(x.dc_park,a);no(x.dc_register,a,1,0n);no(x.dc_release,a);if(i===parks-1&&cause===2)break;yes(x.dc_resume,a);suspensions++;}
  const result=-9223372036854775808n;
  no(x.dc_step,a);no(x.dc_begin,a,0,result);
  yes(x.dc_begin,a,cause,result);no(x.dc_begin,a,1,99n);no(x.dc_resume,a);no(x.dc_release,a);
  for(let i=0;i<sites.length;i++){yes(x.dc_step,a);drained++;no(x.dc_release,a);}
  assert.equal(x.dc_step(a),2);no(x.dc_step,a);assert.equal(x.dc_cause(a),cause);
  assert.equal(x.dc_result(a),cause===1?result:0n);
  const expected=values.slice().reverse().reduce((t,v)=>BigInt.asIntN(64,t*257n+v),0n);
  assert.equal(x.dc_trace(a),expected);assert.equal(x.dc_steps(a),sites.length);
  if(pin){no(x.dc_release,a);yes(x.dc_unpin,a);no(x.dc_unpin,a);}
  yes(x.dc_release,a);retirements++;no(x.dc_release,a);
  const next=x.dc_admit(0);assert.notEqual(next,a);no(x.dc_register,a,1,5n);no(x.dc_begin,a,1,0n);no(x.dc_unpin,a);
  yes(x.dc_begin,next,1,7n);assert.equal(x.dc_step(next),2);assert.equal(x.dc_trace(next),0n);assert.equal(x.dc_result(next),7n);yes(x.dc_release,next);retirements++;
  assert.equal(x.dc_phase(b),1);yes(x.dc_begin,b,1,9n);yes(x.dc_step,b);assert.equal(x.dc_step(b),2);assert.equal(x.dc_trace(b),91n);assert.equal(x.dc_result(b),9n);yes(x.dc_release,b);retirements++;
  assert.equal(x.memory.buffer.byteLength,131072);cases++;
}
console.log(JSON.stringify({cases,drained,rejected,retirements,suspensions}));
