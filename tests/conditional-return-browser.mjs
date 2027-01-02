// A real double-Wasm test: Rust compiler compiled to wasm32, then it
// emits genuine guest Wasm which Node validates and executes. NO JS parser,
// evaluator, transpiler, substitute compiler, or synthetic guest.
import test from 'node:test';
import {selectorCases} from './fixtures/conditional-return-selector-corpus.mjs';
import assert from 'node:assert/strict';
import { readFile, mkdtemp, rm } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const compilerPath = process.env.ATTO_RUST_WASM_COMPILER ??
  fileURLToPath(new URL('../target/wasm32-unknown-unknown/release/atto_compiler.wasm', import.meta.url));
const nativeCli = process.env.ATTO_RUST_NATIVE_CLI ??
  fileURLToPath(new URL('../target/release/attoc', import.meta.url));
const sourceHead = execFileSync('git', ['rev-parse', 'HEAD'], {cwd: root, encoding: 'utf8'}).trim();
const expected = process.env.EXPECTED_SOURCE_SHA;
if (expected) {
  assert.match(expected, /^[0-9a-f]{40}$/);
  assert.equal(sourceHead, expected, 'exact head must match the tested source');
}
const compilerBytes = await readFile(compilerPath);
assert.ok(compilerBytes.length > 1000, 'genuine compiled Rust-to-Wasm tool is required');
assert.equal(WebAssembly.validate(compilerBytes), true, 'Rust compiler itself must be valid Wasm');
const compilerModule = new WebAssembly.Module(compilerBytes);
assert.deepEqual(WebAssembly.Module.imports(compilerModule), [],
  'browser compiler may not require ambient host imports');
const compiler = new WebAssembly.Instance(compilerModule, {});
const api = compiler.exports;
assert.ok(api.memory instanceof WebAssembly.Memory);
for (const fn of ['abi_version','input_capacity','input_ptr','compile','result_ptr',
 'result_length','error_ptr','error_line_number','error_column_number']) {
  assert.equal(typeof api[fn], 'function', 'missing browser compiler ABI: ' + fn);
}
assert.equal(api.abi_version(), 2);
const capacity = api.input_capacity();
assert.ok(Number.isInteger(capacity) && capacity > 0 && capacity <= 65536);
const decoder = new TextDecoder('utf-8', {fatal: true});
const encoder = new TextEncoder();
const hash = bytes => createHash('sha256').update(bytes).digest('hex');

function checkedSlice(ptr, length, limit) {
  const mem = api.memory.buffer;
  if (!Number.isSafeInteger(ptr) || !Number.isSafeInteger(length) ||
      ptr < 0 || length < 0 || length > limit ||
      ptr > mem.byteLength || length > mem.byteLength - ptr) {
    throw new Error('Rust compiler ABI memory bounds violation');
  }
  return new Uint8Array(mem, ptr, length);
}

function compileViaBrowserAbi(source) {
  const encoded = encoder.encode(source);
  assert.ok(encoded.length <= capacity);
  checkedSlice(api.input_ptr(), encoded.length, capacity).set(encoded);
  const status = api.compile(encoded.length);
  assert.ok(status === 0 || status === 1, 'unknown Rust compiler status ' + status);
  if (status !== 0) {
    assert.equal(api.result_length(), 0, 'failed compilation published stale Wasm');
    const ptr = api.error_ptr();
    const messageBytes = checkedSlice(ptr, 512, 512);
    const terminator = messageBytes.indexOf(0);
    assert.ok(terminator > 0, 'missing NUL-terminated compiler diagnostic');
    const message = decoder.decode(messageBytes.subarray(0, terminator));
    assert.match(message, /E_[A-Z0-9_]+/);
    assert.ok(api.error_line_number() > 0);
    assert.ok(api.error_column_number() > 0);
    return {ok:false,message};
  }
  const length = api.result_length();
  assert.ok(length >= 8 && length <= 1024 * 1024, 'guest Wasm output budget');
  const bytes = checkedSlice(api.result_ptr(), length, 1024 * 1024).slice();
  assert.equal(WebAssembly.validate(bytes), true, 'compiler emitted malformed Wasm');
  return {ok:true,bytes};
}


