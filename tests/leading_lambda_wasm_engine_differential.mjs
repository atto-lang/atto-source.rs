// Exercise production Rust-emitted Wasm, not a host rewrite of arithmetic.
// Test-only export of the single lifted helper; code, types and globals remain
// byte-identical. Engine tiers are not Rust compiler optimization settings.
import assert from 'node:assert/strict';
import {readFileSync,writeFileSync,mkdtempSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const compiler=resolve(process.argv[2]),work=mkdtempSync(join(tmpdir(),'atto-rust-opt-'));
const hash=b=>createHash('sha256').update(b).digest('hex');
const lo=-(1n<<63n),hi=(1n<<63n)-1n,mask=(1n<<64n)-1n;
function uleb(n){const out=[];do{const b=n%128;n=Math.floor(n/128);out.push(b|(n?128:0));}while(n);return Buffer.from(out);}
function readU(b,p){let n=0,shift=0;for(let k=0;k<5;k++){assert(p.i<b.length);const x=b[p.i++];n+=(x&127)*2**shift;if(!(x&128)){assert(n<=0xffffffff);return n;}shift+=7;}throw Error('invalid uleb');}
function name(b,p){const n=readU(b,p),end=p.i+n;assert(end<=b.length);const s=b.subarray(p.i,end).toString('utf8');p.i=end;return s;}
function encodeName(s){const b=Buffer.from(s);return Buffer.concat([uleb(b.length),b]);}
function expose(bytes){
 const module=new WebAssembly.Module(bytes);
 assert.deepEqual(WebAssembly.Module.imports(module),[]);
 assert.deepEqual(WebAssembly.Module.exports(module).map(x=>x.name),['main','panic_code']);
 const sections=WebAssembly.Module.customSections(module,'name');assert.equal(sections.length,1);
 const b=Buffer.from(sections[0]),p={i:0};assert.equal(b[p.i++],1);
 const n=readU(b,p);assert.equal(p.i+n,b.length);
 const count=readU(b,p),found=[];
 for(let i=0;i<count;i++){const idx=readU(b,p),s=name(b,p);if(s.startsWith('$lambda_'))found.push({idx,s});}
 assert.equal(p.i,b.length);assert.equal(found.length,1);assert.equal(found[0].s,'$lambda_0');
 const parts=[bytes.subarray(0,8)];p.i=8;let changed=0;
 while(p.i<bytes.length){
  const start=p.i,id=bytes[p.i++],len=readU(bytes,p),end=p.i+len;assert(end<=bytes.length);
  if(id!==7)parts.push(bytes.subarray(start,end));
  else{
   const count=readU(bytes,p);assert.equal(count,2);
   const body=Buffer.concat([uleb(count+1),bytes.subarray(p.i,end),encodeName('test_probe'),Buffer.from([0]),uleb(found[0].idx)]);
   parts.push(Buffer.from([7]),uleb(body.length),body);changed++;
  }
  p.i=end;
 }
 assert.equal(changed,1);
 const adapted=Buffer.concat(parts),mod=new WebAssembly.Module(adapted);
 assert.deepEqual(WebAssembly.Module.exports(mod).map(x=>x.name),['main','panic_code','test_probe']);
 return {mod,adapted};
}
function compile(id,source){
 const path=join(work,id+'.atto'),out=path+'.wasm';writeFileSync(path,source);
 const r=spawnSync(compiler,[path,'-o',out],{encoding:'utf8',timeout:30000});
 assert.ifError(r.error);assert.equal(r.status,0,r.stderr);
 return readFileSync(out);
}
let total=0,controls=0;
try{
 for(const [style,prefix] of [['angle','<int>'],['bullet','int •']]){
  for(const [op,args] of [['+','20,22'],['-','64,22'],['*','6,7']]){
   const id=style+({'+':'-add','-':'-sub','*':'-mul'}[op]);
   const bytes=compile(id,`pub fnc main(): int { const f = ${prefix} |int x,int y| -> x ${op} y; return f(${args}); }`);
   const original=new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;
   assert.equal(original.main(),42n);assert.equal(original.panic_code.value,0);controls++;
   const {mod,adapted}=expose(bytes),g=new WebAssembly.Instance(mod).exports;
   let comparisons=0,traps=0;
   function check(a,b){
    const want=op==='+'?a+b:op==='-'?a-b:a*b;
    assert.equal(g.panic_code.value,0);
    if(want<lo||want>hi){
     assert.throws(()=>g.test_probe(a,b),WebAssembly.RuntimeError);
     assert.equal(g.panic_code.value,1);traps++;
     // Explicit test observer reset; never claim guest recovery semantics.
     g.panic_code.value=0;
    }else{assert.equal(g.test_probe(a,b),want);assert.equal(g.panic_code.value,0);}
    comparisons++;
   }
   for(let a=-128n;a<=127n;a++)for(let b=-128n;b<=127n;b++)check(a,b);
   const edges=[lo,lo+1n,-3037000500n,-2n,-1n,0n,1n,2n,3037000500n,hi-1n,hi];
   for(const a of edges)for(const b of edges)check(a,b);
   let state=0x8ef0d5721a67c931n;
   function next(){state^=state<<13n;state&=mask;state^=state>>7n;state^=state<<17n;state&=mask;return BigInt.asIntN(64,state);}
   for(let i=0;i<4096;i++)check(next(),next());
   assert.equal(comparisons,69753);assert(traps>0);
   console.log(JSON.stringify({id,comparisons,traps,originalSha256:hash(bytes),adaptedSha256:hash(adapted)}));total+=comparisons;
  }
  for(const [kind,body,trap] of [
   ['unused',`const f = ${prefix} |int x,int y| -> x; return f(42,9223372036854775807+1);`,true],
   ['intermediate',`const f = ${prefix} |int x| -> x; return f(9223372036854775807)+f(1)-f(1);`,true],
   ['shadow',`const x = 99; const f = ${prefix} |int x| -> x+2; return f(40);`,false]
  ]){
   const bytes=compile(style+'-'+kind,`pub fnc main(): int { ${body} }`),mod=new WebAssembly.Module(bytes);
   assert.deepEqual(WebAssembly.Module.imports(mod),[]);
   const g=new WebAssembly.Instance(mod).exports;
   if(trap){assert.throws(()=>g.main(),WebAssembly.RuntimeError);assert.equal(g.panic_code.value,1);}
   else{assert.equal(g.main(),42n);assert.equal(g.panic_code.value,0);}
   controls++;
  }
 }
 assert.equal(total,418518);assert.equal(controls,12);
 console.log('RUST_WASM_ENGINE_DIFFERENTIAL_PASS comparisons='+total+' controls='+controls);
}finally{rmSync(work,{recursive:true,force:true});}
