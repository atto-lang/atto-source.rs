// Compiles every fixture of structs with enum fields as a package of its own and runs the
// accepted ones as real guests.
// usage: node tests/struct_enum_fields.mjs <attoc>
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

assert.ok(process.argv[2], 'usage: struct_enum_fields.mjs <attoc>');
const attoc = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'atto-struct-enum-fields-'));
const failures = [];
const check = (name, run) => { try { run(); console.log(`ok ${name}`); } catch (error) { failures.push(name); console.log(`not ok ${name}\n${error.message}`); } };
try {
  const fixtures = fileURLToPath(new URL('fixtures/struct-enum-fields-v1', import.meta.url));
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
  assert.deepEqual(failures, []);
  assert.deepEqual(counts, { accept: 10, reject: 15 });
  console.log(`structs with enum fields: ${counts.accept} ran, ${counts.reject} rejected`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
