// Probe the actual Rust attoc -> Wasm path, using byte-identical Java corpus.
// An admission rejection is not a parity pass. No source translation or host fallback.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile, mkdtemp, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('./shared-sequence-write-recovery-v1/', import.meta.url));
const cli = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const hash = b => createHash('sha256').update(b).digest('hex');
const manifest = await readFile(join(root, 'cases.tsv'));
assert.equal(hash(manifest), '63f6a42cdf17f9d760dc0dd5698be4f819b8e36e5f7266a7b0d77478da1434ab');
const rows = manifest.toString('utf8').trimEnd().split('\n').map(l => l.split('|'));
assert.deepEqual(rows.map(r => r[0]), ['negative','upper-bound','above-i32','wrap-positive','wrap-negative','accepted']);
for (const row of rows) {
  assert.equal(row.length, 4);
  const [name, index, sourceHash, stdoutHash] = row;
  assert.match(index, /^-?\d+$/);
  assert.equal(hash(await readFile(join(root, name + '.atto'))), sourceHash);
  assert.equal(hash(await readFile(join(root, name + '.stdout'))), stdoutHash);
}
function invoke(args) {
  const r = spawnSync(cli, args, { encoding: 'utf8', timeout: 30_000, maxBuffer: 1024 * 1024 });
  assert.ifError(r.error);
  assert.equal(r.signal, null);
  return r;
}
function execute(bytes, panic = 0) {
  assert.ok(WebAssembly.validate(bytes), 'invalid emitted Wasm');
  const mod = new WebAssembly.Module(bytes);
  const allowed = ['print_i64','print_bool','print_f64','print_str','print_newline'];
  for (const imp of WebAssembly.Module.imports(mod)) {
    assert.equal(imp.module, 'atto');
    assert.ok(allowed.includes(imp.name) && imp.kind === 'function', 'unsupported import');
  }
  let memory, stdout = '';
  const decoder = new TextDecoder('utf-8', { fatal: true });
  const instance = new WebAssembly.Instance(mod, { atto: {
    print_i64: v => { stdout += String(v); },
    print_bool: v => { stdout += v ? 'true' : 'false'; },
    print_f64: v => { stdout += String(v); },
    print_str: (p,n) => { stdout += decoder.decode(new Uint8Array(memory.buffer,p,n)); },
    print_newline: () => { stdout += '\n'; },
  } });
  memory = instance.exports.memory;
  assert.equal(typeof instance.exports.main, 'function');
  let value;
  if (panic) assert.throws(() => instance.exports.main(), WebAssembly.RuntimeError);
  else value = instance.exports.main();
  if (panic || instance.exports.panic_code) assert.equal(instance.exports.panic_code.value, panic);
  return { value, stdout };
}
const temp = await mkdtemp(join(tmpdir(), 'atto-recovery-'));
try {
  const pass = fileURLToPath(new URL('./fixtures/pass/01-answer.atto', import.meta.url));
  const fail = fileURLToPath(new URL('./fixtures/fail/02-param-reassign.atto', import.meta.url));
  const control = join(temp, 'control.wasm');
  const compiled = invoke([pass, '-o', control]);
  assert.equal(compiled.status, 0, compiled.stderr);
  const positive = execute(await readFile(control));
  assert.equal(positive.value, 42n);
  assert.equal(positive.stdout, '');
  const rejected = invoke(['--check', fail]);
  assert.equal(rejected.status, 1);
  assert.ok(rejected.stderr.trim());
  console.log('RUST_RECOVERY_CONTROLS_PASS 2');
  let passed = 0, admission = 0, compile = 0, runtime = 0;
  for (const [name, index] of rows) {
    // The corpus expects a bad index to be caught. The specification makes it a
    // contained trap, so only `finally` runs (see the README).
    const trap = BigInt(index) < 0n || BigInt(index) >= 3n;
    const source = join(root, name + '.atto');
    const output = join(temp, name + '.wasm');
    const checked = invoke(['--check', source]);
    if (checked.status !== 0) {
      assert.equal(checked.status, 1, 'unexpected check exit');
      assert.ok(checked.stderr.trim(), 'missing admission diagnostic');
      admission++;
      console.log(JSON.stringify({ name, status: 'ADMISSION_REJECTED', diagnostic: checked.stderr.trim() }));
      continue;
    }
    const built = invoke([source, '-o', output]);
    if (built.status !== 0) {
      compile++;
      console.log(JSON.stringify({ name, status: 'CODEGEN_FAILURE', diagnostic: built.stderr.trim(), exit: built.status }));
      continue;
    }
    try {
      const actual = execute(await readFile(output), trap ? 10 : 0);
      const expected = trap ? 'finally\n' : await readFile(join(root, name + '.stdout'), 'utf8');
      if (!trap) assert.equal(actual.value, 0n, 'void main status must be zero');
      assert.equal(actual.stdout, expected);
      passed++;
      console.log(JSON.stringify({ name, status: 'PASS' }));
    } catch (e) {
      runtime++;
      console.log(JSON.stringify({ name, status: 'RUNTIME_OR_TRACE_FAILURE', diagnostic: String(e) }));
    }
  }
  assert.equal(passed + admission + compile + runtime, 6);
  console.log('RUST_RECOVERY_RESULT total=6 pass=' + passed + ' admission_rejected=' + admission + ' codegen_failure=' + compile + ' runtime_failure=' + runtime);
  // Strict conformance gate: a successful probe cannot masquerade as parity.
  assert.equal(passed, 6, 'every corpus source must run as specified');
} finally {
  await rm(temp, { recursive: true, force: true });
}
