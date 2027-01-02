// Execute the actual CLI compiler's Wasm and ESM outputs from identical source.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const compiler = resolve(process.env.ATTO_COMPILER_BIN ?? 'target/debug/attoc');
const dir = mkdtempSync(join(tmpdir(), 'atto-ctor-parity-'));
const program = (fields, body, value) => `define class Pair as
${fields}
  constructor(int x, int y) {
${body}
  }
end
pub fnc main(): int {
  let Pair p = new Pair(19, 23);
  return ${value};
}
`;
// The JavaScript target has no 'throw' yet and must refuse it.
const WASM_ONLY = /E_JS_UNSUPPORTED/;
const limited = body => `define class Limit as
  pub let int seen;
  pub val int n;
  constructor(int n) {
    self.seen = 1;
    if n < 0 then throw! new Error("negative"); fi
    self.n = n;
  }
end
fnc make(int n): int { val l = new Limit(n); return l.n; }
pub fnc main(): int {
  ${body}
}
`;
// A method may refuse a call with 'throw', before or after it changed the object.
const account = body => `define class Account as
  pub let int balance;
  constructor(int start) { self.balance = start; }
  pub take_out(mut self, int n): int {
    if n > self.balance then throw! new Error("short"); fi
    self.balance = self.balance - n;
    return n;
  }
  pub check(self, int n): void {
    if n < 0 then throw! new Error("negative"); fi
  }
  pub spend(mut self, int n): int {
    self.check(n);
    return self.take_out(n);
  }
  pub change_then_throw(mut self, int n): void {
    self.balance = n;
    throw! new Error("changed");
  }
  pub first(self, Option<int> n): int { return n.unwrap(); }
  pub static fnc positive(int n): int {
    if n < 1 then throw! new Error("not positive"); fi
    return n;
  }
end
pub fnc main(): int {
  let mut Account a = new Account(50);
  ${body}
}
`;
const one = '  pub final int a;';
const two = one + '\n  pub final int b;';
// Programs in which an unwrap() is the only thing that can throw.
const only_unwrap = (members, call) => `define class Reader as
  pub val int base;
${members}
end
pub fnc main(): int {
  ${call}
}
`;
const set_base = '  constructor(int base) { self.base = base; }\n';
const cases = [
  ['positive', program(two, '    self.b = y;\n    self.a = x;\n    return;', 'p.a + p.b'), null],
  ['duplicate', program(one, '    self.a = x;\n    self.a = y;', 'p.a'), /E_INIT_ONCE/],
  ['unknown', program(one, '    self.a = z;', 'p.a'), /E_UNBOUND/],
  ['missing', program(two, '    self.a = x;', 'p.a'), /E_INIT:/],
  ['branch-then', program(two, '    if x eq 19 then self.a = x; else self.a = y; fi\n    self.b = y;', 'p.a + p.b'), null],
  ['branch-else', program(two, '    if x eq 0 then self.a = y; else self.a = x; fi\n    self.b = y;', 'p.a + p.b'), null],
  ['branch-partial', program(two, '    if x eq 19 then self.a = x; fi\n    self.b = y;', 'p.a + p.b'), /E_INIT:/],
  ['branch-repeat', program(two, '    if x eq 19 then self.a = x; fi\n    self.a = x;\n    self.b = y;', 'p.a + p.b'), /E_INIT_ONCE/],
  ['branch-read', program(two, '    if x eq 19 then self.a = x; fi\n    self.b = self.a;', 'p.a + p.b'), /E_INIT_READ/],
  ['loop-fixed', program(one, '    while x eq 19 do self.a = x; done', 'p.a'), /E_INIT_FLOW/],
  // A 'let' field needs a value before any read and may change afterwards.
  // A 'val' field, or one with no binding word, is assigned exactly once.
  ['let-rewrite', program('  pub let int a;', '    self.a = x;\n    self.a = self.a + y;', 'p.a'), null],
  ['let-loop', program('  pub let int a;', '    self.a = 4;\n    for (let i = 0; i < 2; i++) { self.a = self.a + x; }', 'p.a'), null],
  ['let-loop-only', program('  pub let int a;', '    for (let i = 0; i < 2; i++) { self.a = x; }', 'p.a'), /E_INIT:/],
  ['val-and-bare', program('  pub val int a;\n  pub int b;', '    self.b = y;\n    self.a = x;', 'p.a + p.b'), null],
  ['val-duplicate', program('  pub val int a;', '    self.a = x;\n    self.a = y;', 'p.a'), /E_INIT_ONCE/],
  ['bare-duplicate', program('  pub int a;', '    self.a = x;\n    self.a = y;', 'p.a'), /E_INIT_ONCE/],
  // This is currently an unsupported runtime operation in the browser frontend;
  // its rejection is not evidence of full typed constructor effect checking.
  ['effect', program(one, '    self.a = x;\n    rt cooperate();', 'p.a'), /E_UNSUPPORTED/],
  // A constructor may refuse its arguments with 'throw', also after it has
  // assigned some fields. The caller handles it like any other throw.
  ['throw-not-taken', limited('return new Limit(41).n + 1;'), null, WASM_ONLY],
  ['throw-caught', limited('try { return new Limit(0 - 1).n; } catch (e) { return 42; }'), null, WASM_ONLY],
  ['throw-through-call', limited('try { return make(0 - 1); } catch (e) { return 42; }'), null, WASM_ONLY],
  ['throw-runs-finally', limited(`let int x = 2;
  try {
    try { set x <- make(0 - 1); } finally { set x <- x + 30; }
  } catch (e) { set x <- x + 10; }
  return x;`), null, WASM_ONLY],
  ['throw-to-trap', limited(`match trap make(0 - 1) over
    on Ok(value) -> { return value; }
    on Err(problem) -> { return 42; }
  end`), null, WASM_ONLY],
  // Each failed construction leaves the next one unaffected.
  ['throw-in-loop', limited(`let int total = 0;
  for (let i = 0 - 2; i < 3; i++) {
    try { set total <- total + make(i) + 1; } catch (e) { set total <- total + 18; }
  }
  return total;`), null, WASM_ONLY],
  ['method-throw-not-taken', account('return a.take_out(8) + a.balance - 8;'), null, WASM_ONLY],
  ['method-throw-caught', account('try { return a.take_out(51); } catch (e) { return a.balance - 8; }'), null, WASM_ONLY],
  ['method-throw-void', account('try { a.check(0 - 1); return 1; } catch (e) { return 42; }'), null, WASM_ONLY],
  // The error passes through the calling method, which does not go on.
  ['method-throw-through-method', account('try { return a.spend(0 - 1); } catch (e) { return a.balance - 8; }'), null, WASM_ONLY],
  // A change made before the throw stays, as in a function.
  ['method-throw-keeps-changes', account('try { a.change_then_throw(42); } catch (e) { return a.balance; } return 1;'), null, WASM_ONLY],
  ['method-throw-static', account('try { return Account.positive(0); } catch (e) { return Account.positive(42); }'), null, WASM_ONLY],
  ['method-throw-runs-finally', account(`let int x = 2;
  try {
    try { set x <- a.take_out(51); } finally { set x <- x + 30; }
  } catch (e) { set x <- x + 10; }
  return x;`), null, WASM_ONLY],
  ['method-throw-to-trap', account(`match trap a.take_out(51) over
    on Ok(value) -> { return value; }
    on Err(problem) -> { return 42; }
  end`), null, WASM_ONLY],
  ['method-throw-in-loop', account(`let int failed = 0;
  for (let i = 0; i < 4; i++) {
    try { a.take_out(20); } catch (e) { set failed <- failed + 1; }
  }
  return failed * 16 + a.balance;`), null, WASM_ONLY],
  ['method-unwrap', account('return a.first(Some(42));'), null, WASM_ONLY],
  ['method-unwrap-none', account('try { return a.first(None); } catch (e) { return 42; }'), null, WASM_ONLY],
  ['only-unwrap-in-function', 'fnc first(Option<int> n): int { return n.unwrap(); }\npub fnc main(): int { return first(Some(42)); }\n', null, WASM_ONLY],
  ['only-unwrap-in-method', only_unwrap(set_base + '  pub first(self, Option<int> n): int { return n.unwrap() + self.base; }',
    'let r = new Reader(2); return r.first(Some(40));'), null, WASM_ONLY],
  ['only-unwrap-in-static-method', only_unwrap(set_base + '  pub static fnc first(Option<int> n): int { return n.unwrap(); }',
    'return Reader.first(Some(42));'), null, WASM_ONLY],
  ['only-unwrap-in-constructor', only_unwrap('  constructor(Option<int> n) { self.base = n.unwrap(); }',
    'let r = new Reader(Some(42)); return r.base;'), null, WASM_ONLY],
  ['only-unwrap-in-loop-condition', 'pub fnc main(): int {\n  val Option<int> n = Some(42);\n  let int t = 0;\n  while t < n.unwrap() do set t <- t + 1; done\n  return t;\n}\n', null, WASM_ONLY],
  ['throw-leaves-gap', program(one, '    if x < 0 then throw! new Error("negative"); fi', 'p.a'), /E_INIT:/],
  ['raise', program(one, '    self.a = x;\n    raise! new Error("escalate");', 'p.a'), /E_UNSUPPORTED/],
];
try {
  for (const [name, source, expectedError, jsRefusal] of cases) {
    const input = join(dir, name + '.atto');
    writeFileSync(input, source);
    const diagnostics = [];
    for (const [mode, args, extension] of [['wasm', [], 'wasm'], ['js', ['--emit=js'], 'mjs']]) {
      const out = join(dir, name + '.' + extension);
      const refusal = expectedError ?? (mode === 'js' ? jsRefusal : null);
      if (refusal) {
        const result = spawnSync(compiler, [...args, input, '-o', out], { encoding: 'utf8' });
        assert.ifError(result.error);
        assert.equal(result.signal, null);
        assert.notEqual(result.status, 0, name + ' ' + mode);
        assert.equal(existsSync(out), false, name + ' ' + mode);
        assert.match(result.stderr, refusal, name + ' ' + mode);
        diagnostics.push(result.stderr);
        continue;
      }
      execFileSync(compiler, [...args, input, '-o', out], { stdio: 'pipe' });
      const guest = mode === 'wasm'
        ? new WebAssembly.Instance(new WebAssembly.Module(readFileSync(out)), {}).exports
        : (await import(pathToFileURL(out).href)).instantiate().exports;
      assert.equal(guest.main(), 42n, mode);
      assert.equal(guest.panic_code.value, 0, mode);
      assert.equal(guest.main(), 42n, mode + ' repeat');
      assert.equal(guest.panic_code.value, 0, mode + ' repeat');
      console.log('CONSTRUCTOR_GUEST_EXECUTED', mode);
    }
    if (expectedError) {
      assert.equal(diagnostics[0], diagnostics[1], name + ' diagnostic parity');
      console.log('CONSTRUCTOR_REJECTED_BOTH', name);
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