const {writeFile, stat} = await import('node:fs/promises');
function executeGuest(bytes, expected, trace, label) {
  const module = new WebAssembly.Module(bytes);
  let output = '';
  const handlers = {print_i64: n => { output += String(n); },
    print_bool: n => { output += n ? 'true' : 'false'; },
    print_newline: () => { output += '\n'; }};
  const imports = {atto:{}};
  for (const item of WebAssembly.Module.imports(module)) {
    assert.equal(item.module, 'atto', label);
    assert.equal(item.kind, 'function', label);
    assert.ok(Object.hasOwn(handlers, item.name), label + ': unexpected import ' + item.name);
    imports.atto[item.name] = handlers[item.name];
  }
  const guest = new WebAssembly.Instance(module, imports);
  assert.equal(guest.exports.main(), BigInt(expected), label);
  assert.equal(output, trace, label + ': exact stdout');
  if (guest.exports.panic_code) assert.equal(guest.exports.panic_code.value, 0, label);
}
const main = body => 'pub fnc main(): int { ' + body + ' }';
const positives = [
  ['dead-divisor', main('val int d = 0; ^? false ? Integer.div_trunc(1, d) : 42; return 7;'), 42, ''],
  ['short-default', main('^? 0; ^? -42; return 1;'), -42, ''],
  ['long-default', main('return? 0; return? 42; return 1;'), 42, ''],
  ['short-explicit-zero', main('^?=0 42; ^?=0 0; return 1;'), 0, ''],
  ['long-explicit-list', main('return?=[1,42] 7; return?=[1,42] 42; return 1;'), 42, ''],
  ['minimum-i64', main('^?=[-9223372036854775808,42] -9223372036854775808; return 1;'), '-9223372036854775808', ''],
  ['bool-fallthrough','fnc choose(bool b): bool { ^? b; return true; } '+main('if choose(false) then return 42; fi return 1;'),42,''],
  ['bool-explicit','fnc choose(bool b): bool { return?=false b; return true; } '+main('if choose(false) then return 1; fi return 42;'),42,''],
  ['option-zero','fnc get(): Option<int> { return Some(0); } '+main('^? get(); return 42;'),0,''],
  ['option-none','fnc get(): Option<int> { return None; } '+main('return? get(); return 42;'),42,''],
  ['result-zero','fnc get(): Result<int,string> { return Ok(0); } '+main('return? get(); return 42;'),0,''],
  ['result-err','fnc get(): Result<int,string> { return Err("no"); } '+main('^? get(); return 42;'),42,''],
  ['once','fnc attempt(int n): int { stdio.println(n); return n; } '+main('^?=[1,42] attempt(7); return?=[1,42] attempt(42); ^? attempt(9); return 1;'),42,'7\n42\n'],
  ['lazy-ternary','fnc attempt(int n): int { stdio.println(n); return n; } '+main('^? attempt(false ? 99 : 0); return? attempt(true ? 42 : 98); return 1;'),42,'0\n42\n'],
  ['gallery',await readFile(new URL('./fixtures/conditional-return-playground.atto',import.meta.url),'utf8'),42,'42\n0\n42\n-1\n0\n0\ntrue\n']
];
const negatives = ['^? true; return 42;', '^? 0;', '^? "yes"; return 42;', '^?=[] 42; return 1;',
  'return?=[true] 42; return 1;', '^?=[42,42] 42; return 1;', '^?=[42,] 42; return 1;',
  '^ ? 42; return 1;', 'return ? 42; return 1;', 'return? =42 42; return 1;',
  'val x = ^? 42; return x;', '^?; return 42;'];
