// Independent compiler/checker composite diagnostic. No codegen authority.
import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createHash} from 'node:crypto';
assert.equal(process.argv.length,5);
const [compiler,producer,checker]=process.argv.slice(2).map(path=>realpathSync(path));
const inputs=[
 'define class C as pub let int value = 21; end pub fnc main(): int { val x = new C(); val a = borrow! x; return a.value + a.value; }',
 'define class C as pub let int value = 21; end fnc id<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; } pub fnc main(): int { val x = new C(); val a = id(x); return a.value + a.value; }'
];
const sha=b=>createHash('sha256').update(b).digest('hex');
function run(exe,args,input){
 const p=spawnSync(exe,args,{input,encoding:'utf8',timeout:30000});
 assert.ok(!p.error&&!p.signal,'infrastructure failure: '+p.error);
 return p;
}
for(const source of inputs){
 const dir=mkdtempSync(join(tmpdir(),'atto-loan-composite-'));
 try{
  const input=join(dir,'main.atto'),output=join(dir,'main.wasm');
  writeFileSync(input,source);
  const compiled=run(compiler,[input,'-o',output]);assert.equal(compiled.status,0,compiled.stderr);
  const bytes=readFileSync(output),mod=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(mod),[]);
  const guest=new WebAssembly.Instance(mod,{});assert.equal(guest.exports.main(),42n);
  assert.equal(guest.exports.panic_code.value,0);
  const p=run(producer,[input]);assert.equal(p.status,0,p.stderr);
  const wire=p.stdout;
  assert.equal(run(producer,[input]).stdout,wire);
  const ok=run(checker,['-'],wire);assert.equal(ok.status,0,ok.stderr);
  assert.equal(ok.stdout.trim(),'SSA_DIAGNOSTIC_OK main 5 1');
  assert.ok(wire.endsWith('END\n'));
  const missing=run(checker,['-'],wire.slice(0,-4));
  assert.equal(missing.status,1);assert.match(missing.stderr,/E_WIRE_MISSING_END/);
  // Move the real compiler's loan end before its two typed reads, preserving
  // point IDs and edge inventory. Reject for missing live loan, not syntax.
  const lines=wire.trimEnd().split('\n');
  const use=lines.findIndex(s=>s.startsWith('P|3|V|'));
  const end=lines.findIndex(s=>s.startsWith('P|4|E|'));
  assert.ok(use>=0&&end>=0);
  const a=lines[use].split('|'),b=lines[end].split('|');
  assert.equal(a.length,12);assert.equal(b.length,12);
  const first=b.slice(),second=a.slice();first[1]='3';first[7]='4';second[1]='4';second[7]='5';
  lines[use]=first.join('|');lines[end]=second.join('|');
  const early=run(checker,['-'],lines.join('\n')+'\n');
  assert.equal(early.status,1);assert.match(early.stderr,/E_WIRE_BORROWED_LOAD_HAS_NO_LIVE_LOAN/);
  console.log(JSON.stringify({source_sha256:sha(source),artifact_sha256:sha(bytes),wire_sha256:sha(wire),guest:42,diagnostic:ok.stdout.trim(),negative_controls:2}));
 }finally{rmSync(dir,{recursive:true,force:true})}
}
console.log('SHARED_CLASS_COMPOSITE_PASS guests=2 manifests=2 denied=4');
