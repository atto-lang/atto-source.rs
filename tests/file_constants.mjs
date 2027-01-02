// Compiles every constant fixture as a package of its own and runs the
// accepted ones as real guests.
// usage: node tests/file_constants.mjs <attoc>
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

assert.ok(process.argv[2], 'usage: file_constants.mjs <attoc>');
const attoc = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'atto-constants-'));
const failures = [];
const check = (name, run) => { try { run(); console.log(`ok ${name}`); } catch (error) { failures.push(name); console.log(`not ok ${name}\n${error.message}`); } };
try {
  const fixtures = fileURLToPath(new URL('fixtures/file-constants-v1', import.meta.url));
  cpSync(join(fixtures, 'support'), join(root, 'src/support'), { recursive: true });
  writeFileSync(join(root, '.atto.pkg.toml'), '[package]\nname = "demo"\nversion = "1.0.0"\n');
  const counts = { accept: 0, reject: 0 };
  for (const name of readdirSync(fixtures).filter((name) => name.endsWith('.atto')).sort()) {
    const source = readFileSync(join(fixtures, name), 'utf8');
    writeFileSync(join(root, 'src', name), source);
    const wanted = source.split('\n')[0].split(': ')[1];
    const artifact = join(root, `${name}.wasm`);
    const args = ['--package-root', root, '--entry', `src/${name}`, '-o', artifact];
    check(name, () => {
      if (name.startsWith('accept-')) {
        counts.accept += 1;
        execFileSync(attoc, args, { timeout: 30_000, stdio: 'pipe' });
        const module = new WebAssembly.Module(readFileSync(artifact));
        assert.equal(new WebAssembly.Instance(module, {}).exports.main(), BigInt(wanted));
      } else {
        counts.reject += 1;
        const result = spawnSync(attoc, args, { encoding: 'utf8', timeout: 30_000 });
        assert.notEqual(result.status, 0, 'must be rejected');
        assert.match(result.stderr, new RegExp(`: ${wanted}: `));
        assert.doesNotMatch(result.stderr, /__atto_internal/, 'names are written as in the source');
        assert.ok(!existsSync(artifact), 'must not leave an artifact');
      }
    });
    rmSync(join(root, 'src', name));
  }
  // Files of one folder share their namespace, and so their constants.
  const shared = (name, wanted, files) => check(name, () => {
    const dir = join(root, 'src/shared');
    for (const [file, text] of Object.entries(files)) {
      mkdirSync(dirname(join(dir, file)), { recursive: true });
      writeFileSync(join(dir, file), text);
    }
    const artifact = join(root, 'shared.wasm');
    const result = spawnSync(attoc, ['--package-root', root, '--entry', 'src/shared/main.atto', '-o', artifact], { encoding: 'utf8', timeout: 30_000 });
    rmSync(dir, { recursive: true });
    if (typeof wanted === 'string') {
      assert.notEqual(result.status, 0, 'must be rejected');
      assert.match(result.stderr, new RegExp(`: ${wanted}: `));
      return;
    }
    assert.equal(result.status, 0, result.stderr);
    const module = new WebAssembly.Module(readFileSync(artifact));
    assert.equal(new WebAssembly.Instance(module, {}).exports.main(), BigInt(wanted));
    rmSync(artifact);
  });
  const limits = 'use namespace limits;\ndefine pub const int max = 40;\ndefine pub const int min = 2;\n';
  shared('shared-without-import', 42, {
    'main.atto': 'pub fnc main(): int { return top + 2; }\n', 'sizes.atto': 'define const int top as 40;\n' });
  shared('shared-and-hidden-by-local', 47, {
    'main.atto': 'fnc f(int top): int { return top; }\npub fnc main(): int { return f(7) + top; }\n', 'sizes.atto': 'define const int top = 40;\n' });
  shared('shared-uses-each-other', 21, {
    'main.atto': 'define const int one = 1;\npub fnc main(): int { return ten * 2 + one; }\n', 'sizes.atto': 'define const int ten = one * 10;\n' });
  shared('import-in-the-same-namespace', 42, {
    'main.atto': 'import const top from "./sizes.atto";\npub fnc main(): int { return top; }\n', 'sizes.atto': 'define const int top = 42;\n' });
  shared('import-in-the-same-namespace-hidden-by-local', 49, {
    'main.atto': 'import const top from "./sizes.atto";\nfnc f(int top): int { return top; }\npub fnc main(): int { return top + f(7); }\n', 'sizes.atto': 'define const int top = 42;\n' });
  shared('import-by-two-files-of-the-namespace', 84, {
    'main.atto': 'import const top from "./sizes.atto";\npub fnc main(): int { return top + low(); }\n',
    'low.atto': 'import const top from "./sizes.atto";\nfnc low(): int { return top; }\n', 'sizes.atto': 'define const int top = 42;\n' });
  shared('renamed-import-in-the-same-namespace', 42, {
    'main.atto': 'import const top as most from "./sizes.atto";\npub fnc main(): int { return most; }\n', 'sizes.atto': 'define const int top = 42;\n' });
  shared('one-name-for-two-imports', 42, {
    'limits/limits.atto': limits,
    'main.atto': 'import const max as edge from "./limits/limits.atto";\npub fnc main(): int { return edge + low(); }\n',
    'low.atto': 'import const min as edge from "./limits/limits.atto";\nfnc low(): int { return edge; }\n' });
  shared('import-of-another-file', 'E_UNBOUND', {
    'limits/limits.atto': limits,
    'main.atto': 'pub fnc main(): int { return max + low(); }\n',
    'low.atto': 'import const max from "./limits/limits.atto";\nfnc low(): int { return max; }\n' });
  shared('declared-in-two-files', 'E_DUPLICATE', {
    'main.atto': 'define const int top = 1;\npub fnc main(): int { return top + low(); }\n',
    'low.atto': 'define const int top = 2;\nfnc low(): int { return top; }\n' });
  assert.deepEqual(failures, []);
  assert.deepEqual(counts, { accept: 22, reject: 29 });
  console.log(`constants: ${counts.accept} ran, ${counts.reject} rejected`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
