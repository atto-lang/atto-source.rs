// Real native attoc source-to-Wasm replay, NOT persistent-session cache evidence.
// Run from repository root: ATTOC=target/release/attoc node tests/migration_import_replay.mjs
import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,lstatSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';
const compiler=resolve(process.env.ATTOC||'target/release/attoc');
const entry='import const shared_value from "./config.atto"; pub fnc main(): int { return shared_value + 2; }\n';
const root=mkdtempSync(join(tmpdir(),'atto-import-replay-'));
const provider=(value,pub=true)=>`define ${pub?'pub ':''}const int shared_value = ${value};\n`;
const revisions=[
  {name:'initial',source:provider(40),expected:42},
  {name:'leaf-edit',source:provider(41),expected:43},
  {name:'no-op',source:provider(41),expected:43},
  {name:'private-provider',source:provider(41,false),diagnostic:'E_PRIVATE'},
  {name:'restore-public',source:provider(7),expected:9},
];
function build(dir, revision) {
  writeFileSync(join(dir,'entry.atto'),entry);
  writeFileSync(join(dir,'config.atto'),revision.source);
  const artifact=join(dir,'out.wasm');
  rmSync(artifact,{force:true});
  const r=spawnSync(compiler,['entry.atto','-o',artifact],{
    cwd:dir,encoding:'utf8',timeout:30000,maxBuffer:4*1024*1024});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  assert.equal(readFileSync(join(dir,'entry.atto'),'utf8'),entry);
  assert.equal(readFileSync(join(dir,'config.atto'),'utf8'),revision.source);
  if(revision.diagnostic) {
    assert.equal(r.status,1,r.stderr);
    assert.match(r.stderr,new RegExp('(?:^|[^A-Za-z0-9_])'+revision.diagnostic+'(?:$|[^A-Za-z0-9_])'));
    assert.throws(()=>lstatSync(artifact),{code:'ENOENT'});
    return {diagnostic:revision.diagnostic};
  }
  assert.equal(r.status,0,r.stderr);
  const stat=lstatSync(artifact);
  assert.ok(stat.isFile()&&stat.size<=4*1024*1024,'bounded regular Wasm artifact');
  const bytes=readFileSync(artifact);
  const module=new WebAssembly.Module(bytes);
  assert.deepEqual(WebAssembly.Module.imports(module),[]);
  const guest=new WebAssembly.Instance(module,{}).exports;
  assert.equal(guest.main(),BigInt(revision.expected));
  assert.equal(guest.panic_code.value,0);
  return {value:revision.expected,bytes};
}
try {
  for (const revision of revisions) {
    const clean=mkdtempSync(join(tmpdir(),'atto-import-clean-'));
    try {
      assert.deepEqual(build(root,revision),build(clean,revision),revision.name);
    } finally {rmSync(clean,{recursive:true,force:true});}
  }
  console.log('PASS: five reused-workspace vs clean-process comparisons; no persistent cache claim');
} finally {rmSync(root,{recursive:true,force:true});}
