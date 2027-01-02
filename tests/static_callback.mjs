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
const twice = 'fnc twice(int n): int { return n * 2; }';
const apply = 'fnc apply(fnc(int)->int transform, int n): int { return transform(n); }';
const main = expr => 'pub fnc main(): int { return ' + expr + '; }';
const program = (expr, consumer = apply, target = twice) => [target, consumer, main(expr)].join('\n');
function fanout(count) {
  const ids = Array.from({length:count}, (_, i) => 'target' + i);
  return program(ids.map(id => 'apply(' + id + ', 2)').join(' + '), apply,
    ids.map((id, i) => 'fnc ' + id + '(int x): int { return x + ' + i + '; }').join('\n'));
}
const plus = 'fnc plus(int x): int { return x + 3; }';
const cases = [
  [program('apply(twice, 21)'), 42],
  [program('apply(twice, 7) + apply(twice, 10)'), 34],
  [program('apply(twice, 5)', apply.replace('transform(n)', 'transform(transform(n))')), 20],
  [program('compute(20, finish)',
    'fnc compute(int n, fnc(int)->int next): int { return next(n * 2); }',
    'fnc finish(int n): int { return n + 2; }'), 42],
  [program('fold(sub, 9, 12)',
    'fnc fold(fnc(int,int)->int op, int a, int b): int { return op(a,b); }',
    'fnc sub(int a, int b): int { return a - b; }'), -3],
  [program('apply(3, 4)')],
  [program('apply(missing, 4)')],
  [program('apply(twice, true)')],
  [program('apply(twice, 4)', apply.replace('transform(n)', 'transform()'))],
  [program('apply(twice, 4)', apply.replace('transform(n)', 'transform'))],
  [program('apply(twice, 4)', apply.replace('fnc(int)', 'fnc(bool)'))],
  [program('apply(twice, 4)', apply.replace('->int', '->bool'))],
  [program('apply(twice, 4)', apply.replaceAll('transform', 'n'))],
  // These two are beyond the specializer. They run as function values.
  [program('apply(twice, 4)', apply.replaceAll('transform', 'twice')), 8],
  [program('apply(twice, 4)', apply, 'suspends ' + twice)],
  [program('apply(twice, 4) + apply(other, 1)', apply, twice + '\nfnc other(int x): int { return x; }'), 9],
  [program('apply(twice, apply(plus, 5))', apply, twice + '\n' + plus), 16],
  [program('apply(plus, apply(twice, 5))', apply, plus + '\n' + twice), 13],
  [program('apply(twice, 5) - apply(plus, 5)', apply.replace('transform(n)', 'transform(transform(n))'), twice + '\n' + plus), 9],
  [program('apply(twice, 4) + apply(wrong, 1)', apply, twice + '\nfnc wrong(int a, int b): int { return a+b; }')],
  [program('apply(twice, 4) + apply(missing, 1)')],
  [fanout(8), 44],
  [fanout(9), 54],
  [program('apply(twice, 21)'), 42], // same compiler instance recovers
];
const dir = mkdtempSync(join(tmpdir(), 'static-callback-'));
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
    assert.equal(new WebAssembly.Instance(module, {}).exports.main(), BigInt(expected));
  }
  console.log('PASS', cases.length, 'native and wasm32 callback checks');
} finally {
  rmSync(dir, {recursive:true, force:true});
}
