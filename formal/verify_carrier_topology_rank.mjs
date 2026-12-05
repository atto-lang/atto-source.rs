import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

const modelPath = new URL('./CarrierTopologyRanking.smt2', import.meta.url);
const source = readFileSync(modelPath, 'utf8');

function solve(smt) {
  const result = spawnSync('z3', ['-smt2', '-in'], {
    input: smt,
    encoding: 'utf8',
    timeout: 30_000,
    maxBuffer: 1_000_000,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error('z3 exited ' + result.status + ': ' + result.stderr + '\n' + result.stdout);
  }
  if (result.stderr.trim() !== '') {
    throw new Error('z3 wrote to stderr: ' + result.stderr);
  }
  const lines = result.stdout.split(/\r?\n/).map(x => x.trim()).filter(Boolean);
  if (lines.some(x => !['sat', 'unsat', 'unknown'].includes(x))) {
    throw new Error('unexpected z3 output: ' + result.stdout);
  }
  return lines;
}

const pieces = source.split('(push)');
if (pieces.length !== 8) throw new Error('expected 7 proof queries, got ' + (pieces.length - 1));
const preamble = pieces[0];
const queries = pieces.slice(1).map(x => '(push)' + x);
const expected = ['unsat', 'unsat', 'unsat', 'unsat', 'unsat', 'unsat', 'sat'];
const baseline = solve(source);
if (JSON.stringify(baseline) !== JSON.stringify(expected)) {
  throw new Error('bad proof transcript: ' + JSON.stringify(baseline));
}
console.log('CARRIER_TOPOLOGY_BASELINE_PASS queries=6_UNSAT+1_SAT');

const mutations = [
  {
    name: 'global-self-exclusion',
    old: '(ite (>= k thief) (+ k 1) k)',
    replacement: 'k',
    query: 5,
  },
  {
    name: 'global-wraparound',
    old: '(mod (+ rotation r) (- n 1))',
    replacement: '(+ rotation r)',
    query: 3,
  },
  {
    name: 'tier-no-wrap',
    old: '(mod (+ rotation (- r (group-start r))) (safe-size (group-size r)))',
    replacement: '(+ rotation (- r (group-start r)))',
    query: 0,
  },
];

for (const mutation of mutations) {
  const occurrences = preamble.split(mutation.old).length - 1;
  if (occurrences !== 1) {
    throw new Error('mutation target ' + mutation.name + ' occurred ' + occurrences + ' times');
  }
  const mutant = preamble.replace(mutation.old, mutation.replacement) + queries[mutation.query];
  const result = solve(mutant);
  if (JSON.stringify(result) !== JSON.stringify(['sat'])) {
    throw new Error('mutation escaped or solver disagreed (' + mutation.name + '): ' + JSON.stringify(result));
  }
  console.log('CARRIER_TOPOLOGY_MUTANT_DETECTED ' + mutation.name);
}

console.log('CARRIER_TOPOLOGY_FORMAL_PASS queries=7 mutants=3 lanes=2..512 rotations=int32');
