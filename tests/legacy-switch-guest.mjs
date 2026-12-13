import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, access, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const compiler = process.env.ATTOC;
assert.ok(compiler, 'ATTOC must identify the actual compiler');
const dir = await mkdtemp(join(tmpdir(), 'atto-switch-'));
async function compile(source, id) {
  const input = join(dir, id + '.atto');
  const output = join(dir, id + '.wasm');
  await writeFile(input, source + '\n');
  const result = spawnSync(compiler, [input, '-o', output], { encoding: 'utf8', timeout: 30000 });
  assert.equal(result.error, undefined);
  return { result, output };
}
try {
  const forms = [
    arms => 'switch x over { ' + arms + ' }',
    arms => 'do switch x over ' + arms + ' end'
  ];
  const arms = 'case -1: return 7; case 0, 1: return 42; default: return 9;';
  // Independent finite lookup oracle, not an implementation of the compiler.
  const expected = new Map([[-2,9n],[-1,7n],[0,42n],[1,42n],[2,9n]]);
  let guests = 0;
  for (const [form, render] of forms.entries()) {
    for (const [value, answer] of expected) {
      const source = 'pub fnc main(): int { val int x = ' + value + '; ' + render(arms) + ' return 2; }';
      const a = await compile(source, 'p' + guests);
      assert.equal(a.result.status, 0, a.result.stderr);
      const bytes = await readFile(a.output);
      const b = await compile(source, 'repeat' + guests);
      assert.equal(b.result.status, 0, b.result.stderr);
      assert.deepEqual(await readFile(b.output), bytes);
      const module = await WebAssembly.compile(bytes);
      assert.deepEqual(WebAssembly.Module.imports(module), []);
      const instance = await WebAssembly.instantiate(module, {});
      assert.equal(instance.exports.main(), answer, source);
      assert.equal(instance.exports.panic_code.value, 0);
      guests++;
    }
  }
  const bad = [
    ['switch x case 1: return 42; default: return 0; end', 'E_SYNTAX'],
    ['switch x over case 1: return 42; default: return 0; end', 'E_SYNTAX'],
    ['switch x over { case 1: return 42; case 1: return 0; default: return 9; }', 'E_MATCH'],
    ['switch x over { default: return 0; case 1: return 42; }', 'E_MATCH'],
  ];
  for (const [i, [statement, code]] of bad.entries()) {
    const a = await compile('pub fnc main(): int { val int x = 1; ' + statement + ' return 2; }', 'n' + i);
    assert.equal(a.result.status, 1, a.result.stderr);
    assert.match(a.result.stderr, new RegExp('\\b' + code + '\\b'));
    await assert.rejects(access(a.output));
  }
  console.log('SWITCH_GUEST_PASS positives=' + guests + ' negatives=' + bad.length);
} finally { await rm(dir, {recursive:true,force:true}); }
