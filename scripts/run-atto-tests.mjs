// Runs the programs that `attoc --test INPUT -o DIRECTORY` wrote: node run-atto-tests.mjs DIRECTORY
// Each test has its own process, so a test that never ends fails after 10 seconds.
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [first, program] = process.argv.slice(2);
if (first === '--one') {
  const { instance } = await WebAssembly.instantiate(readFileSync(program), {});
  instance.exports.main();
  process.exit(0);
}
if (!first) {
  console.error('usage: node run-atto-tests.mjs DIRECTORY');
  process.exit(2);
}
let failed = 0;
const tests = JSON.parse(readFileSync(join(first, 'tests.json'), 'utf8'));
for (const test of tests) {
  const run = spawnSync(process.execPath, [fileURLToPath(import.meta.url), '--one', join(first, test.program)],
    { encoding: 'utf8', timeout: 10_000 });
  const passed = run.status === 0;
  if (!passed) failed += 1;
  console.log(`${passed ? 'pass' : 'FAIL'}  ${test.name}${passed ? '' : `  (line ${test.line})`}`);
  if (run.error) console.log(`      ${run.error.code === 'ETIMEDOUT' ? 'did not end in 10 seconds' : run.error.message}`);
  else if (!passed) console.log(`      ${run.stderr.split('\n').find((line) => /Error|Exception/.test(line)) ?? 'stopped with an error'}`);
}
console.log(`${tests.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
