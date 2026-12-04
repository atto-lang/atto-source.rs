// Focused canonical attoc CLI contract; native compiler emits real Wasm guests.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const compiler = resolve(process.env.ATTOC ?? 'target/debug/attoc');
const scratch = mkdtempSync(join(tmpdir(), 'atto-cli-canonical-'));
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
function run(args) {
  const result = spawnSync(compiler, args, { cwd: scratch, timeout: 30000, maxBuffer: 1 << 20 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.notEqual(result.status, null);
  return result;
}
try {
  const help = run(['--help']);
  assert.equal(help.status, 0);
  assert.match(help.stdout.toString(), /usage: attoc /);
  assert.equal(run([]).status, 2);
  const programs = [
    ['literal', '42', 42n],
    ['precedence', '2 + 3 * 4', 14n],
    ['grouping', '(2 + 3) * 4', 20n],
    ['subtraction', '50 - 8', 42n],
  ];
  for (const [name, expression, expected] of programs) {
    const source = join(scratch, name + ' é.atto');
    const output = join(scratch, name + '.wasm');
    const sourceText = 'pub fnc main(): int { return ' + expression + '; }\n';
    writeFileSync(source, sourceText);
    assert.equal(run(['--check', source]).status, 0);
    const first = run([source, '-o', output]);
    assert.equal(first.status, 0, first.stderr.toString());
    const bytes = readFileSync(output);
    assert.ok(WebAssembly.validate(bytes));
    const module = new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const instance = new WebAssembly.Instance(module, {});
    assert.equal(instance.exports.main(), expected);
    assert.equal(instance.exports.panic_code.value, 0);
    rmSync(output);
    assert.equal(run([source, '-o', output]).status, 0);
    assert.deepEqual(readFileSync(output), bytes);
    console.log(JSON.stringify({name, source_sha256:sha(Buffer.from(sourceText)),
      artifact_sha256:sha(bytes), result:String(expected), guest_executed:true}));
  }
  for (const [name, content] of [
    ['missing-return', 'pub fnc main(): int { return ; }'],
    ['unbound-name', 'pub fnc main(): int { return unknown_value; }'],
  ]) {
    const source = join(scratch, name + '.atto');
    const output = join(scratch, name + '.wasm');
    writeFileSync(source, content);
    assert.notEqual(run(['--check', source]).status, 0);
    assert.notEqual(run([source, '-o', output]).status, 0);
    assert.equal(existsSync(output), false);
  }
  console.log('4/4 actual guest results, 4/4 deterministic rebuilds, 2/2 malformed/unbound no-publication controls');
} finally {
  rmSync(scratch, {recursive:true, force:true});
}
