// Runs every accepted package fixture (class and struct receivers) as a real guest.
// usage: node tests/extension_package_guest.mjs <attoc>
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

assert.ok(process.argv[2], 'usage: extension_package_guest.mjs <attoc>');
const attoc = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'atto-extension-package-'));
try {
  const fixtures = fileURLToPath(new URL('fixtures/extension-methods-v1/package', import.meta.url));
  cpSync(join(fixtures, 'support'), join(root, 'src/support'), { recursive: true });
  writeFileSync(join(root, '.atto.pkg.toml'), '[package]\nname = "demo"\nversion = "1.0.0"\n');
  const names = readdirSync(fixtures).filter((name) => name.endsWith('.atto')).sort();
  const counts = { accept: 0, reject: 0 };
  for (const name of names) {
    // Files in one folder share a namespace, so each program stands alone.
    const source = readFileSync(join(fixtures, name), 'utf8');
    writeFileSync(join(root, 'src', name), source);
    const first = source.split('\n')[0];
    const artifact = join(root, `${name}.wasm`);
    const args = ['--package-root', root, '--entry', `src/${name}`, '-o', artifact];
    if (name.startsWith('accept-')) {
      execFileSync(attoc, args, { timeout: 30_000 });
      const module = new WebAssembly.Module(readFileSync(artifact));
      assert.equal(new WebAssembly.Instance(module, {}).exports.main(), BigInt(first.split(': ')[1]), name);
      counts.accept += 1;
      console.log(`ok ${name}`);
    } else {
      const result = spawnSync(attoc, args, { encoding: 'utf8', timeout: 30_000 });
      assert.notEqual(result.status, 0, `${name}: must be rejected`);
      assert.match(result.stderr, new RegExp(`: ${first.split(': ')[1]}: `), name);
      assert.ok(!existsSync(artifact), `${name}: must not leave an artifact`);
      counts.reject += 1;
    }
    rmSync(join(root, 'src', name));
  }
  assert.deepEqual(counts, { accept: 19, reject: 30 });
  console.log(`extension packages: ${counts.accept} ran, ${counts.reject} rejected`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
