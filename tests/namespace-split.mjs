// node namespace-split.mjs ATTOC: move every declaration of a passing fixture
// but `main` into a second file of the folder. The program must not change.
import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const attoc = process.argv[2];
const fixtures = new URL('fixtures/pass/', import.meta.url);
const top = mkdtempSync(join(tmpdir(), 'atto-split-'));
const jobs = [];
for (const name of readdirSync(fixtures).filter((f) => f.endsWith('.atto')).sort()) {
  const source = readFileSync(new URL(name, fixtures), 'utf8');
  const main = source.match(/^(pub )?(susp |async )?fnc main\(/m);
  if (!main) continue;
  const before = source.slice(0, main.index);
  // Without a declaration there is nothing to move. Imports belong to a file.
  if (!/^\s*(pub|define|fnc|type|internal|const|routine)\b/m.test(before) || /^\s*(import|use)\b/m.test(before)) continue;
  jobs.push({ name, whole: { 'main.atto': source }, split: { 'main.atto': source.slice(main.index), 'a.atto': before } });
}
const build = (name, kind, files) => new Promise((done) => {
  const root = join(top, kind, name);
  mkdirSync(join(root, 'src'), { recursive: true });
  writeFileSync(join(root, '.atto.pkg.toml'), '[package]\nname = "@acme.demo.app"\nversion = "1.0.0"\n');
  for (const [file, text] of Object.entries(files)) writeFileSync(join(root, 'src', file), text);
  const child = spawn(attoc, ['--package-root', root, '--entry', 'src/main.atto', '-o', join(root, 'out.wasm')]);
  let text = '';
  child.stdout.on('data', (data) => { text += data; });
  child.stderr.on('data', (data) => { text += data; });
  child.on('close', (code) => done(code ? { error: text.trim() } : { guest: join(root, 'out.wasm') }));
});
/** What main returns, and every host call with the text it passes. */
const run = (guest) => {
  const module = new WebAssembly.Module(readFileSync(guest));
  const calls = [];
  let instance;
  const host = {};
  for (const { module: from, name } of WebAssembly.Module.imports(module)) {
    (host[from] ??= {})[name] = (...args) => {
      const memory = instance?.exports.memory;
      const text = memory && typeof args[0] === 'number' && args[1] >= 0 && args[1] < 4096 && args[0] >= 0 && args[0] + args[1] <= memory.buffer.byteLength
        ? Buffer.from(memory.buffer, args[0], args[1]).toString('latin1') : '';
      calls.push(`${name}(${text})`);
      return 0;
    };
  }
  let result;
  try {
    instance = new WebAssembly.Instance(module, host);
    result = String(instance.exports.main());
  } catch (error) {
    result = error instanceof WebAssembly.RuntimeError ? 'trap' : `host: ${error.message}`;
  }
  return `${result} ${calls.join(' ')}`;
};
let [same, skipped, failed] = [0, 0, 0];
await Promise.all(Array.from({ length: 4 }, async () => {
  for (let job; (job = jobs.shift());) {
    const whole = await build(job.name, 'whole', job.whole);
    // Some fixtures need a mode that package builds do not have.
    if (whole.error) { skipped += 1; continue; }
    const split = await build(job.name, 'split', job.split);
    const problem = split.error ?? (run(whole.guest) === run(split.guest) ? null : 'the result differs');
    if (problem) { failed += 1; console.error(`FAIL ${job.name}: ${problem}`); } else same += 1;
  }
}));
rmSync(top, { recursive: true, force: true });
console.log(`split fixtures: ${same} the same, ${failed} not, ${skipped} do not build as a package`);
process.exit(failed || same < 200 ? 1 : 0);