const canonicalRaw=await readFile(new URL('./fixtures/conditional-return-boundaries-v1.json',import.meta.url));
const canonicalBlob=createHash('sha1').update(Buffer.from('blob '+canonicalRaw.length+'\0','ascii')).update(canonicalRaw).digest('hex');
assert.equal(canonicalBlob,'9ddd5f69103409c0155b7fdaf0276c7c3eda0b08');
const canonical=JSON.parse(canonicalRaw.toString('utf8'));
assert.equal(canonical.schemaVersion,1);
assert.equal(canonical.feature,'conditional-return-v1-boundaries');
assert.equal(canonical.cases.length,20);
assert.equal(new Set(canonical.cases.map(x=>x.id)).size,20);
const canonicalPositive=canonical.cases.filter(x=>x.expect==='accept');
const canonicalNegative=canonical.cases.filter(x=>x.expect==='reject');
assert.equal(canonicalPositive.length,10);
assert.equal(canonicalNegative.length,10);
for(const item of canonicalPositive) positives.push(['canonical-'+item.id,item.source,item.expectedReturn,'']);
const shared=selectorCases();
assert.equal(shared.length,318);
assert.equal(new Set(shared.map(c=>c.id)).size,318);
assert.equal(shared.filter(c=>c.expect==='accept').length,314);
assert.equal(shared.filter(c=>c.expect==='reject').length,4);
const sharedRaw=await readFile(new URL('./fixtures/conditional-return-selector-corpus.mjs',import.meta.url));
assert.equal(createHash('sha1').update(Buffer.from('blob '+sharedRaw.length+'\0','ascii')).update(sharedRaw).digest('hex'),'f65c58970c2e23335c03660e8fe96a0bf2b94b58');
const includeShared=process.env.ATTO_SHARED_SELECTOR_CORPUS==='1';
const rejectSources=negatives.map((body,i)=>({id:'reject-'+i,source:main(body)})).concat(canonicalNegative.map(c=>({id:'canonical-reject-'+c.id,source:c.source})));
if(includeShared) {
  for(const c of shared.filter(c=>c.expect==='accept')) positives.push(['shared-'+c.id,c.source,c.expectedReturn,'']);
  for(const c of shared.filter(c=>c.expect==='reject')) rejectSources.push({id:'shared-reject-'+c.id,source:c.source});
}
assert.equal(positives.length,includeShared?339:25);
assert.equal(rejectSources.length,includeShared?26:22);
test('conditional return native and browser compiler differential (non-release)', async t => {
  console.log('source_head='+sourceHead+' compiler_wasm_sha256='+hash(compilerBytes)+' compiler_bytes='+compilerBytes.length);
  const scratch=await mkdtemp(join(tmpdir(),'atto-conditional-return-'));
  try {
    for (const [id,source,value,trace] of positives) await t.test(id,async()=>{
      const input=join(scratch,id+'.atto'),output=join(scratch,id+'.wasm');
      await writeFile(input,source);
      const browser=compileViaBrowserAbi(source);
      assert.equal(browser.ok,true,browser.message);
      executeGuest(browser.bytes,value,trace,id+' browser');
      const repeat=compileViaBrowserAbi(source);
      assert.equal(repeat.ok,true);
      assert.equal(hash(repeat.bytes),hash(browser.bytes),id+' deterministic');
      const native=spawnSync(nativeCli,[input,'-o',output],{encoding:'utf8',timeout:30000});
      assert.ifError(native.error);
      assert.equal(native.status,0,native.stderr);
      const bytes=await readFile(output);
      executeGuest(bytes,value,trace,id+' native');
      assert.equal(hash(bytes),hash(browser.bytes),id+' byte parity');
    });
    for (const {id,source} of rejectSources) await t.test(id,async()=>{
      const input=join(scratch,id+'.atto'),output=join(scratch,id+'.wasm');
      await writeFile(input,source);
      assert.equal(compileViaBrowserAbi(source).ok,false,source);
      const native=spawnSync(nativeCli,[input,'-o',output],{encoding:'utf8',timeout:30000});
      assert.ifError(native.error);
      assert.ok(Number.isInteger(native.status)&&native.status!==0,source);
      assert.match(native.stderr,/E_[A-Z0-9_]+/,id+' requires a compiler diagnostic');
      await assert.rejects(stat(output),{code:'ENOENT'});
      const recovered=compileViaBrowserAbi(main('return? 42; return 1;'));
      assert.equal(recovered.ok,true,recovered.message);
      executeGuest(recovered.bytes,42,'','recovery');
    });
  } finally { await rm(scratch,{recursive:true,force:true}); }
});

test('a taken arm that divides by zero stops the guest', () => {
  const result = compileViaBrowserAbi(main('val int d = 0; ^? true ? Integer.div_trunc(1, d) : 42; return 7;'));
  assert.ok(result.ok, result.message);
  const guest = new WebAssembly.Instance(new WebAssembly.Module(result.bytes)).exports;
  assert.throws(() => guest.main(), WebAssembly.RuntimeError);
  assert.equal(guest.panic_code.value, 2);
});

test('Chapter 27 browser compiler emits lazy pure value chains', async () => {
  const data = JSON.parse(await readFile(new URL('./fixtures/pure-conditionals-scalar-v1.json', import.meta.url), 'utf8'));
  let results = 0;
  for (const {id, source, expected} of data.cases) {
    for (const [i, x] of data.inputs.entries()) {
      const result = compileViaBrowserAbi(source.replace('pub fnc main(', 'fnc probe(') +
        ' pub fnc main(): int { return probe(' + x + '); }');
      assert.ok(result.ok, id + ': ' + result.message);
      const module = new WebAssembly.Module(result.bytes);
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      const guest = new WebAssembly.Instance(module).exports;
      if (expected[i] === 'checked_overflow') {
        assert.throws(() => guest.main(), WebAssembly.RuntimeError);
        assert.equal(guest.panic_code.value, 1);
      } else {
        assert.equal(guest.main(), BigInt(expected[i]), id);
      }
      results++;
    }
  }
  assert.equal(results, 396);
  const output = 'fnc output(int x):int{stdio.println(x);return x;} ';
  const via = 'fnc via(int x):int{return output(x);} ';
  for (const value of ['if true then 42 else via(1) fi', 'false ? via(2) : 42',
      'if true then 42 elif via(3) eq 0 then 0 else 2 fi']) {
    const result = compileViaBrowserAbi(output + via + main('return ' + value + ';'));
    assert.equal(result.ok, false);
    assert.match(result.message, /E_IF_EFFECT/);
  }
  const ok = compileViaBrowserAbi('pure fnc double(int x):int{return x*2;} ' +
    main('return if true then double(21) else 0 fi;'));
  assert.ok(ok.ok, ok.message);
  executeGuest(ok.bytes, 42, '', 'pure helper');
});
