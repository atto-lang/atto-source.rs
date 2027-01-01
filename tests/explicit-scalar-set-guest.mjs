// Native attoc and actual wasm32 Rust compiler must produce identical guests.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const cli = process.env.ATTO_RUST_NATIVE_CLI || 'target/release/attoc';
const compiler = process.env.ATTO_RUST_WASM_COMPILER ||
  'target/wasm32-unknown-unknown/release/atto_compiler.wasm';
const api = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(compiler)), {}).exports;
assert.equal(api.abi_version(), 2);
const tmp = mkdtempSync(join(tmpdir(), 'atto-explicit-set-'));
const source = body => 'pub fnc main(): int { ' + body + ' }\n';
const positives = [
  ['post-increment', 'let mut x = 10; let y = set x++; return y * 100 + x;', 1011n],
  ['pre-increment', 'let mut x = 10; let y = set ++x; return y * 100 + x;', 1111n],
  ['post-decrement', 'let mut x = 10; let y = set x--; return y * 100 + x;', 1009n],
  ['pre-decrement', 'let mut x = 10; let y = set --x; return y * 100 + x;', 909n],
  ['compound-add', 'let mut x = 10; let y = set x += 5; return y * 100 + x;', 1515n],
  ['compound-sub', 'let mut x = 10; let y = set x -= 5; return y * 100 + x;', 505n],
  ['compound-mul', 'let mut x = 7; let y = set x *= 2; return y * 100 + x;', 1414n],
  ['arrow', 'let mut x = 10; let y = set x <- 14; return y * 100 + x;', 1414n],
  ['arrow-self', 'let mut x = 10; let y = set x <- x + 1; return y * 100 + x;', 1111n],
  ['explicit-equals', 'let mut x = 10; let y = set x = 14; return y * 100 + x;', 1414n],
  ['discarded', 'let mut x = 0; set x++; set x += 1; set x <- x + 1; return x;', 3n],
  ['loop', 'let mut x = 0; for (let i = 0; i < 3; set i++) { set x += 14; } return x;', 42n],
  ['shadow', 'let mut x = 10; let x = set x++; return x;', 10n],
  ['direct-return', 'let mut x = 42; return set x++;', 42n],
  ['compound-self', 'let mut x = 21; let y = set x += x; return y * 100 + x;', 4242n],
  // A standalone set reinitializes a moved local; consuming its value does not.
  ['moved-reinitialized', 'let mut x = 1; val old = take! x; set x <- 42; return x;', 42n],
  ['legacy-assignment', 'let x = 41; x += 1; return x;', 42n],
  ['nested-multiply', 'let mut x = 10; let y = (set x++) * 2; return y * 100 + x;', 2011n],
  ['nested-postfix-pair', 'let mut x = 10; let y = (set x++) * 100 + (set x++); return y * 100 + x;', 101112n],
  ['nested-prefix-postfix', 'let mut x = 10; let y = (set ++x) * 100 + (set x--); return y * 100 + x;', 111110n],
  ['capture-left-read', 'let mut x = 10; let y = x * 100 + (set ++x); return y * 100 + x;', 101111n],
  ['lazy-untaken', 'let mut x = 10; let y = true ? 42 : (set x++); return y * 100 + x;', 4210n],
  ['lazy-taken', 'let mut x = 10; let y = false ? 42 : (set x++); return y * 100 + x;', 1011n],
  ['mutating-condition', 'let mut x = 10; let y = ((set x++) eq 10) ? (set ++x) : 0; return y * 100 + x;', 1212n],
  ['nested-assign', 'let mut x = 10; let y = (set x += 2) + (set x <- 5); return y * 100 + x;', 1705n],
  ['nested-return', 'let mut x = 10; return (set x++) * 100 + (set x++);', 1011n],
  ['nested-return-lazy', 'let mut x = 10; return true ? 42 : (set x++);', 42n],
  ['nested-return-read-after', 'let mut x = 10; return (set x++) * 100 + x;', 1011n],
];
// A method that writes its object, once per way to write the receiver or the set.
const counter = method => 'define class Counter as let int count = 9; ' + method +
  ' bump(): void { set self.count++; return; } pub read(): int { return self.count; } end ' +
  'pub fnc main(): int { let mut c = new Counter(); let r = c.hit(4); return r * 100 + c.read(); }\n';
