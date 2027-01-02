// `Pair<V>` and `:=`: compile with attoc and run the guest.
// atto-spec language/pair-literals-and-bindings-v3.md
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm, access } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const main = body => `pub fnc main(): int { ${body} }\n`;
const tick = 'fnc tick(): int { stdio.print("T"); return 5; }\n';

// [name, source, result, text that the guest prints]
const cases = [
  // The three spellings of one declaration.
  ['short', main('const x := 5; const Pair<int> p = x; return p.key == "x" ? p.value : 99;'), 5n],
  ['expanded', main('const x = x := 5; const Pair<int> p = x; return p.key == "x" ? p.value : 99;'), 5n],
  ['factory', main('const x = Pair.of("x", 5); const Pair<int> p = x; return p.key == "x" ? p.value : 99;'), 5n],
  ['other key', main('const x = y := 5; return x.key == "y" ? x.value : 99;'), 5n],
  ['string key', main('const x = "not a name" := 5; return x.key == "not a name" ? x.value : 99;'), 5n],
  // A second let makes a new binding, as for integers.
  ['let again', main('let x := 5; let x := x.value + 1; let x = x.value * 2; return x;'), 12n],
  ['let again, other value', main('let x := "ab"; let x := x.key == "x" ? 7 : 99; return x.value;'), 7n],
  ['let over a parameter', 'fnc f(Pair<int> p): int { let p := 1; return p.value; }\n' + main('return f(a := 5);'), 1n],
  ['key called Pair', 'fnc f(Pair<int> p): int { return p.key == "Pair" ? p.value : 99; }\n' + main('return f(Pair := 5);'), 5n],
  // The older names of the two fields still read them.
  ['older names', main('const x = y := 5; return x.first == "y" ? x.second : 99;'), 5n],
  // The key is the name as written, even when a variable has that name.
  ['key is no read', main('val y = 7; val x = y := 5; return x.key == "y" ? x.value + y : 99;'), 12n],
  ['typed alias', main('const Pair<string, int> p = a := 5; return p.value;'), 5n],
  ['annotated', main('val p: Pair<int> = a := 5; return p.value;'), 5n],
  ['grouped', main('val p = (x := 5); return p.value;'), 5n],
  // Every value type.
  ['bool', main('const ready := true; return ready.value ? 42 : 0;'), 42n],
  ['string', main('const name := "Ann"; return name.value == "Ann" ? 42 : 0;'), 42n],
  ['float', main('const half := 0.5; return half.value + half.value == 1.0 ? 42 : 0;'), 42n],
  ['float from a helper', 'fnc half(float v): Pair<float> { return half := v; }\n' + main('const x := 0.5; val p = half(x.value + 1.0); return p.value == 1.5 && p.key == "half" ? 42 : 0;'), 42n],
  // `:=` binds looser than every operator.
  ['arithmetic', main('val n = 21; val x := n + n; return x.value;'), 42n],
  ['comparison', main('val n = 21; val x := n > 20 && n < 22; return x.value ? 42 : 0;'), 42n],
  ['conditional', main('val n = 21; val x := n > 20 ? 42 : 0; return x.value;'), 42n],
  ['constant arithmetic', main('const x := 40 + 2; return x.value;'), 42n],
  // The value evaluates once.
  ['once short', tick + main('val x := tick(); return x.value + x.value;'), 10n, 'T'],
  ['once expanded', tick + main('val x = x := tick(); return x.value + x.value;'), 10n, 'T'],
  ['once factory', tick + main('val x = Pair.of("x", tick()); return x.value + x.value;'), 10n, 'T'],
  // Any function, scope, parameter and return.
  ['parameter', 'fnc f(Pair<int> p, int m): int { return p.key == "x" ? p.value * m : 0; }\n'
    + main('return f(x := 21, 2);'), 42n],
  ['named parameter type', 'fnc f(p: Pair<int>): int { return p.value; }\n' + main('val x := 42; return f(x);'), 42n],
  ['return', 'fnc f(int n): Pair<int> { return total := n * 2; }\n'
    + main('val p = f(21); return p.key == "total" ? p.value : 0;'), 42n],
  ['loop', main('let sum = 0; for (let i = 0; i < 4; i++) { val x := i * 7; set sum <- sum + x.value; } return sum;'), 42n],
  ['branch', main('let r = 0; if (true) { const a := 42; set r <- a.value; } else { const a := 1; set r <- a.value; } return r;'), 42n],
  ['rebind', main('let x = a := 1; set x <- b := 42; return x.key == "b" ? x.value : 0;'), 42n],
  ['payload of a pair', main('val x := 41; val y := x.value + 1; return y.value;'), 42n],
  ['method', `define class Shop as
    pub let int total = 0;
    pub mtd add(Pair<int> item): void { self.total = self.total + item.value; }
  end
  ` + main('let mut s = new Shop(); s.add(apples := 40); s.add(pears := 2); return s.total;'), 42n],
  ['own type called Pair', `define class Pair as
    pub let int left = 0;
    constructor(int left) { self.left = left; }
  end
  ` + main('val p = new Pair(40); val x := 2; return p.left + x.value;'), 42n],
  ['computed key', 'fnc f(string k): int { val p = Pair.of(k, 42); return p.key == "run" ? p.value : 0; }\n'
    + main('return f("run");'), 42n],
];

