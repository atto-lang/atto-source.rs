// node test.mjs /path/to/compiled-emitter [counter.trace]
import {spawnSync} from 'node:child_process';
import {writeFileSync} from 'node:fs';
import assert from 'node:assert/strict';
const [, , tool, dest]=process.argv;
function compile(input,valid=true){
  const p=spawnSync(tool,[],{input});
  if(p.error) throw p.error;
  assert.equal(p.signal,null);
  if(!valid){
    assert.equal(p.status,1);
    assert.equal(p.stdout.length,0);
    return;
  }
  assert.equal(p.status,0);
  return new WebAssembly.Instance(new WebAssembly.Module(p.stdout)).exports;
}
const header='RIR2 64 02\n';
for(const bad of ['',header,header+'a0001\n'.repeat(257),'RIR2 12 02\na0001\n',
    'RIR2 64 17\na0001\n',header+'a0001\nx0000\n',
    ...['a0102\n','w0001','a0001\r\n','x00-1\n','q0001\n'].map(x=>header+x)]) compile(bad,false);
const two=x=>String(x).padStart(2,'0');
for(const width of [8,16,32,64]) for(let n=2;n<=16;n++){
  const wrap=x=>BigInt.asUintN(width,x);
  const ops=Array.from({length:n===16?256:n+3},(_,i)=>['asxw'[i%4],i%n,(i+1)%n]);
  const src='RIR2 '+two(width)+' '+two(n)+'\n'+ops.map(([op,a,b])=>op+two(a)+two(b)+'\n').join('');
  const mod=compile(src);
  for(let k=0;k<128;k++){
    const input=Array.from({length:n},(_,i)=>wrap(k?BigInt(k*n+i)*0x9e3779b97f4a7c15n:-1n));
    const want=input.slice();
    for(const [op,a,b] of ops){
      const x=want[a],y=want[b];
      if(op==='w') [want[a],want[b]]=[y,x];
      else want[a]=wrap(op==='a'?x+y:op==='s'?x-y:x^y);
    }
    const actual=mod.forward(...input);
    assert.deepEqual(actual.map(wrap),want);
    assert.deepEqual(mod.inverse(...actual).map(wrap),input);
  }
}
console.log('PASS 60 profiles x 128 states, 11 invalid programs');
if(dest){
  const mod=compile(header+'a0001\nx0001\n');
  const trace=Buffer.alloc(16000000);
  let state=1n;
  for(let j=0;j<2000000;j++){
    const back=j>=1000000;
    const i=BigInt(back?2000000-j:j+1);
    const x=BigInt.asUintN(64,i*0x9e3779b97f4a7c15n);
    const m=BigInt.asIntN(64,x<<17n|x>>47n);
    const [next,mail]=(back?mod.inverse:mod.forward)(state,m);
    assert.equal(mail,m);
    state=next;
    trace.writeBigInt64LE(state,j*8);
    if(j===999999) assert.equal(state,769974851575993129n);
  }
  assert.equal(state,1n);
  writeFileSync(dest,trace,{flag:'wx'});
}

