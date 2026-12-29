// Real compiler executable and full-width guest oracle. No mocks/fallback.
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
import {createHash} from 'node:crypto';
const compiler=resolve(process.env.ATTOC||'target/release/attoc');
const tmp=mkdtempSync(join(tmpdir(),'atto-explicit-fnc-'));
const positive=[
 ['named','fnc f(int x): int -> x + 1; pub fnc main(): int { return f(41); }'],
 ['pipe','pub fnc main(): int { fnc f = |int x|: int -> x + 1; return f(41); }'],
 ['anonymous','pub fnc main(): int { const f = fnc(int x): int -> x + 1; return f(41); }'],
 ['marked','pub fnc main(): int { fnc f = (int x): int -> x + 1; return f(41); }'],
 ['zero','pub fnc main(): int { fnc f = (): int -> 42; return f(); }'],
 ['two','pub fnc main(): int { fnc f = (int x, int y): int -> x + y; return f(19,23); }'],
 ['grouping','pub fnc main(): int { return (40 + 2); }'],
];
const negative=[
 ['unmarked','pub fnc main(): int { const f = (int x): int -> x; return f(41); }',null],
 ['duplicate','pub fnc main(): int { fnc f = (int x, int x): int -> x; return f(41); }','E_DUPLICATE'],
 ['missing-result','pub fnc main(): int { fnc f = (int x) -> x; return f(41); }',null],
 ['wrong-result','pub fnc main(): int { fnc f = (int x): bool -> x; return f(41); }',null],
 ['missing-semi','pub fnc main(): int { fnc f = (int x): int -> x return f(41); }',null],
 ['unsupported-owned','pub fnc main(): int { const f = fnc(String x): int -> 42; return f("a"); }','E_UNSUPPORTED'],
];
const hash=b=>createHash('sha256').update(b).digest('hex');
function build(id,source,attempt){
 const src=join(tmp,id+'.atto'),out=join(tmp,id+'-'+attempt+'.wasm');
 writeFileSync(src,source);assert(!existsSync(out));
 const r=spawnSync(compiler,[src,'-o',out],{cwd:tmp,encoding:'utf8',timeout:30000,maxBuffer:1<<20});
 assert.ifError(r.error);assert.equal(r.signal,null);assert.notEqual(r.status,null);
 return {r,out};
}
try {
 for(const [id,source] of positive){
  const a=build(id,source,0),b=build(id,source,1);
  for(const x of [a,b])assert.equal(x.r.status,0,x.r.stderr);
  const bytes=readFileSync(a.out);assert.deepEqual(bytes,readFileSync(b.out));assert(WebAssembly.validate(bytes));
  const guest=spawnSync(process.execPath,['-e',"const m=new WebAssembly.Module(require('node:fs').readFileSync(process.argv[1])); if(WebAssembly.Module.imports(m).length)process.exit(2); const e=new WebAssembly.Instance(m,{}).exports; if(e.main()!==42n||e.panic_code?.value!==0)process.exit(3);",a.out],{timeout:10000,encoding:'utf8'});
  assert.ifError(guest.error);assert.equal(guest.signal,null);assert.equal(guest.status,0,guest.stderr);
  console.log(JSON.stringify({id,source_sha256:hash(source),artifact_sha256:hash(bytes),result:'GUEST_EXECUTED_42'}));
 }
 for(const [id,source,expected] of negative){
  const a=build(id,source,0),b=build(id,source,1);
  const codes=[];
  for(const x of [a,b]){
   assert.equal(x.r.status,1,x.r.stderr);assert(!existsSync(x.out));
   const code=x.r.stderr.match(/\bE_[A-Z0-9_]+\b/)?.[0];assert(code);if(expected)assert.equal(code,expected);codes.push(code);
  }
  assert.equal(codes[0],codes[1]);
  console.log(JSON.stringify({id,source_sha256:hash(source),result:'REJECTED_NO_ARTIFACT',diagnostic:codes[0],reason_verified:expected!==null}));
 }
}finally{rmSync(tmp,{recursive:true,force:true});}