const fields = [
  ['field-arrow', 'pub hit(int n): int { set self.count <- n; return 1; }', 104n],
  ['field-compound', 'pub hit(int n): int { set self.count -= n; return self.count; }', 505n],
  ['field-loop', 'pub hit(mut self, int n): int { for (let i = 0; i < n; i++) { set self.count += i; } return 2; }', 215n],
  ['field-renamed-receiver', 'pub hit(mut this)(int n): int { this.count = this.count * n; return n; }', 436n],
  ['field-through-a-method', 'pub hit(int n): int { self.bump(); self.bump(); return n; }', 411n],
];
const negatives = [
  ['fixed', 'const x = 10; let y = set x++; return y;', 'E_IMMUTABLE'],
  ['fixed-statement', 'val x = 10; set x += 1; return x;', 'E_IMMUTABLE'],
  ['missing', 'let y = set missing++; return y;', 'E_UNBOUND'],
  ['bool', 'let mut x = true; let y = set x++; return y;', 'E_TYPE'],
  ['float', 'let mut x = 1.5; let y = set x += 1; return 0;', 'E_TYPE'],
  ['rhs-bool', 'let mut x = 1; let y = set x *= true; return y;', 'E_TYPE'],
  ['moved-arrow', 'let mut x = 1; val old = take! x; let y = set x <- 2; return y;', 'E_MOVED'],
  ['rhs-moves-target', 'let mut x = 1; let y = set x <- take! x; return y;', 'E_MOVED'],
  ['arrow-bool', 'let mut x = true; let y = set x <- 1; return y;', 'E_TYPE'],
  // `/` on two ints gives a double, which an int cannot hold.
  ['int-divided', 'let mut x = 15; let y = set x /= 2; return y;', 'E_TYPE'],
  ['int-divided-by-a-local', 'let mut x = 10; let d = 2; let y = set x /= d; return y;', 'E_TYPE'],
  ['bare-postfix', 'let mut x = 10; let y = x++; return y;', null],
  ['bare-prefix', 'let mut x = 10; let y = ++x; return y;', null],
  ['spaced-operator', 'let mut x = 10; set x - = 1; return x;', null],
  ['unsupported-field', 'let mut x = 10; set x.field++; return x;', null],
  ['unsupported-index', 'let mut x = 10; set x[0]++; return x;', null],
  ['nested-fixed', 'const x = 10; let y = true ? 42 : (set x++); return y;', 'E_IMMUTABLE'],
  ['nested-owned-rhs', 'let mut x = 10; let y = (set x <- take! x) + 1; return y;', null],
  ['nested-update-rhs', 'let mut x = 10; let y = (set x += (set x++)) + 1; return y;', null],
  ['nested-bool-arithmetic', 'let mut x = 10; let y = true + (set x++); return y;', 'E_TYPE'],
  ['nested-return-fixed', 'const x = 10; return (set x++) + 1;', 'E_IMMUTABLE'],
  ['nested-call-rhs', 'let mut x = 10; let y = (set x <- missing()) + 1; return y;', null],
  ['unlexable-temp', 'let $atto_set_value_1 = 5; return 0;', null],
];
const failures = [
  ['overflow-post', 'let mut x = 9223372036854775807; let y = set x++; return y;'],
  ['overflow-pre', 'let mut x = -9223372036854775808; let y = set --x; return y;'],
  ['overflow-compound', 'let mut x = 9223372036854775807; let y = set x += 1; return y;'],
  ['nested-overflow-first', 'let mut x = 9223372036854775807; let y = (set x++) + (set x--); return y;'],
  ['nested-overflow-after-write', 'let mut x = 9223372036854775806; let y = (set ++x) + (set x++); return y;'],
];
function browserCompile(s) {
  const bytes = Buffer.from(s);
  assert.ok(bytes.length <= api.input_capacity());
  new Uint8Array(api.memory.buffer, api.input_ptr(), bytes.length).set(bytes);
  const rc = api.compile(bytes.length);
  if (rc !== 0) {
    assert.equal(api.result_length(), 0, 'failed browser compile emitted bytes');
    const mem = new Uint8Array(api.memory.buffer);
    const start = api.error_ptr();
    let end = start;
    while (end < mem.length && end < start + 4096 && mem[end] !== 0) end++;
    return { ok: false, diagnostic: new TextDecoder().decode(mem.subarray(start, end)) };
  }
  return { ok: true, wasm: Buffer.from(new Uint8Array(api.memory.buffer, api.result_ptr(), api.result_length())) };
}
function nativeCompile(id, s) {
  const path = join(tmp, id + '.atto'), out = join(tmp, id + '.wasm');
  writeFileSync(path, s);
  const result = spawnSync(cli, [path, '-o', out], {encoding:'utf8', timeout:30000});
  assert.ifError(result.error);
  assert.equal(result.signal, null, id);
  if (result.status !== 0) {
    assert.equal(result.status, 1, result.stderr);
    assert.equal(existsSync(out), false, 'failed native compile emitted artifact');
    return {ok:false, diagnostic:result.stderr};
  }
  return {ok:true, wasm:readFileSync(out)};
}
function compiled(id, body, s = source(body)) {
  const n = nativeCompile(id, s), b = browserCompile(s);
  assert.equal(n.ok, true, id + ': ' + n.diagnostic);
  assert.equal(b.ok, true, id + ': ' + b.diagnostic);
  assert.deepEqual(n.wasm, b.wasm, id + ': compiler output differs');
  assert.ok(WebAssembly.validate(n.wasm), id);
  const mod = new WebAssembly.Module(n.wasm);
  assert.deepEqual(WebAssembly.Module.imports(mod), [], id);
  return new WebAssembly.Instance(mod, {}).exports;
}
try {
  for (const [id, body, expected] of positives) {
    const e = compiled(id, body);
    assert.equal(e.main(), expected, id);
    assert.equal(e.panic_code.value, 0, id);
  }
  for (const [id, method, expected] of fields) {
    assert.equal(compiled(id, '', counter(method)).main(), expected, id);
  }
  for (const [id, body, code] of negatives) {
    const s = source(body), n = nativeCompile(id, s), b = browserCompile(s);
    assert.equal(n.ok, false, id);
    assert.equal(b.ok, false, id);
    assert.ok(n.diagnostic.trim() && b.diagnostic.trim(), id);
    if (code) {
      assert.ok(n.diagnostic.includes(code), id + ': ' + n.diagnostic);
      assert.ok(b.diagnostic.includes(code), id + ': ' + b.diagnostic);
    }
  }
  for (const [id, body] of failures) {
    const e = compiled(id, body);
    assert.throws(() => e.main(), WebAssembly.RuntimeError, id);
    assert.equal(e.panic_code.value, 1, id + ': checked overflow must not return a value');
  }
  const recovered = compiled('recovery', 'return 42;');
  assert.equal(recovered.main(), 42n);
  console.log('PASS', positives.length + fields.length, 'guest value controls;', negatives.length,
    'source denials;', failures.length, 'checked overflow traps; compiler recovery');
} finally {
  rmSync(tmp, {recursive:true, force:true});
}
