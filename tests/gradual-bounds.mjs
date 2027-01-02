import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const compiler = process.argv[2];
assert.ok(compiler, 'usage: node gradual-bounds.mjs ATTOC');
const fixture = readFileSync(new URL('./fixtures/gradual-bounds/copy-prefix.atto', import.meta.url), 'utf8');
const counted = readFileSync(new URL('./fixtures/gradual-bounds/copy-prefix-counted.atto', import.meta.url), 'utf8');
const dir = mkdtempSync(join(tmpdir(), 'atto-bounds-wasm-'));
const source = join(dir, 'copy-prefix.atto');

function run(mode, scope = 'copy_prefix', ...args) {
  const result = spawnSync(compiler, ['--verify-bounds-v1', mode, source, scope, ...args], { timeout: 15_000 });
  if (result.error) throw result.error;
  return result;
}

function successful(result) {
  assert.equal(result.status, 0, result.stderr.toString());
  assert.equal(result.stderr.length, 0);
  return result.stdout;
}

function guest(bytes) {
  return new WebAssembly.Instance(new WebAssembly.Module(bytes), {}).exports;
}

function report(text, expectedSites = 6) {
  const value = JSON.parse(successful(run('report')));
  assert.equal(value.source_sha256, createHash('sha256').update(text).digest('hex'));
  assert.equal(value.producer, 'atto-source.rs');
  assert.equal(value.callable, 'copy_prefix');
  assert.equal(value.schema, 'atto-gradual-bounds-v1');
  assert.equal(value.obligations.length, expectedSites);
  assert.ok(value.obligations.every(site => site.runtime_check === 'retained'));
  return value.obligations;
}

try {
  for (const [count, expected] of [[0, 0n], [1, 19n], [2, 42n], [3, 99n], [-1, 99n]]) {
    const text = fixture.replace('checked_copy(2);', 'checked_copy(' + count + ');');
    writeFileSync(source, text);
    assert.ok(report(text).every(site => site.result === 'proved'));
    const checked = successful(spawnSync(compiler, [source], { timeout: 15_000 }));
    const required = successful(run('require'));
    assert.deepEqual(checked, required);
    const module = guest(required);
    assert.equal(module.main(), expected);
    assert.equal(module.panic_code.value, 0);
  }

  const unsafe = fixture.replace('val tail = count - 1;', 'val tail = count;');
  assert.notEqual(unsafe, fixture, 'the edit must change the fixture');
  writeFileSync(source, unsafe);
  const obligations = report(unsafe);
  assert.deepEqual(obligations.filter(site => site.result === 'unresolved').map(site =>
    [site.receiver, site.access, site.index_min, site.index_max, site.length]), [['source', 'get', '2', '2', 2]]);
  const out = join(dir, 'rejected.wasm');
  const rejected = run('require', 'copy_prefix', '-o', out);
  assert.equal(rejected.status, 1);
  assert.equal(rejected.stdout.length, 0);
  assert.match(rejected.stderr.toString(), /E_VERIFY_BOUNDS_UNPROVEN/);
  assert.match(rejected.stderr.toString(), /read of `source` requires proof that 0 <= index < 2/);
  assert.equal(existsSync(out), false);
  const module = guest(successful(spawnSync(compiler, [source], { timeout: 15_000 })));
  assert.throws(() => module.main(), WebAssembly.RuntimeError);
  assert.equal(module.panic_code.value, 7);

  writeFileSync(source, fixture);
  assert.match(run('require', 'unrelated').stderr.toString(), /E_VERIFY_BOUNDS_UNPROVEN/);
  assert.match(run('require', 'checked_copy').stderr.toString(), /E_VERIFY_BOUNDS_EMPTY/);
  assert.match(run('report', 'missing').stderr.toString(), /E_VERIFY_BOUNDS_SCOPE/);
  console.log('WASM copy_prefix: five required-build guests, checked bounds trap, scope and publication controls');

  for (const [count, expected] of [[0, 0n], [1, 19n], [2, 42n], [3, 99n], [-1, 99n]]) {
    const text = counted.replace('checked_copy(2);', 'checked_copy(' + count + ');');
    writeFileSync(source, text);
    const sites = report(text, 4);
    assert.ok(sites.every(site => site.result === 'proved'));
    assert.deepEqual(sites.slice(0, 2).map(site =>
      [site.index_min, site.index_max, site.length]), [['0', '0', 2], ['1', '1', 2]]);
    const required = successful(run('require'));
    assert.deepEqual(required, successful(spawnSync(compiler, [source], { timeout: 15_000 })));
    assert.equal(guest(required).main(), expected);
  }

  const shifted = counted.replace('set destination1 <- source[i];',
    'val shifted = i + 1;\n            set destination1 <- source[shifted];');
  assert.notEqual(shifted, counted, 'the edit must change the fixture');
  writeFileSync(source, shifted);
  assert.deepEqual(report(shifted, 4).filter(site => site.result === 'unresolved').map(site =>
    [site.index_min, site.index_max, site.length]), [['2', '2', 2]]);
  assert.match(run('require').stderr.toString(), /E_VERIFY_BOUNDS_UNPROVEN/);
  const shiftedGuest = guest(successful(spawnSync(compiler, [source], { timeout: 15_000 })));
  assert.throws(() => shiftedGuest.main(), WebAssembly.RuntimeError);
  assert.equal(shiftedGuest.panic_code.value, 7);
  console.log('WASM counted copy_prefix: five required-build guests and a checked bounds trap');
} finally {
  rmSync(dir, { recursive: true });
}
