// Actual compiler guest envelope. No claim about Wasm engine host allocation.
import assert from 'node:assert/strict';
import { checkReachable, selfTest, testValidatedModules } from './cleanup-reachable-wasm-check.mjs';
import { spawnSync } from 'node:child_process';
import { mkdtemp, readFile, writeFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const dir = await mkdtemp(join(tmpdir(), 'atto-cleanup-envelope-'));
const compiler = process.env.ATTOC ?? 'target/debug/attoc';
async function build(name, source) {
  const input = join(dir, name + '.atto'), output = join(dir, name + '.wasm');
  await writeFile(input, source);
  const r = spawnSync(compiler, [input, '-o', output], {encoding:'utf8', timeout:30000});
  assert.equal(r.status, 0, r.stderr);
  const bytes = await readFile(output);
  assert(WebAssembly.validate(bytes), name);
  return new WebAssembly.Module(bytes);
}
function instantiate(mod) {
  const allowed = ['print_i64','print_newline'];
  for (const i of WebAssembly.Module.imports(mod)) {
    assert.equal(i.module, 'atto');
    assert.equal(i.kind, 'function');
    assert(allowed.includes(i.name), 'unexpected import ' + i.name);
  }
  assert(!WebAssembly.Module.exports(mod).some(e => e.kind === 'table'));
  let trace = '';
  const instance = new WebAssembly.Instance(mod, {atto:{
    print_i64: v => {trace += String(v);},
    print_newline: () => {trace += '\n';},
  }});
  return {instance, run(expected, expectedTrace) {
    trace = '';
    assert.equal(instance.exports.main(), expected);
    assert.equal(instance.exports.panic_code.value, 0);
    assert.equal(trace, expectedTrace);
  }};
}
try {
  assert.equal(selfTest().rejected, 10);
  assert.deepEqual(testValidatedModules(), {validPositive:1,validNegative:5});
  const scalar = await build('scalar', `
    fnc leaf(int seed): int {
      defer (|int value| -> _ -> { stdio.println(value); })(seed);
      return seed;
    }
    fnc middle(int seed): int {
      defer (|int value| -> _ -> { stdio.println(value); })(seed);
      return leaf(20) + seed;
    }
    pub fnc main(): int {
      defer (|int value| -> _ -> { stdio.println(value); })(42);
      return middle(22);
    }`);
  const a = instantiate(scalar);
  // No memory import or export; instantiate plus artifact section gate below
  // also rules out an unexported defined linear memory.
  assert.equal(a.instance.exports.memory, undefined);
  const scalarBytes = await readFile(join(dir, 'scalar.wasm'));
  const scalarProof=checkReachable(scalarBytes, WebAssembly.Module.imports(scalar).length);
  assert(scalarProof.functions>0 && scalarProof.locals>0);
  let i=8;
  while(i<scalarBytes.length) {
    const id=scalarBytes[i++]; let size=0, shift=0, b;
    do { assert(i<scalarBytes.length && shift<=28); b=scalarBytes[i++]; size+=(b&127)*2**shift; shift+=7; } while(b&128);
    assert(size<=scalarBytes.length-i); assert(![4,5,9,11,12].includes(id), 'unexpected memory/table section '+id); i+=size;
  }
  for(let j=0;j<128;j++) a.run(42n,'20\n22\n42\n');
  const recover = await build('recover', `
    fnc inner(int seed): int {
      recover (|int value| -> |err, cursor| -> { stdio.println(value); return value; })(seed);
      defer (|int value| -> _ -> { stdio.println(value); })(seed);
      raise Error("inner");
    }
    pub fnc main(): int {
      recover (|int value| -> |err, cursor| -> { stdio.println(value); return value; })(42);
      defer (|int value| -> _ -> { stdio.println(value); })(31);
      const value = inner(11);
      stdio.println(value);
      raise Error("outer");
    }`);
  const recoverBytes=await readFile(join(dir,'recover.wasm'));
  // Each raise builds one immutable 16-byte Error record, so stores are
  // reachable here. The exact byte count below proves nothing else allocates.
  assert.throws(()=>checkReachable(recoverBytes, WebAssembly.Module.imports(recover).length), /opcode 0x37/);
  const r = instantiate(recover), mem = r.instance.exports.memory;
  assert(mem instanceof WebAssembly.Memory);
  const heapBytes=mem.buffer.byteLength;
  const before = Buffer.from(new Uint8Array(mem.buffer));
  const RECORD=16, RAISES=2;
  const records=[];
  for(let j=0;j<128;j++) {
    const prior=Buffer.from(new Uint8Array(mem.buffer));
    r.run(42n,'11\n11\n11\n31\n42\n');
    const now=Buffer.from(new Uint8Array(mem.buffer));
    for(let at=0;at<now.length;at+=RECORD)
      if(!now.subarray(at,at+RECORD).equals(prior.subarray(at,at+RECORD))) records.push(at);
    assert.equal(records.length,(j+1)*RAISES,'one Error record per raise and no other write');
  }
  assert.equal(mem.buffer.byteLength, heapBytes, 'recovery must not grow memory');
  // Consecutive records: no cleanup or capture storage between them.
  records.forEach((at,k)=>assert.equal(at,records[0]+k*RECORD));
  assert.deepEqual(Buffer.from(new Uint8Array(mem.buffer)).subarray(0,records[0]), before.subarray(0,records[0]));
  // Positive allocation control compiled through the same CLI.
  const control = await build('heap-control', `
    define class Counter as
      mut int n = 0;
      constructor(int value) { self.n = value; }
      pub next(): int { return self.n + 1; }
    end
    pub fnc main(): int {
      val c = new Counter(40);
      return c.next() + 1;
    }`);
  const controlBytes=await readFile(join(dir,'heap-control.wasm'));
  assert.throws(()=>checkReachable(controlBytes,WebAssembly.Module.imports(control).length), /forbidden or unsupported reachable opcode/);
  const h=instantiate(control), hm=h.instance.exports.memory;
  assert(hm instanceof WebAssembly.Memory);
  const initial=Buffer.from(new Uint8Array(hm.buffer));
  h.run(42n,'');
  assert.notDeepEqual(Buffer.from(new Uint8Array(hm.buffer)),initial,'allocation control must modify guest memory');
  console.log('CLEANUP_WASM_REACHABLE_PROOF '+JSON.stringify({scalarProof,recoveryRecords:records.length,scannerNegativeControls:10,validWasmNegativeControls:5}));
  console.log('CLEANUP_WASM_ENVELOPE_PASS scalar_calls=128 recovery_calls=128 allocation_control=1');
} finally { await rm(dir,{recursive:true,force:true}); }
