// Focused canonical attoc CLI contract; native compiler emits real Wasm guests.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';

const compiler = resolve(process.env.ATTOC ?? 'target/debug/attoc');
const llvm = process.env.ATTO_LLVM ? resolve(process.env.ATTO_LLVM) : null;
const scratch = mkdtempSync(join(tmpdir(), 'atto-cli-canonical-'));
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
function run(args, executable = compiler) {
  const result = spawnSync(executable, args, { cwd: scratch, timeout: 30000, maxBuffer: 1 << 20 });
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
    if (llvm) {
      const native = join(scratch, name + '.native');
      const compiled = run([source, '-o', native], llvm);
      assert.equal(compiled.status, 0, compiled.stderr.toString());
      assert.equal(run([], native).status, Number(expected), 'native guest exit status');
      console.log(JSON.stringify({name, backend:'llvm', source_sha256:sha(Buffer.from(sourceText)),
        artifact_sha256:sha(readFileSync(native)), result:String(expected), guest_executed:true}));
    }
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
    if (llvm) {
      const native = join(scratch, name + '.native');
      assert.notEqual(run([source, '-o', native], llvm).status, 0);
      assert.equal(existsSync(native), false);
    }
  }
  if (llvm) console.log('4/4 LLVM native guest results and 2/2 native no-publication controls');
  else console.log('LLVM_NOT_EXECUTED: ATTO_LLVM not provided');
  console.log('4/4 actual guest results, 4/4 deterministic rebuilds, 2/2 malformed/unbound no-publication controls');
} finally {
  rmSync(scratch, {recursive:true, force:true});
}
