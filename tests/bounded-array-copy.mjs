// Exercise the native and wasm32 frontends with the same original Atto source.
import assert from 'node:assert/strict';
import {mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync} from 'node:fs';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const compiler = new WebAssembly.Module(readFileSync('target/wasm32-unknown-unknown/release/atto_compiler.wasm'));
assert.deepEqual(WebAssembly.Module.imports(compiler), []);
const api = new WebAssembly.Instance(compiler, {}).exports;
assert.equal(api.abi_version(), 2);
function program(tail, index) {
  const selector = index === undefined ? '' : 'fnc selector(): int { return ' + index + '; } ';
  const bind = selector ? 'val int i = selector(); ' : '';
  return selector + 'pub fnc main(): int { val Array<int> slots = [11,22,33]; ' + bind + tail + ' }';
}
const cases = [
  [program('slots[0] = slots[2]; return slots[0];'), 33],
  [program('slots[1] = -9007199254740993; slots[0] = slots[1]; slots[1] = 0; return slots[0];'), -9007199254740993n],
  [program('slots[i] = slots[2]; return slots[1];', 1), 33],
  [program('slots[0] = slots[i]; return slots[0];', 1), 22],
  [program('slots[i] = slots[i]; return slots[i];', 2), 33],
  [program('slots[i] = slots[0]; slots[2] = slots[i]; return slots[2];', 1), 11],
  [program('slots.set(0, slots[2]); return slots[0];'), 33],
  [program('slots.set(i, slots[0]); return slots[2];', 2), 11],
  [program('slots.set(0, slots[i]); return slots[0];', 1), 22],
  [program('slots.set(0, slots[3]); return 0;')],
  [program('slots.set(0, slots[1]; return 0;')],
  [program('slots[0] = slots[3]; return 0;')],
  [program('slots[0] = other[1]; return 0;')],
  [program('slots[0] = slots[j]; return 0;', 1)],
];
for (const index of [-1, 3, 4294967296, '9223372036854775807']) {
  for (const copy of ['slots[i] = slots[0]', 'slots[0] = slots[i]', 'slots[i] = slots[i]']) {
    cases.push([program(copy + '; return 0;', index), null]);
  }
}
cases.push([program('slots[2] = slots[i]; return slots[2];', 0), 11]);
const dir = mkdtempSync(join(tmpdir(), 'array-copy-'));
try {
  for (const [i, [source, expected]] of cases.entries()) {
    const input = join(dir, i + '.atto'), output = join(dir, i + '.wasm');
    writeFileSync(input, source);
    const cli = spawnSync('target/debug/attoc', [input, '-o', output], {encoding:'utf8', timeout:10000});
    assert.ifError(cli.error);
    const bytes = Buffer.from(source);
    assert.ok(bytes.length <= api.input_capacity());
    new Uint8Array(api.memory.buffer, api.input_ptr(), bytes.length).set(bytes);
    const status = api.compile(bytes.length);
    if (expected === undefined) {
      assert.ok(cli.status > 0 && cli.status !== 101 && !existsSync(output), source);
      assert.match(cli.stderr, /E_[A-Z_]+:/);
      assert.notEqual(status, 0, source);
      assert.equal(api.result_length(), 0);
      continue;
    }
    assert.equal(cli.status, 0, cli.stderr);
    assert.equal(status, 0, source);
    const guest = Buffer.from(api.memory.buffer, api.result_ptr(), api.result_length());
    assert.deepEqual(guest, readFileSync(output));
    const module = new WebAssembly.Module(guest);
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const instance = new WebAssembly.Instance(module, {}).exports;
    if (expected === null) {
      assert.throws(() => instance.main(), WebAssembly.RuntimeError);
      assert.equal(instance.panic_code.value, 10);
    } else {
      assert.equal(instance.main(), BigInt(expected));
    }
  }
  console.log('PASS', cases.length, 'native and wasm32 array copy checks');
} finally {
  rmSync(dir, {recursive:true, force:true});
}
