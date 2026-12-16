// SOURCE_FREE_OPCODE_REFERENCE_ONLY: independent Wasm encoding, not attoc output.
import assert from 'node:assert/strict';
const uleb = n => { const out=[]; do { let b=n&127; n>>>=7; if(n)b|=128;out.push(b); }while(n);return out; };
const section=(id,body)=>[id,...uleb(body.length),...body];
function moduleBytes(slot, consume) {
  const count=slot+1;
  const get=i=>[0x20,...uleb(i)], set=i=>[0x21,...uleb(i)];
  const gate=[...get(slot),0x04,0x40,...(consume?[0x41,0,...set(slot)]:[]),...get(count),0x41,1,0x6a,...set(count),0x0b];
  const locals=[1,...uleb(count),0x7f];
  // Parameter 0 carries the initial flag; copy it to the tested slot.
  const body=[...locals,...get(0),...set(slot),...gate,...gate,...get(count),0x0b];
  return Uint8Array.from([0,97,115,109,1,0,0,0,
    ...section(1,[1,0x60,1,0x7f,1,0x7f]),...section(3,[1,0]),
    ...section(7,[1,3,114,117,110,0,0]),...section(10,[1,...uleb(body.length),...body])]);
}
let comparisons=0, mutants=0;
for(let slot=0;slot<1024;slot++) {
  for(const consume of [true,false]) {
    const bytes=moduleBytes(slot,consume);
    assert.ok(WebAssembly.validate(bytes));
    const run=new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.run;
    for(const flag of [0,1,-1,2147483647]) {
      const actual=run(flag);
      assert.equal(actual,flag===0?0:consume?1:2);
      comparisons++;
      if(!consume&&flag!==0) {assert.notEqual(actual,1);mutants++;}
    }
  }
}
console.log(JSON.stringify({slots:1024,comparisons,mutant_rejections:mutants}));
