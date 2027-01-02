// Compiles the SHARED actor-per-key shard module (atto-common-source
// stdlib/core/shard_route.atto, vendored byte for byte) with attoc and runs
// the emitted Wasm against the shared vectors and a BigInt reference.
// usage: node tests/actor_shard_route_guest.mjs [path/to/attoc]
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const here = new URL('.', import.meta.url).pathname;
const attoc = resolve(process.argv[2] || join(here, '../target/release/attoc'));
const PINS = {
  'shard_route.atto': '1d2ed40845a92754f23946cf031404d60084946f108042758368cc660a5eff73',
  'shard-index-vectors-v1.json': 'f67062a5c35f230aae42750acfcf5f264fec131d8fd160b05bab2a7ae9e926fd',
};

function shared(name) {
  const bytes = readFileSync(join(here, '../contracts/v1/actor-shard', name));
  assert.equal(createHash('sha256').update(bytes).digest('hex'), PINS[name], `${name} differs from the shared copy`);
  return bytes.toString('utf8');
}

/**
 * The module text unchanged, plus an entry that prints one result per call.
 * attoc exports only main, so results come back through the print import.
 */
function evaluate(module, calls) {
  // attoc admits at most 64 KiB of source per unit.
  if (calls.length > 200) return [...evaluate(module, calls.slice(0, 200)), ...evaluate(module, calls.slice(200))];
  const dir = mkdtempSync(join(tmpdir(), 'atto-shard-'));
  try {
    const source = join(dir, 'main.atto');
    const output = join(dir, 'main.wasm');
    writeFileSync(source, `${module}\npub fnc main(): int {\n${calls.map(c => `  stdio.println(${c});\n`).join('')}  return 42;\n}\n`);
    const run = spawnSync(attoc, [source, '-o', output], { cwd: dir, encoding: 'utf8', timeout: 120000 });
    assert.equal(run.status, 0, `attoc failed: ${run.error ?? run.stderr}`);
    const results = [];
    const atto = {
      print_i64: v => { results.push(v); },
      print_bool: v => { results.push(Boolean(v)); },
      print_newline: () => {},
    };
    const { exports } = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(output)), { atto });
    assert.equal(exports.main(), 42n);
    assert.equal(results.length, calls.length, 'one result per call');
    return results;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const words = digest => Array.from({ length: 8 }, (_, i) => BigInt(`0x${digest.slice(8 * i, 8 * i + 8)}`));
const reference = (digest, count) => BigInt(`0x${digest}`) % count;
const call = c => `shard_index_v1(${c.count}, ${words(c.digest).join(', ')})`;
const firstMismatch = (module, cases) => {
  const results = evaluate(module, cases.map(call));
  return cases.find((c, i) => results[i] !== c.index);
};

const module = shared('shard_route.atto');
const { counts, vectors } = JSON.parse(shared('shard-index-vectors-v1.json'));
const cases = vectors.flatMap(v => v.indices.map((index, i) =>
  ({ digest: v.sha256, count: BigInt(counts[i]), index: BigInt(index) })));
assert.equal(cases.length, 156);
for (const c of cases) assert.equal(reference(c.digest, c.count), c.index, 'reference disagrees with vectors');

assert.equal(firstMismatch(module, cases), undefined);

const MAX = 2n ** 31n - 1n;
const edges = [1n, 2n, 255n, 256n, 65536n, 999983n, 2n ** 30n, MAX - 1n, MAX];
const random = Array.from({ length: 500 }, (_, i) => {
  // Deterministic digests: a failure reproduces from its case number.
  const digest = createHash('sha256').update(`shard-case-${i}`).digest('hex');
  const count = i % 2 ? 1n + BigInt(`0x${digest.slice(0, 8)}`) % MAX : edges[(i / 2) % edges.length];
  return { digest, count, index: reference(digest, count) };
});
assert.equal(firstMismatch(module, random), undefined);

const zeros = Array(8).fill(0n);
const rejected = [
  ...[0n, -1n, 2n ** 31n, 2n ** 63n - 1n].map(count => `shard_index_v1(${[count, ...zeros].join(', ')})`),
  ...zeros.flatMap((_, i) => [-1n, 2n ** 32n].map(bad => `shard_index_v1(${[7n, ...zeros.with(i, bad)].join(', ')})`)),
  ...['7, 0, 7', '-1, 0, 7', '0, 4294967296, 7', '0, -1, 7', '0, 0, 0'].map(args => `shard_index_fold_word_v1(${args})`),
];
evaluate(module, rejected).forEach((result, i) => assert.equal(result, -1n, rejected[i]));
assert.deepEqual(evaluate(module, ['3, 3', '2, 3', '4, 3', '0, 0'].map(args => `shard_placement_accepts(${args})`)),
  [true, false, false, false]);

// Control: a module that drops one digest bit per word must miss a vector.
const broken = module.replace('Integer.div_trunc(w, 256) & 255', 'Integer.div_trunc(w, 256) & 127');
assert.notEqual(broken, module);
assert.ok(firstMismatch(broken, cases), 'a broken module must be detected');

console.log('ATTO_SHARD_ROUTE_RS_V1 vectors=156 random=500 execution=WASM');
