import assert from 'node:assert/strict';
import {spawnSync} from 'node:child_process';
import {mkdtempSync,readFileSync,writeFileSync,existsSync,rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const [compiler,host]=process.argv.slice(2);
const src=readFileSync('tests/fixtures/actor-mail/relay.atto','utf8');
const dir=mkdtempSync(join(tmpdir(),'atto-relay-'));
function exec(cmd,args){
  const r=spawnSync(cmd,args,{encoding:'utf8',timeout:60000});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  return r;
}
let counter=0;
function compile(program,code){
  const input=join(dir,++counter+'.atto');
  const output=input+'.wasm';
  writeFileSync(input,program);
  const r=exec(compiler,[input,'-o',output]);
  if(code){
    assert.notEqual(r.status,0);
    assert.match(r.stderr,new RegExp('\\b'+code+'\\b'));
    assert.ok(!existsSync(output));
    return;
  }
  assert.equal(r.status,0,r.stderr);
  assert.ok(WebAssembly.validate(readFileSync(output)));
  return output;
}
try {
  const wasm=compile(src);
  const run=exec(host,['tests/actor-relay/guest.mjs',wasm]);
  assert.equal(run.status,0,run.stderr);
  assert.match(run.stdout,/verified 104857600 host bytes/);
  console.log(run.stdout.trim());
  for(const length of [1,4097,0,-1,104857601]){
    const image=compile(src.replace('104857600',String(length)));
    const outcome=exec(host,['tests/actor-relay/guest.mjs',image]);
    assert.equal(outcome.status,0,outcome.stderr);
    const expected=length>0 && length<=104857600 ? 'verified '+length+' host bytes' : 'denied before payload allocation';
    assert.ok(outcome.stdout.includes(expected),outcome.stdout);
  }
  for (const [before,after,code] of [
    ['sends Parcel','sends never','E_ACTOR_SEND_CONTRACT'],
    ['sends Parcel','sends int','E_ACTOR_SEND_CONTRACT'],
    ['sends Parcel','','E_ACTOR_SEND_CONTRACT'],
    ['xorBuffer(165)','xorBuffer(true)','E_TYPE'],
    ['forwardBuffer()','forwardBuffer(1)','E_ARITY'],
    ['move! parcel','parcel','E_OWNERSHIP'],
    ['return 1;', 'return parcel.length;', 'E_MOVED'],
    ['return 0;', 'return parcel.length;', 'E_MOVED'],
  ]) {
    assert.ok(src.includes(before));
    compile(src.replace(before,after),code);
  }
  // Force actual guest traps. A missing compiler or unrelated crash cannot pass.
  for(const [before,after,op] of [
    ['mail.forwardBuffer();','mail.forwardBuffer(); mail.forwardBuffer();','forward'],
    ['mail.bufferByte(0)','mail.bufferByte(mail.value.length)','byte'],
    ['mail.xorBuffer(165)','mail.xorBuffer(256)','xor'],
  ]){
    const bad=compile(src.replace(before,after));
    const denied=exec(host,['tests/actor-relay/guest.mjs',bad]);
    assert.notEqual(denied.status,0);
    assert.match(denied.stderr,new RegExp('RuntimeError: rejected '+op));
  }
  console.log('PASS: six allocation sizes, eight compiler denials and three rejected guest operations');
} finally {
  rmSync(dir,{recursive:true,force:true});
}
