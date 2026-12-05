import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

const template = readFileSync(new URL('./CarrierTopologyRanking.smt2', import.meta.url), 'utf8');
const functionStart = template.indexOf('(define-fun wrapped-rank-@@SUFFIX@@');
if (functionStart < 0) throw new Error('SMT function template marker missing');
const header = template.slice(0, functionStart);
const functionTemplate = template.slice(functionStart);
if (functionTemplate.split('@@PEER_COUNT@@').length !== 2 ||
    functionTemplate.split('@@SUFFIX@@').length !== 4) {
  throw new Error('SMT function template placeholders are not unique');
}

function instantiate(m, suffix, fnTemplate = functionTemplate) {
  return fnTemplate.replaceAll('@@PEER_COUNT@@', String(m)).replaceAll('@@SUFFIX@@', String(suffix));
}
function solve(smt, timeout = 120_000) {
  const result = spawnSync('z3', ['-smt2', '-in'], {
    input: smt,
    encoding: 'utf8',
    timeout,
    maxBuffer: 10_000_000,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error('z3 exited ' + result.status + ': ' + result.stderr + '\n' + result.stdout);
  }
  if (result.stderr.trim() !== '') throw new Error('z3 wrote to stderr: ' + result.stderr);
  const lines = result.stdout.split(/\r?\n/).map(x => x.trim()).filter(Boolean);
  if (lines.some(x => !['sat', 'unsat', 'unknown'].includes(x))) {
    throw new Error('unexpected z3 output: ' + result.stdout.slice(0, 2000));
  }
  return lines;
}

let smt = header;
let expected = 0;
for (let m = 1; m <= 511; m++) {
  const suffix = String(m);
  const local = 'tier-local-position-' + suffix;
  const global = 'global-position-' + suffix;
  smt += instantiate(m, suffix);
  const n = m + 1;

  // For every possible tier size, cyclic rotation remains in that tier.
  smt += '(push)\n';
  smt += '(assert (and (<= 0 r1) (< r1 ' + m + ')))\n';
  smt += '(assert (or (< (' + local + ' r1) 0) (>= (' + local + ' r1) ' + m + ')))\n';
  smt += '(check-sat)\n(pop)\n'; expected++;

  // For every tier size, distinct ranks cannot collide after rotation.
  smt += '(push)\n';
  smt += '(assert (and (<= 0 r1) (< r1 ' + m + ') (<= 0 r2) (< r2 ' + m + ') (distinct r1 r2)))\n';
  smt += '(assert (= (' + local + ' r1) (' + local + ' r2)))\n';
  smt += '(check-sat)\n(pop)\n'; expected++;

  // For every lane count 2..512, global fallback is in range and excludes thief.
  smt += '(push)\n';
  smt += '(assert (and (<= 0 thief) (< thief ' + n + ') (<= 0 r1) (< r1 ' + m + ')))\n';
  smt += '(assert (or (< (' + global + ' r1) 0) (>= (' + global + ' r1) ' + n + ')))\n';
  smt += '(check-sat)\n(pop)\n'; expected++;

  smt += '(push)\n';
  smt += '(assert (and (<= 0 thief) (< thief ' + n + ') (<= 0 r1) (< r1 ' + m + ')))\n';
  smt += '(assert (= (' + global + ' r1) thief))\n';
  smt += '(check-sat)\n(pop)\n'; expected++;

  // Global fallback is injective over the whole non-thief rank domain.
  smt += '(push)\n';
  smt += '(assert (and (<= 0 thief) (< thief ' + n + ') (<= 0 r1) (< r1 ' + m + ') (<= 0 r2) (< r2 ' + m + ') (distinct r1 r2)))\n';
  smt += '(assert (= (' + global + ' r1) (' + global + ' r2)))\n';
  smt += '(check-sat)\n(pop)\n'; expected++;
}

// The implementation widens i32 rotation before adding rank: prove no i64 overflow.
smt += '(push)\n';
smt += '(assert (and (<= 0 r1) (< r1 511)))\n';
smt += '(assert (or (< (+ rotation r1) (- 9223372036854775808)) (> (+ rotation r1) 9223372036854775807)))\n';
smt += '(check-sat)\n(pop)\n'; expected++;

const baseline = solve(smt);
if (baseline.length !== expected || baseline.some(x => x !== 'unsat')) {
  throw new Error('bad bounded proof transcript; expected ' + expected + ' UNSAT, got ' + baseline.length + ': ' + baseline.slice(0, 20));
}
console.log('CARRIER_TOPOLOGY_BASELINE_PASS checks=' + expected + ' all=UNSAT');

function mutantResult(name, peerCount, oldText, newText, query) {
  const base = header + instantiate(peerCount, String(peerCount));
  if (base.split(oldText).length !== 2) throw new Error('mutation target not unique: ' + name);
  const result = solve(base.replace(oldText, newText) + query);
  if (JSON.stringify(result) !== JSON.stringify(['sat'])) {
    throw new Error('mutant escaped (' + name + '): ' + JSON.stringify(result));
  }
  console.log('CARRIER_TOPOLOGY_MUTANT_DETECTED ' + name);
}

mutantResult(
  'global-self-exclusion', 1,
  '(ite (>= k thief) (+ k 1) k)', 'k',
  '(assert (= rotation 0))(assert (= thief 0))(assert (= r1 0))(assert (= (global-position-1 r1) thief))(check-sat)\n'
);
mutantResult(
  'global-wraparound', 5,
  '(mod (+ rotation r) 5)', '(+ rotation r)',
  '(assert (= rotation (- 2147483648)))(assert (= thief 0))(assert (= r1 0))(assert (or (< (global-position-5 r1) 0) (>= (global-position-5 r1) 6)))(check-sat)\n'
);
mutantResult(
  'tier-no-wrap', 5,
  '(mod (+ rotation r) 5)', '(+ rotation r)',
  '(assert (= rotation (- 2147483648)))(assert (= r1 0))(assert (or (< (tier-local-position-5 r1) 0) (>= (tier-local-position-5 r1) 5)))(check-sat)\n'
);
console.log('CARRIER_TOPOLOGY_FORMAL_PASS peer_sizes=1..511 bounded_checks=' + expected + ' mutants=3 rotations=int32');
