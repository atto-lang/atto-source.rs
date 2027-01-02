// Source-free Wasm reference experiment, not execution of the Rust emitter.
import assert from 'node:assert/strict';
const keys = ['f@2#region', 'f@10#branch', 'f@1#function', 'f@3#cleanup'];
const canonical = [...keys].sort();
function* perms(a) {
  if (!a.length) { yield []; return; }
  for (let i=0;i<a.length;i++) for (const p of perms(a.filter((_,j)=>i!==j))) yield [a[i],...p];
}
const u = n => { const a=[]; do { const x=n&127; n>>>=7; a.push(x|(n?128:0)); } while(n); return a; };
const sec=(id,a)=>[id,...u(a.length),...a];
const name=s=>[...u(Buffer.byteLength(s)),...Buffer.from(s)];
function run(order, base, mutant='') {
  const n=order.length;
  const rank=order.map(k=>canonical.indexOf(k));
  const idx=(i,kind)=>base+(mutant===kind?i:rank[i]);
  const types=[1,0x60,0,1,0x7e], funcs=[1,0];
  const globals=[...u(base+n+1)];
  for(let j=0;j<base+n+1;j++) globals.push(0x7e,1,0x42,j<base?17:j===base+n?29:0,0x0b);
  const exports=[...u(n+3),...name('main'),0,0,...name('before'),3,0,...name('after'),3,...u(base+n)];
  for(let j=0;j<n;j++) exports.push(...name(`cov_${j}`),3,...u(base+j));
  const body=[0];
  for(let i=0;i<n;i++) for(let j=0;j<rank[i]+1;j++) {
    body.push(0x23,...u(idx(i,'get')),0x42,1,0x7c,0x24,...u(idx(i,'set')));
  }
  body.push(0x42,42,0x0b);
  const bytes=Uint8Array.from([0,97,115,109,1,0,0,0,...sec(1,types),...sec(3,funcs),...sec(6,globals),...sec(7,exports),...sec(10,[1,...u(body.length),...body])]);
  const e=new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;
  assert.equal(e.main(),42n);
  assert.equal(e.before.value,17n); assert.equal(e.after.value,29n);
  assert.deepEqual(canonical.map((_,i)=>e[`cov_${i}`].value),[1n,2n,3n,4n]);
}
let total=0;
for(const p of perms(keys)) for(const base of [1,2,127]) {run(p,base);total++;}
for(const mutant of ['get','set']) assert.throws(()=>run(keys,2,mutant),assert.AssertionError);
console.log(`${total} actual Wasm reference executions; 2/2 remap mutants detected`);
