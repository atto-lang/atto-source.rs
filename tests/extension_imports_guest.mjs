// Runs every accepted `import extension` fixture as a real guest, compiled by
// native attoc and by both project linkers in the wasm32 compiler.
// usage: node tests/extension_imports_guest.mjs <attoc> <atto_compiler.wasm>
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const [attoc, compiler] = process.argv.slice(2).map((path) => resolve(path));
assert.ok(attoc && compiler, 'usage: extension_imports_guest.mjs <attoc> <atto_compiler.wasm>');
const dir = fileURLToPath(new URL('fixtures/extension-methods-v1/imports', import.meta.url));
const api = (await WebAssembly.instantiate(readFileSync(compiler), {})).instance.exports;

function project(files, invoke) {
  const header = Buffer.alloc(8);
  header.write('ATP1');
  header.writeUInt16LE(files.length, 4);
  const bytes = Buffer.concat([header, ...files.flatMap(([name, source]) => {
    const [path, text, sizes] = [Buffer.from(name), Buffer.from(source), Buffer.alloc(6)];
    sizes.writeUInt16LE(path.length);
    sizes.writeUInt32LE(text.length, 2);
    return [sizes, path, text];
  })]);
  assert.ok(bytes.length <= api.input_capacity());
  new Uint8Array(api.memory.buffer, api.input_ptr(), bytes.length).set(bytes);
  if (invoke(bytes.length) !== 0) return null;
  return new Uint8Array(api.memory.buffer, api.result_ptr(), api.result_length()).slice();
}

function run(bytes, label) {
  const module = new WebAssembly.Module(bytes);
  let text = '';
  const host = { print_i64: (v) => { text += v; }, print_newline: () => { text += '\n'; } };
  const env = {};
  for (const { module: space, name } of WebAssembly.Module.imports(module)) {
    assert.ok(name in host, `${label}: unexpected import ${name}`);
    (env[space] ??= {})[name] = host[name];
  }
  return [new WebAssembly.Instance(module, env).exports.main(), text];
}

const out = mkdtempSync(join(tmpdir(), 'atto-extension-imports-'));
try {
  const names = readdirSync(dir).filter((name) => name.endsWith('.atto')).sort();
  const accepted = names.filter((name) => name.startsWith('accept-'));
  const rejected = names.filter((name) => name.startsWith('reject-'));
  assert.deepEqual([accepted.length, rejected.length], [14, 23]);
  const support = readdirSync(join(dir, 'support')).sort()
    .map((name) => [`support/${name}`, readFileSync(join(dir, 'support', name), 'utf8')]);

  for (const name of accepted) {
    const source = readFileSync(join(dir, name), 'utf8');
    const expected = [BigInt(source.match(/^\/\/ expect-exit: (.+)$/m)[1]),
      [...source.matchAll(/^\/\/ expect-stdout: (.+)$/gm)].map((m) => `${m[1]}\n`).join('')];
    const file = join(out, `${name}.wasm`);
    execFileSync(attoc, [join(dir, name), '-o', file], { timeout: 30_000 });
    assert.deepEqual(run(readFileSync(file), name), expected, `${name}: attoc`);
    const files = [['main.atto', source], ...support];
    // The transitive linker does not link constants of any kind.
    for (const entry of ['compile_project_v1', ...(name.includes('constant') ? [] : ['compile_project_transitive_v1'])]) {
      const bytes = project(files, api[entry]);
      assert.ok(bytes, `${name}: ${entry} rejected it`);
      assert.deepEqual(run(bytes, name), expected, `${name}: ${entry}`);
    }
    console.log(`ok ${name}`);
  }

  for (const name of rejected) {
    const artifact = join(out, `${name}.wasm`);
    const result = spawnSync(attoc, [join(dir, name), '-o', artifact], { encoding: 'utf8', timeout: 30_000 });
    assert.notEqual(result.status, 0, `${name}: must be rejected`);
    assert.ok(!existsSync(artifact), `${name}: must not leave an artifact`);
    const files = [['main.atto', readFileSync(join(dir, name), 'utf8')], ...support];
    assert.equal(project(files, api.compile_project_transitive_v1), null, `${name}: transitive`);
  }

  // Each file resolves `step` through its own imports: 40 + 1 + 1, then * 10.
  const chain = [
    ['main.atto', "import fnc twice from './middle.atto'; import extension step from './tens.atto';\n"
      + 'pub fnc main(): int { return twice(40).step(); }'],
    ['middle.atto', "import extension step from './leaf.atto';\npub fnc twice(int n): int { return n.step().step(); }"],
    ['leaf.atto', 'pub extension mtd (int self) step(): int { return self + 1; }'],
    ['tens.atto', 'pub extension mtd (int self) step(): int { return self * 10; }'],
  ];
  assert.deepEqual(run(project(chain, api.compile_project_transitive_v1), 'chain'), [420n, '']);
  console.log(`extension imports: ${accepted.length} programs ran through every linker that supports them, ${rejected.length} rejected, 1 transitive chain`);
} finally {
  rmSync(out, { recursive: true, force: true });
}
