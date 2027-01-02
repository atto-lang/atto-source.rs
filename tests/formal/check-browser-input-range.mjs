// Check exact named solver results; arithmetic proof only.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const labels = [
  'admission-equivalence', 'source-bound', 'unit-bound',
  'combined-no-wrap', 'negative-denial', 'exact-capacity-witness',
  'missing-source-bound-mutation', 'wrapping-sum-without-signed-check-mutation',
];
const expected = labels.flatMap((label, i) => [label, i < 5 ? 'unsat' : 'sat']);
const model = fileURLToPath(new URL('./browser-input-range.smt2', import.meta.url));
const output = execFileSync('z3', ['-smt2', model], { encoding: 'utf8', timeout: 30_000 });
assert.deepEqual(output.trimEnd().split('\n'), expected, 'unexpected proof transcript');
process.stdout.write(output);
console.log('BROWSER_INPUT_RANGE_ABSTRACT_PASS queries=8');
