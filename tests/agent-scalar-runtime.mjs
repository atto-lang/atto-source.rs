// Actual closed scalar Wasm execution, with independent expected outcomes.
// Explicit local operator invocation only. No MCP subprocess or edit authority.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, readFile, writeFile, rm, stat } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';

const hash = b => createHash('sha256').update(b).digest('hex');
const canonical = v => v === null || typeof v !== 'object' ? JSON.stringify(v)
  : Array.isArray(v) ? '[' + v.map(canonical).join(',') + ']'
  : '{' + Object.keys(v).sort().map(k => JSON.stringify(k)+':'+canonical(v[k])).join(',') + '}';
const hex = (v,n) => typeof v === 'string' && v.length === n && /^[0-9a-f]+$/.test(v) && /[1-9a-f]/.test(v);
const returned = value => ({kind:'returned', value:String(value)});
const panic = code => ({kind:'panic', code});
const MAX_SOURCE=65536, MAX_GUEST=1048576, MAX_BINARY=128*1024*1024;
async function bounded(path, cap) {
  const info=await stat(path);
  assert.ok(info.isFile() && info.size<=cap,'bounded regular file required');
  const bytes=await readFile(path);
  assert.ok(bytes.length<=cap,'file exceeds budget');
  return bytes;
}
function validateOutcome(v) {
  assert.ok(v && typeof v==='object' && !Array.isArray(v));
  if(v.kind==='returned') {
    assert.deepEqual(Object.keys(v).sort(),['kind','value']);
    assert.ok(typeof v.value==='string' && /^-?(0|[1-9][0-9]{0,18})$/.test(v.value));
    const n=BigInt(v.value);
    assert.ok(n>=-(1n<<63n)&&n<(1n<<63n)&&String(n)===v.value);
  } else {
    assert.deepEqual(Object.keys(v).sort(),['code','kind']);
    assert.equal(v.kind,'panic');assert.ok(Number.isInteger(v.code)&&v.code>0&&v.code<=2147483647);
  }
}

function runGuest(bytes) {
  return new Promise((resolve,reject)=>{
    const worker=new Worker(new URL(import.meta.url),{workerData:bytes,
      resourceLimits:{maxOldGenerationSizeMb:64,maxYoungGenerationSizeMb:16}});
    let done=false;
    const finish=(error,value)=>{
      if(done)return;done=true;clearTimeout(timer);
      worker.terminate().catch(()=>{});
      error?reject(error):resolve(value);
    };
    const timer=setTimeout(()=>finish(new Error('guest timeout; no observation')),3000);
    worker.once('message',m=>m?.error?finish(new Error(m.error)):finish(null,m));
    worker.once('error',e=>finish(e));
    worker.once('exit',()=>finish(new Error('guest exited without observation')));
  });
}

async function pair(compiler, compilerSha, revision, id, before, after, expectedBefore, expectedAfter) {
  assert.ok(hex(compilerSha,64)&&hex(revision,40));
  assert.match(id,/^[a-z][a-z0-9-]{0,63}$/);
  validateOutcome(expectedBefore);validateOutcome(expectedAfter);
  assert.ok(Buffer.byteLength(before)<=MAX_SOURCE && Buffer.byteLength(after)<=MAX_SOURCE && before!==after);
  const binary=await bounded(compiler,MAX_BINARY);assert.equal(hash(binary),compilerSha);
  const root=await mkdtemp(join(tmpdir(),'atto-scalar-runtime-'));
  try {
    // Private byte-verified copy, no shell. Only a trusted local native compiler.
    const exe=join(root,'attoc'), a=join(root,'before.atto'), b=join(root,'after.atto');
    await writeFile(exe,binary,{mode:0o500,flag:'wx'});
    await writeFile(a,before,{mode:0o400,flag:'wx'});
    await writeFile(b,after,{mode:0o400,flag:'wx'});
    const run=args=>{
      const p=spawnSync(exe,args,{cwd:root,env:{LC_ALL:'C',TZ:'UTC'},encoding:'utf8',
        timeout:30000,maxBuffer:128*1024,stdio:['ignore','pipe','pipe']});
      assert.ifError(p.error);assert.equal(p.signal,null);return p;
    };
    const unit='src/main.atto';
    const cmp=run(['--scalar-rewrite-compare-v1',a,b,unit,revision]);
    assert.ok(cmp.status===0||cmp.status===1,cmp.stderr);
    const receipt=JSON.parse(cmp.stdout);
    assert.equal(receipt.schema,'atto-scalar-rewrite-comparison-v1');
    assert.equal(receipt.mode,'closed-browser-posix-v1');
    assert.equal(receipt.unit,unit);assert.equal(receipt.compiler,'atto-source.rs');
    assert.equal(receipt.compiler_git_sha,revision);assert.equal(receipt.backend,'wasm');
    assert.equal(receipt.target,'wasm32-browser');
    assert.equal(receipt.before_source_sha256,hash(Buffer.from(before)));
    assert.equal(receipt.after_source_sha256,hash(Buffer.from(after)));
    assert.equal(receipt.compliance,'NOT_VERIFIED');
    for(const k of ['can_apply_fixes','can_skip_tests','merge_eligible'])assert.equal(receipt[k],false);
    for(const k of ['before_cfg_sha256','after_cfg_sha256','before_guest_sha256','after_guest_sha256'])assert.ok(hex(receipt[k],64));
    assert.equal(receipt.cfg_equal,receipt.before_cfg_sha256===receipt.after_cfg_sha256);
    assert.equal(receipt.guest_equal,receipt.before_guest_sha256===receipt.after_guest_sha256);
    assert.equal(receipt.state,receipt.cfg_equal&&receipt.guest_equal?'IDENTICAL_PROJECTION_AND_GUEST':'DIFFERENT_PROJECTION_OR_GUEST');
    assert.equal(cmp.status,receipt.cfg_equal&&receipt.guest_equal?0:1);
    const observations=[];
    for(const [side,src,want] of [['before',a,expectedBefore],['after',b,expectedAfter]]) {
      const output=join(root,side+'.wasm');
      const p=run(['--target-os=posix',src,'-o',output]);
      assert.equal(p.status,0,p.stderr);
      const guest=await bounded(output,MAX_GUEST);
      assert.equal(hash(guest),receipt[side+'_guest_sha256'],'executed guest must match comparison artifact');
      const actual=await runGuest(guest);
      validateOutcome(actual);assert.deepEqual(actual,want,'independent expected outcome mismatch');
      observations.push({source_sha256:receipt[side+'_source_sha256'],guest_sha256:hash(guest),expected:want,observed:actual});
    }
    assert.equal(hash(await bounded(exe,MAX_BINARY)),compilerSha);
    assert.equal((await bounded(a,MAX_SOURCE)).toString('utf8'),before);
    assert.equal((await bounded(b,MAX_SOURCE)).toString('utf8'),after);
    return {schema:'atto-scalar-runtime-observation-v1',case_id:id,compiler_sha256:compilerSha,
      runtime:{engine:'node-wasm',node:process.versions.node,v8:process.versions.v8,timeout_ms:3000},
      comparison_sha256:hash(canonical(receipt)),before:observations[0],after:observations[1],
      same_observed_outcome:canonical(observations[0].observed)===canonical(observations[1].observed),
      compliance:'NOT_VERIFIED',portable_attestation:false,can_apply_fixes:false,can_skip_tests:false,merge_eligible:false};
  } finally {await rm(root,{recursive:true,force:true});}
}