// [name, source, diagnostic, line]
const refused = [
  ['another value type', main('let x := 0.5; set x <- y := true; return 0;'), 'E_TYPE'],
  ['variable called Pair', main('val Pair = 42; val p = Pair.of("a", 5); return 0;'), 'E_[A-Z_]+'],
  ['const twice', main('const x := 5; const x := 6; return x.value;'), 'E_DUPLICATE'],
  ['payload is not implied', main('const x := 5; const int n = x; return n;'), 'E_TYPE'],
  ['pair is not its value', main('const x := 5; return x;'), 'E_TYPE'],
  ['pair in arithmetic', main('const x := 5; return x + 1;'), 'E_TYPE'],
  ['pair as an int argument', 'fnc f(int n): int { return n; }\n' + main('const x := 5; return f(x);'), 'E_TYPE'],
  ['unbound short', main('const x := x; return 1;'), 'E_UNBOUND'],
  ['unbound expanded', main('const x = x := x; return 1;'), 'E_UNBOUND'],
  ['write key', main('let mut x = x := 5; x.key = "other"; return x.value;'), 'E_IMMUTABLE'],
  ['write value', main('let mut x = x := 5; x.value = 6; return x.value;'), 'E_IMMUTABLE'],
  ['const needs a constant', main('val n = 5; const x := n; return x.value;'), 'E_PAIR_CONSTEXPR'],
  ['const of a call', tick + main('const x := tick(); return x.value;'), 'E_PAIR_CONSTEXPR'],
  ['const of a val pair', main('val x := 5; const Pair<int> p = x; return p.value;'), 'E_PAIR_CONSTEXPR'],
  ['wrong value type', main('val Pair<bool> p = x := 5; return 1;'), 'E_TYPE'],
  ['wrong factory type', main('val p = Pair.of<bool>("x", 5); return 1;'), 'E_TYPE'],
  ['key must be a string', main('val p = Pair.of(42, 5); return 1;'), 'E_TYPE'],
  ['two type arguments', main('val Pair<int, int> p = x := 5; return 1;'), 'E_TYPE'],
  ['chain', main('val p = a := b := 5; return 1;'), 'E_PAIR_CHAIN'],
  ['duplicate', main('const x := 5; const x := 6; return x.value;'), 'E_DUPLICATE'],
  ['typed short form', main('const int x := 5; return 1;'), 'E_SYNTAX'],
  ['space in the separator', main('val x : = 5; return 1;'), 'E_SYNTAX'],
  ['no such member', main('val x := 5; return x.size;'), 'E_UNBOUND'],
  ['factory arity', main('val p = Pair.of("x"); return 1;'), 'E_ARITY'],
  ['pair of a pair', main('val p = a := (b := 5); return 1;'), 'E_UNSUPPORTED'],
];

const dir = await mkdtemp(join(tmpdir(), 'atto-pair-'));
const failures = [];
const attempt = async (name, work) => {
  try { await work(); } catch (error) { failures.push(`${name}: ${String(error.message).split('\n').slice(0, 3).join(' | ')}`); }
};
try {
  const bytes = new Map();
  for (const [i, [name, source, expected, printed = '']] of cases.entries()) await attempt(name, async () => {
    const input = join(dir, `a${i}.atto`), output = join(dir, `a${i}.wasm`);
    await writeFile(input, source);
    const result = spawnSync(attoc, [input, '-o', output], { encoding: 'utf8', timeout: 30000 });
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr.trim());
    const wasm = await readFile(output);
    bytes.set(name, wasm.toString('base64'));
    let stdout = '', memory;
    const text = (at, length) => new TextDecoder().decode(new Uint8Array(memory.buffer, Number(at), Number(length)));
    const atto = new Proxy({}, { get: (_, key) => key === 'print_str'
      ? (at, length) => { stdout += text(at, length); } : () => { throw Error(`import ${String(key)}`); } });
    const { instance } = await WebAssembly.instantiate(wasm, { atto });
    memory = instance.exports.memory;
    assert.equal(instance.exports.main(), expected);
    assert.equal(instance.exports.panic_code.value, 0);
    assert.equal(stdout, printed);
  });
  await attempt('equal modules', () => {
    for (const name of ['expanded', 'factory']) assert.equal(bytes.get(name), bytes.get('short'), `${name} differs from short`);
  });
  for (const [i, [name, source, code]] of refused.entries()) await attempt(name, async () => {
    const input = join(dir, `r${i}.atto`), output = join(dir, `r${i}.wasm`);
    await writeFile(input, source);
    const result = spawnSync(attoc, [input, '-o', output], { encoding: 'utf8', timeout: 30000 });
    assert.ifError(result.error);
    assert.ok(result.status !== 0 && result.signal === null, 'accepted');
    assert.match(result.stderr, new RegExp(`\\b${code}\\b`), result.stderr.trim());
    await assert.rejects(access(output), { code: 'ENOENT' });
  });
  for (const failure of failures) console.error('FAIL', failure);
  assert.equal(failures.length, 0, `${failures.length} pair checks failed`);
  console.log(`PASS ${cases.length} pair guests, ${refused.length} refused programs`);
} finally {
  await rm(dir, { recursive: true, force: true });
}
