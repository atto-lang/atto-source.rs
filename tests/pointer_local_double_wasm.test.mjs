// A real double-Wasm test: Rust compiler compiled to wasm32, then it
// emits genuine guest Wasm which Node validates and executes. NO JS parser,
// evaluator, transpiler, substitute compiler, or synthetic guest.
import test from 'node:test';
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


test('pointer qualification: exact native and browser compiler guests, negative and recovery', async () => {
  const scratch = await mkdtemp(join(tmpdir(), 'atto-pointer-real-'));
  const {stat} = await import('node:fs/promises');
  const cases = [
    ['pointer-local-rt-v1.atto', ''],
    ['pointer-local-mixed-bang-v1.atto', ''],
    ['pointer-local-post-release-stdio.atto', '42\n'],
    ['pointer-local-post-release-arithmetic.atto', '43\n80\n'],
    ['pointer-local-conditional-release-true.atto', '42\n'],
    ['pointer-local-conditional-release-false.atto', '42\n'],
    ['pointer-local-multiple.atto', '42\n'],
    ['pointer-local-multiple-conditional-true.atto', '42\n'],
    ['pointer-local-multiple-conditional-false.atto', '42\n'],
    ['pointer-local-interleaved.atto', '42\n'],
    ['pointer-local-nested-release.atto', '42\n'],
    ['pointer-local-intermediate-join.atto', '42\n'],
  ];
  function execute(bytes, expected, label) {
    const mod = new WebAssembly.Module(bytes);
    const imports = WebAssembly.Module.imports(mod).map(x => [x.module,x.name,x.kind]);
    assert.deepEqual(imports.sort(), expected ? [['atto','print_i64','function'],['atto','print_newline','function']] : [], label);
    let stdout = '';
    const guest = new WebAssembly.Instance(mod, {atto:{
      print_i64: n => { stdout += String(n); },
      print_newline: () => { stdout += '\n'; }
    }});
    assert.equal(guest.exports.main(),42n,label);
    assert.equal(stdout,expected,label);
    assert.equal(guest.exports.panic_code.value,0,label);
  }
  try {
    for (const [name, stdout] of cases) {
      const input = fileURLToPath(new URL('./fixtures/pass/' + name, import.meta.url));
      const source = await readFile(input,'utf8');
      const browser = compileViaBrowserAbi(source);
      assert.equal(browser.ok,true,name + ': ' + browser.message);
      const output = join(scratch,name+'.wasm');
      const native = spawnSync(nativeCli,[input,'-o',output],{encoding:'utf8',timeout:30000});
      assert.equal(native.status,0,name + ': ' + native.stderr);
      const bytes = await readFile(output);
      assert.deepEqual(bytes,Buffer.from(browser.bytes),name + ': native/browser byte parity');
      execute(bytes,stdout,name);
      execute(browser.bytes,stdout,name);
      console.log(name + ' guest_sha256=' + hash(bytes) + ' stdout=' + JSON.stringify(stdout) + ' exit=42');
    }
    const negatives = [
      ['pointer-local-post-release-handle-print.atto', /E_POINTER_AUTHORITY/],
      ['pointer-local-multiple-alias.atto', /E_POINTER_ALIAS/],
    ];
    for (const [name, diagnostic] of negatives) {
      const input = fileURLToPath(new URL('./fixtures/fail/' + name, import.meta.url));
      const source = await readFile(input,'utf8');
      const rejected = compileViaBrowserAbi(source);
      assert.equal(rejected.ok,false);
      assert.match(rejected.message,diagnostic);
      const output = join(scratch,name+'.wasm');
      const native = spawnSync(nativeCli,[input,'-o',output],{encoding:'utf8',timeout:30000});
      assert.equal(native.status,1,native.stderr);
      assert.match(native.stderr,diagnostic);
      await assert.rejects(stat(output),{code:'ENOENT'});
    }
    const recovered = compileViaBrowserAbi(await readFile(new URL('./fixtures/pass/pointer-local-post-release-stdio.atto',import.meta.url),'utf8'));
    assert.equal(recovered.ok,true,recovered.message);
    execute(recovered.bytes,'42\n','recovery');
    console.log('source_head='+sourceHead+' compiler_wasm_sha256='+hash(compilerBytes)+' native_sha256='+hash(await readFile(nativeCli))+' pointer_guests='+cases.length+' native_browser_pairs='+cases.length+' negative_pairs='+negatives.length+' recovery=1');
  } finally { await rm(scratch,{recursive:true,force:true}); }
});