async function main() {
  const [compilerPath,revision,expectedBinary]=process.argv.slice(2);
  assert.ok(compilerPath && hex(revision,40) && hex(expectedBinary,64),'usage: node tests/agent-scalar-runtime.mjs ATTOC GIT_SHA BINARY_SHA256');
  const compiler=resolve(compilerPath);
  const base='fnc main():int{return 42;}';
  const full='fnc main():int{return 4294967297;}';
  const add='fnc add(int a): int { return a + 1; }\n';
  const cases=[
    ['format-only',base,'// formatting\nfnc main(): int { return 42; }\n',returned(42),returned(42)],
    ['different-return',base,'fnc main():int{return 43;}',returned(42),returned(43)],
    ['different-expression',base,'fnc main():int{return 40+2;}',returned(42),returned(42)],
    ['full-width',full,'fnc main():int{return 1;}',returned(4294967297n),returned(1)],
    ['checked-overflow',add+'fnc main():int{return add(9223372036854775807);}',add+'fnc main():int{return add(41);}',panic(1),returned(42)],
    ['call-and-branch','fnc f(int n):int{if n>0{return n+1;}else{return 7;}}\nfnc main():int{return f(41);}',
      'fnc f(int n):int{if n>0{return n+1;}else{return 7;}}\nfnc main():int{return f(0);}',returned(42),returned(7)],
  ];
  for(const c of cases) console.log(canonical(await pair(compiler,expectedBinary,revision,...c)));
  await assert.rejects(pair(compiler,'1'.repeat(64),revision,...cases[0]),/Expected values|strictly equal/);
  await assert.rejects(pair(compiler,expectedBinary,revision,'wrong-oracle',base,'fnc main():int{return 43;}',returned(42),returned(42)),/independent expected outcome mismatch/);
  console.log('SCALAR_RUNTIME_WITNESSES|6 pairs|12 actual guest executions|wrong binary and wrong oracle rejected');
}

if(isMainThread) await main();
else {
  try {
    const module=new WebAssembly.Module(workerData);
    assert.deepEqual(WebAssembly.Module.imports(module),[],'closed guest must have no host imports');
    const instance=new WebAssembly.Instance(module,{});
    assert.equal(typeof instance.exports.main,'function');
    assert.ok(instance.exports.panic_code instanceof WebAssembly.Global);
    assert.equal(instance.exports.panic_code.value,0);
    let value;
    try {value=instance.exports.main();}
    catch(e) {
      assert.ok(e instanceof WebAssembly.RuntimeError);
      const code=instance.exports.panic_code.value;
      assert.ok(Number.isInteger(code)&&code>0,'unclassified trap is not expected panic');
      parentPort.postMessage(panic(code));
    }
    if(value!==undefined) {
      assert.equal(typeof value,'bigint');assert.equal(instance.exports.panic_code.value,0);
      parentPort.postMessage(returned(value));
    }
  } catch(e) {parentPort.postMessage({error:String(e)});}
}
