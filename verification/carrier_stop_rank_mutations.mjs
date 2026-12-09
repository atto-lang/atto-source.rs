// Mutation sensitivity for the abstract STOP quiescence ranking theorem.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

const MODEL = new URL('../formal/CarrierStopQuiescenceRank.smt2', import.meta.url);
const EXPECTED = [...Array(10).fill('unsat'), ...Array(7).fill('sat')];
const MUTANTS = [
  ['claim_without_precheck', '(and (> (q s) 0) (> (p s) 0) (= t (claim s)))', '(and (> (q s) 0) (= t (claim s)))', 0],
  ['remove_empty_queue', '(and (> (q s) 0) (= t (remove-other s)))', '(= t (remove-other s))', 0],
  ['settle_without_receipt', '(and (> (d s) 0) (= t (settle-own s)))', '(= t (settle-own s))', 0],
  ['exit_busy_worker', '(and (> (w s) (+ (r s) (p s))) (= t (exit s)))', '(and (> (w s) 0) (= t (exit s)))', 0],
  ['return_with_debt', '(and (not (returned s)) (= (q s) 0) (= (d s) 0) (= t (return-own s)))', '(and (not (returned s)) (= (q s) 0) (= t (return-own s)))', 0],
  ['return_with_queue', '(and (not (returned s)) (= (q s) 0) (= (d s) 0) (= t (return-own s)))', '(and (not (returned s)) (= (d s) 0) (= t (return-own s)))', 0],
  ['underweight_queue_rank', '(* 2 (q s))', '(q s)', 2],
  ['disabled_progress_choice', '(ite (> (q s) 0) (remove-own s)', '(ite (> (q s) 0) (settle-own s)', 7],
  ['double_settle_at_zero', '(and (> (d s) 0) (= t (settle-own s)))', '(and (>= (d s) 0) (= t (settle-own s)))', 0],
  ['exit_with_precheck', '(and (> (w s) (+ (r s) (p s))) (= t (exit s)))', '(and (> (w s) (r s)) (= t (exit s)))', 0],
  ['rank_ignores_return', '(p s) (ite (returned s) 0 1)))', '(p s)))', 2],
  ['physical_ignores_peer', '(define-fun physical ((s S)) Bool (= (+ (q s) (r s) (d s) (o s) (w s) (p s)) 0))', '(define-fun physical ((s S)) Bool (= (+ (q s) (r s) (d s) (w s) (p s)) 0))', 3],
  ['choose_exit_before_abandon', '(ite (> (p s) 0) (abandon s)', '(ite (> (p s) 0) (exit s)', 7],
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
  console.log(`STOP_RANK_MUTANT_DETECTED ${name} query=${query + 1}`);
}
console.log('STOP_RANK_MUTATION_PASS 10 UNSAT 7 SAT 13 MUTANTS ABSTRACT_ONLY');
