// Execute native-compiled AttoLang bitwise guests; not merely parser acceptance.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, access } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const cases = [
  ['12 & 10', 8n], ['12 | 10', 14n], ['12 ^^ 10', 6n],
  ['~12', -13n], ['8 <<< 2', 32n], ['32 >>> 2', 8n],
  ['-8 ashr 1', -4n], ['-1 >>> 1', 9223372036854775807n],
  ['1 <<< 0', 1n], ['1 + 2 <<< 3', 24n], ['64 >>> 1 + 1', 16n],
  ['12 & 10 | 2 ^^ 6', 12n],
  ['(1 | 2) <<< 1', 6n],
  ['(1 <<< 63) >>> 63', 1n],
  ['(1 <<< 63) ashr 63', -1n],
  ['(1 <<< 63) <<< 1', 0n],
  ['(1 ^^ 2) & 3', 3n],
  ['0b101100 & 0b001100', 12n],
  ['0B1011 >>> 1', 5n],
];
const compounds = [
  ['x &= 10', 8n], ['x |= 2', 14n], ['x ^^= 7', 11n],
  ['x <<<= 2', 48n], ['x >>>= 1', 6n], ['x ashr= 1', 6n],
];
const tmp = await mkdtemp(join(tmpdir(), 'atto-bitwise-'));
try {
  let i = 0;
  for (const [expression, expected] of [
    ...cases.map(([e, n]) => [`return ${e};`, n]),
    ['^ 42;', 42n], ['^ (12 ^^ 10);', 6n],
    ...compounds.map(([e, n]) => [`let x: int = 12; ${e}; return x;`, n]),
  ]) {
    const src = join(tmp, `${i}.atto`);
    const bin = join(tmp, `${i}.wasm`);
    i++;
    await writeFile(src, `pub fnc main(): int { ${expression} }\n`);
    const result = spawnSync(attoc, [src, '-o', bin], { encoding: 'utf8', timeout: 30000 });
    assert.ifError(result.error);
    assert.equal(result.signal, null);
    assert.equal(result.status, 0, `${expression}: ${result.stderr}`);
    const bytes = await readFile(bin);
    assert.ok(WebAssembly.validate(bytes), `${expression}: invalid wasm`);
    const { instance } = await WebAssembly.instantiate(bytes, { atto: {} });
    assert.equal(instance.exports.main(), expected, expression);
    assert.equal(instance.exports.panic_code.value, 0, expression);
  }
  // The merged operator specification explicitly rejects out-of-range shift
  // counts; WebAssembly's implicit modulo-64 behavior is not Atto semantics.
  // Constant invalid counts must produce a checked diagnostic and no artifact.
  const bad = ['1 <<< 64', '1 >>> 64', '1 ashr 64', '1 <<< -1', '1 >>> -1', '1 ashr -1', '1 <<< 65', '1 >>> 65', '1 ashr 65', '1 <<< 9223372036854775807', '1 >>> 9223372036854775807', '1 ashr 9223372036854775807'];
  for (const expression of bad) {
    const src = join(tmp, 'bad-' + i + '.atto');
    const bin = join(tmp, 'bad-' + i++ + '.wasm');
    await writeFile(src, `pub fnc main(): int { return ${expression}; }\n`);
    const result = spawnSync(attoc, [src, '-o', bin], { encoding: 'utf8', timeout: 30000 });
    assert.ifError(result.error);
    assert.equal(result.signal, null, expression);
    assert.equal(result.status, 1, expression + ': ' + result.stderr);
    assert.match(result.stderr, /\bE_SHIFT_DISTANCE\b/, expression);
    await assert.rejects(access(bin), {code:'ENOENT'}, expression);
  }
  console.log('PASS', cases.length + compounds.length, 'bitwise Wasm guest execution cases;', bad.length, 'checked no-artifact shift denials');
} finally {
  await rm(tmp, { recursive: true, force: true });
}
