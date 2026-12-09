// Independent Wasm reference, not a Rust emitter or compiled Atto guest test.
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
const body=code=>[...u(code.length+2),0,...code,0x0b];
function run(order, base, mutant='') {
  const n=order.length;
  const rank=order.map(k=>canonical.indexOf(k));
  const idx=(i,kind)=>base+(mutant===kind?i:rank[i]);
  // main and all read-only getters have () -> i64 signatures.
  const types=[1,0x60,0,1,0x7e], funcs=[...u(n+1),...Array(n+1).fill(0)];
  const globals=[...u(base+n+1)];
  for(let j=0;j<base+n+1;j++) globals.push(0x7e,1,0x42,j<base?17:j===base+n?29:0,0x0b);
  const exports=[...u(n+3),...name('main'),0,0,...name('before'),3,0,...name('after'),3,...u(base+n)];
  for(let j=0;j<n;j++) {
    exports.push(...name(`__atto_cov_site_${j}`),...(mutant==='writable'?[3,...u(base+j)]:[0,...u(j+1)]));
  }
  const main=[];
  for(let i=0;i<n;i++) for(let j=0;j<rank[i]+1;j++) {
    main.push(0x23,...u(idx(i,'get')),0x42,1,0x7c,0x24,...u(idx(i,'set')));
  }
  main.push(0x42,42);
  const getters=Array.from({length:n},(_,j)=>body([0x23,...u(base+(mutant==='getter'?n-1-j:j))]));
  const bytes=Uint8Array.from([0,97,115,109,1,0,0,0,...sec(1,types),...sec(3,funcs),...sec(6,globals),...sec(7,exports),...sec(10,[...u(n+1),...body(main),...getters.flat()])]);
  const m=new WebAssembly.Module(bytes);
  const e=new WebAssembly.Instance(m).exports;
  const actual=WebAssembly.Module.exports(m).filter(x=>x.name.startsWith('__atto_cov_'));
  assert.deepEqual(actual,canonical.map((_,i)=>({name:`__atto_cov_site_${i}`,kind:'function'})));
  const snapshot=()=>canonical.map((_,i)=>e[`__atto_cov_site_${i}`]());
  assert.deepEqual(snapshot(),[0n,0n,0n,0n]);
  assert.equal(e.main(),42n);
  assert.equal(e.before.value,17n); assert.equal(e.after.value,29n);
  assert.deepEqual(snapshot(),[1n,2n,3n,4n]);
  assert.deepEqual(snapshot(),[1n,2n,3n,4n]); // observation must not change counts
  assert.equal(e.main(),42n);
  assert.deepEqual(snapshot(),[2n,4n,6n,8n]);
  assert.equal(e.before.value,17n); assert.equal(e.after.value,29n);
}
let total=0;
for(const p of perms(keys)) for(const base of [1,2,127,128]) {run(p,base);total++;}
// Deliberately noncanonical visitation order: omitted get/set relocation is observable.
for(const mutant of ['get','set','getter','writable']) assert.throws(()=>run(keys,2,mutant),assert.AssertionError);
console.log(JSON.stringify({referenceWasmExecutions:total,rejectedMutants:4,scope:'read-only proposed full-site ABI; not compiler integration'}));
