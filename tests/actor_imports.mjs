// Compiles every actor import fixture as a package of its own and runs the
// accepted ones: `main` first, then the mail of every actor in order.
// usage: node tests/actor_imports.mjs <attoc>
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createStateRuntime } from './browser/state-runtime.mjs';

assert.ok(process.argv[2], 'usage: actor_imports.mjs <attoc>');
const attoc = resolve(process.argv[2]);

/** The names of the actors, as the `atto.actors` section gives them to a host.
 * Two of one name are told apart by an internal one, `other:Counter` here. */
function names(module) {
  const [section] = WebAssembly.Module.customSections(module, 'atto.actors');
  const bytes = Buffer.from(section);
  const found = [];
  for (let at = 1; at < bytes.length; at += 1 + bytes[at]) found.push(bytes.toString('utf8', at + 1, at + 1 + bytes[at]));
  assert.equal(found.length, bytes[0]);
  return found;
}

function run(wasm) {
  const module = new WebAssembly.Module(wasm);
  const actors = [], lines = [];
  let line = '';
  const start = (child) => {
    const state = createStateRuntime();
    const atto = {
      print_i64: (v) => { line += v; },
      print_newline: () => { lines.push(line); line = ''; },
      actor_spawn: (type) => {
        assert.ok(!child, 'an actor of these programs spawns no other');
        const own = start(true);
        own.exports.actor_init(type);
        return actors.push({ type, own, mail: [] }) - 1;
      },
      actor_send: (to, value) => { actors[to].mail.push(value); },
      ...state.imports,
    };
    return { exports: new WebAssembly.Instance(module, { atto }).exports, state };
  };
  const main = start(false);
  assert.equal(main.exports.main(), 0n);
  main.state.complete();
  for (const { type, own, mail } of actors) {
    mail.forEach((value, turn) => own.exports.actor_receive(type, value, BigInt(turn)));
    own.state.complete();
  }
  return `${lines.join(' ')} actors: ${names(module).map((name) => name.replace(/^__atto_internal_module_.*_7_Counter$/, 'other:Counter')).sort().join(' ')}`;
}

const root = mkdtempSync(join(tmpdir(), 'atto-actor-imports-'));
const failures = [];
const check = (name, body) => { try { body(); console.log(`ok ${name}`); } catch (error) { failures.push(name); console.log(`not ok ${name}\n${error.message}`); } };
try {
  const fixtures = fileURLToPath(new URL('fixtures/actor-imports-v1', import.meta.url));
  cpSync(join(fixtures, 'support'), join(root, 'src/support'), { recursive: true });
  writeFileSync(join(root, '.atto.pkg.toml'), '[package]\nname = "demo"\nversion = "1.0.0"\n');
  const counts = { accept: 0, reject: 0 };
  for (const name of readdirSync(fixtures).filter((name) => name.endsWith('.atto')).sort()) {
    const source = readFileSync(join(fixtures, name), 'utf8');
    writeFileSync(join(root, 'src', name), source);
    const wanted = source.split('\n')[0].slice('// expect: '.length);
    const artifact = join(root, `${name}.wasm`);
    const args = ['--package-root', root, '--entry', `src/${name}`, '-o', artifact];
    check(name, () => {
      if (name.startsWith('accept-')) {
        counts.accept += 1;
        execFileSync(attoc, args, { timeout: 30_000, stdio: 'pipe' });
        assert.equal(run(readFileSync(artifact)), wanted);
      } else {
        counts.reject += 1;
        const result = spawnSync(attoc, args, { encoding: 'utf8', timeout: 30_000 });
        assert.notEqual(result.status, 0, 'must be rejected');
        assert.match(result.stderr, new RegExp(`: ${wanted}: `));
        assert.doesNotMatch(result.stderr, /__atto_internal|inline_actor/, 'names are written as in the source');
        assert.ok(!existsSync(artifact), 'must not leave an artifact');
      }
    });
    rmSync(join(root, 'src', name));
  }
  assert.deepEqual(failures, []);
  assert.deepEqual(counts, { accept: 23, reject: 23 });
  console.log(`actor imports: ${counts.accept} ran, ${counts.reject} rejected`);
} finally {
  rmSync(root, { recursive: true, force: true });
}
