// Mutation sensitivity for the abstract exact-length STOP theorem.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

const MODEL = new URL('../formal/CarrierStopExactLength.smt2', import.meta.url);
const EXPECTED = [...Array(6).fill('unsat'), 'sat', 'sat'];
const MUTANTS = [
  ['bound_minus_one', '(+ A m (* 2 C) 1)', '(+ A m (* 2 C) 0)', 0],
  ['bound_plus_one', '(+ A m (* 2 C) 1)', '(+ A m (* 2 C) 2)', 2],
  ['drop_precheck_weight', '(+ (* 2 q) r d o w p u)', '(+ (* 2 q) r d o w u)', 4],
  ['stuck_precheck', '(- p 1) p))', 'p p))', 4],
  ['incorrect_claim_rank', '(- R 2)', '(- R 1)', 5],
  ['drop_pending_return', '(+ (* 2 q) r d o w p u)', '(+ (* 2 q) r d o w p)', 2],
];

function solve(source) {
  const result = spawnSync('z3', ['-in', '-smt2'], {
    input: source, encoding: 'utf8', timeout: 60_000, maxBuffer: 1 << 20,
  });
  assert.ifError(result.error);
  assert.equal(result.signal, null, 'solver killed');
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, '', 'solver diagnostics');
  const out = result.stdout.replace(/\r\n/g, '\n').replace(/\n$/, '').split('\n');
  assert.equal(out.length, EXPECTED.length, 'invalid solver transcript length');
  assert.ok(out.every(x => x === 'sat' || x === 'unsat'), 'invalid solver transcript');
  return out;
}

const source = readFileSync(MODEL, 'utf8');
assert.deepEqual(solve(source), EXPECTED, 'baseline mismatch');
for (const [name, old, replacement, query] of MUTANTS) {
  assert.equal(source.split(old).length, 2, 'mutation anchor drift: ' + name);
  assert.notEqual(old, replacement);
  assert.equal(EXPECTED[query], 'unsat');
  assert.equal(solve(source.replace(old, replacement))[query], 'sat', 'undetected mutation: ' + name);
  console.log(`STOP_LENGTH_MUTANT_DETECTED ${name} query=${query + 1}`);
}
console.log('STOP_LENGTH_MUTATION_PASS 6 UNSAT 2 SAT 6 MUTANTS ABSTRACT_ONLY');
