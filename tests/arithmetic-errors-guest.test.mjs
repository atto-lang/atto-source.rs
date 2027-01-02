// Failed integer arithmetic is an ordinary guest error, not a panic
// (atto-spec decisions/2026-12-22-arithmetic.md): catch, trap and recover
// handle it, and cleanup runs. Escaping a cleanup it becomes a panic
// (language/defer-recover-unwind-v1.md, extended callback target). Uncaught,
// it still ends in the documented trap and panic code.
// Expected traces are written from the specification.
import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const MAX = '9223372036854775807';
const OPS = `fnc add(int a, int b): int { return a + b; }
fnc sub(int a, int b): int { return a - b; }
fnc mul(int a, int b): int { return a * b; }
fnc neg(int a): int { return -a; }
fnc rem(int a, int b): int { return Integer.rem(a, b); }
fnc mod(int a, int b): int { return Integer.mod(a, b); }
fnc shl(int a, int b): int { return a <<< b; }
fnc shr(int a, int b): int { return a >>> b; }
`;

function run(source) {
  const dir = mkdtempSync(join(tmpdir(), 'atto-arith-'));
  try {
    const input = join(dir, 'main.atto');
    const output = join(dir, 'main.wasm');
    writeFileSync(input, source);
    const built = spawnSync(attoc, [input, '-o', output], { encoding: 'utf8' });
    assert.equal(built.status, 0, built.stdout + built.stderr);
    const module = new WebAssembly.Module(readFileSync(output));
    let stdout = '';
    let instance;
    const atto = {
      print_i64: v => { stdout += v; },
      print_bool: v => { stdout += v ? 'true' : 'false'; },
      print_f64: v => { stdout += v; },
      print_newline: () => { stdout += '\n'; },
      print_str: (p, n) => {
        stdout += new TextDecoder().decode(new Uint8Array(instance.exports.memory.buffer, p, n));
      },
    };
    instance = new WebAssembly.Instance(module, { atto });
    const result = { value: undefined, error: undefined };
    try { result.value = instance.exports.main(); } catch (error) { result.error = error; }
    return { ...result, stdout, panic: instance.exports.panic_code.value };
  } finally { rmSync(dir, { recursive: true, force: true }); }
}

function returns(source, stdout, value = 0n) {
  const r = run(source);
  assert.equal(r.error, undefined, `${r.error} panic=${r.panic} stdout=${r.stdout}`);
  assert.deepEqual([r.stdout, r.value, r.panic], [stdout, value, 0]);
}

function traps(source, stdout, code) {
  const r = run(source);
  assert.ok(r.error instanceof WebAssembly.RuntimeError, `expected a trap, got ${r.error ?? r.value}`);
  assert.deepEqual([r.stdout, r.panic], [stdout, code]);
}

const failures = [
  ['add', `add(${MAX}, 1)`, 'ORES_I64_OVERFLOW', 1],
  ['sub', `sub(-${MAX}, 2)`, 'ORES_I64_OVERFLOW', 1],
  ['mul', `mul(${MAX}, 2)`, 'ORES_I64_OVERFLOW', 1],
  ['mul -1 * MIN', `mul(-1, sub(-${MAX}, 1))`, 'ORES_I64_OVERFLOW', 1],
  ['neg MIN', `neg(sub(-${MAX}, 1))`, 'ORES_I64_OVERFLOW', 1],
  ['rem by zero', 'rem(1, 0)', 'ORES_I64_DIVISION_BY_ZERO', 2],
  ['mod by zero', 'mod(1, 0)', 'ORES_I64_DIVISION_BY_ZERO', 2],
  ['shift by 64', 'shl(1, 64)', 'ORES_I64_SHIFT_COUNT', 8],
  ['shift by -1', 'shr(1, -1)', 'ORES_I64_SHIFT_COUNT', 8],
];

for (const [name, call, message, code] of failures) {
  test(`${name}: catch handles it and execution continues`, () => returns(`${OPS}
pub fnc main(): int {
  try { stdio.println(${call}); }
  catch (Error e) { stdio.println(e.message); }
  stdio.println(add(40, 2));
  return 0;
}`, `${message}\n42\n`));

  test(`${name}: uncaught keeps the trap and panic code`, () => {
    traps(`${OPS}\npub fnc main(): int { stdio.println(${call}); return 0; }`, '', code);
    // Same outcome when the module contains a handler that is not active.
    traps(`${OPS}
pub fnc main(): int {
  try { stdio.println(1); } catch (Error e) { stdio.println(2); }
  stdio.println(${call});
  return 0;
}`, '1\n', code);
  });
}

test('failure in the protected block itself, in a loop', () => returns(`
pub fnc main(): int {
  let int caught = 0;
  let int i = 0;
  while i < 3 {
    try { val x = ${MAX} - 1 + i; stdio.println(x); }
    catch (Error e) { set caught <- caught + 1; }
    set i <- i + 1;
  }
  return caught;
}`, `9223372036854775806\n${MAX}\n`, 1n));

test('trap gives Err, then Ok', () => returns(`${OPS}
fnc safe(int a): int {
  val Result<int, Error> r = trap add(a, 1);
  match r over
    on Ok(v) -> { return v; }
    on Err(problem) -> { return -1; }
  end
}
pub fnc main(): int { stdio.println(safe(${MAX})); stdio.println(safe(1)); return 0; }`, '-1\n2\n'));

test('finally and defers run, innermost first, before the outer catch', () => returns(`${OPS}
fnc inner(): int {
  defer { stdio.println("first registered"); };
  defer { stdio.println("second registered"); };
  try { return add(${MAX}, 1); }
  finally { stdio.println("finally"); }
}
pub fnc main(): int {
  try { return inner(); } catch (Error e) { stdio.println(e.message); }
  return 7;
}`, 'finally\nsecond registered\nfirst registered\nORES_I64_OVERFLOW\n', 7n));

test('uncaught: cleanup runs, then the documented trap', () => traps(`${OPS}
pub fnc main(): int {
  defer { stdio.println("cleanup"); };
  return add(${MAX}, 1);
}`, 'cleanup\n', 1));

test('recover handles it; an outer catch has priority over a callee recover', () => {
  const guarded = `${OPS}
fnc guarded(): int {
  recover |err, cursor| -> { stdio.println(err.message); return 42; };
  return add(${MAX}, 1);
}`;
  returns(`${guarded}\npub fnc main(): int { return guarded(); }`, 'ORES_I64_OVERFLOW\n', 42n);
  returns(`${guarded}
pub fnc main(): int {
  try { return guarded(); } catch (Error e) { stdio.println("outer"); }
  return 1;
}`, 'outer\n', 1n);
});

test('a caught failure leaves no stale panic code for a rethrow or a source throw', () => {
  traps(`${OPS}
pub fnc main(): int {
  try { return add(${MAX}, 1); } catch (Error e) { stdio.println("again"); throw e; }
}`, 'again\n', 1);
  const r = run(`${OPS}
pub fnc main(): int {
  try { stdio.println(add(${MAX}, 1)); } catch (Error e) { stdio.println("caught"); }
  throw Error("source");
}`);
  assert.ok(r.error instanceof WebAssembly.Exception, String(r.error));
  assert.deepEqual([r.stdout, r.panic], ['caught\n', 0]);
});

test('escaping a defer it is a panic: remaining defers run, no handler does', () => traps(`${OPS}
fnc work(): int {
  defer { stdio.println("older defer"); };
  defer { stdio.println(add(${MAX}, 1)); };
  return 5;
}
pub fnc main(): int {
  try { return work(); } catch (Error e) { stdio.println("UNEXPECTED catch"); }
  return 0;
}`, 'older defer\n', 1));

test('escaping a finally it is a panic', () => {
  for (const body of ['stdio.println("body");', 'throw Error("first");']) {
    traps(`${OPS}
fnc work(): void {
  try { ${body} } finally { stdio.println(rem(1, 0)); }
}
pub fnc main(): int {
  try { work(); } catch (Error e) { stdio.println("UNEXPECTED catch"); }
  return 0;
}`, body.startsWith('stdio') ? 'body\n' : '', 2);
  }
});

test('escaping a recover it is a panic, not a second recovery', () => traps(`${OPS}
fnc work(): int {
  recover |err, cursor| -> { stdio.println("UNEXPECTED older"); return 1; };
  recover |err, cursor| -> { return add(${MAX}, 1); };
  raise Error("start");
}
pub fnc main(): int { return work(); }`, '', 1));

test('handled inside a cleanup, it changes nothing', () => returns(`${OPS}
fnc safe(): void {
  try { stdio.println(add(${MAX}, 1)); } catch (Error e) { stdio.println("handled"); }
}
fnc work(): int {
  defer { safe(); };
  return 5;
}
pub fnc main(): int { return work(); }`, 'handled\n', 5n));

test('a callee recover still works inside a cleanup under an outer catch', () => returns(`${OPS}
fnc guarded(): int {
  recover |err, cursor| -> { return 42; };
  return add(${MAX}, 1);
}
fnc work(): int {
  defer { stdio.println(guarded()); };
  return 5;
}
pub fnc main(): int {
  try { return work(); } catch (Error e) { stdio.println("UNEXPECTED catch"); }
  return 0;
}`, '42\n', 5n));

test('a handler reached only through arithmetic counts for cleanup admission', () => {
  const dir = mkdtempSync(join(tmpdir(), 'atto-arith-'));
  try {
    const input = join(dir, 'main.atto');
    writeFileSync(input, `${OPS}
fnc helper(int n): void {
  try { val x = n + 1; stdio.println(x); } catch (Error e) { throw Error("escapes"); }
}
fnc work(): int {
  defer { helper(1); };
  return 5;
}
pub fnc main(): int { return work(); }`);
    const built = spawnSync(attoc, [input, '-o', join(dir, 'main.wasm')], { encoding: 'utf8' });
    assert.notEqual(built.status, 0);
    assert.match(built.stdout + built.stderr, /E_UNWIND_EFFECT/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('with cleanup but no handler, the module needs no memory', () => {
  const source = body => `fnc work(int big): int {
  defer { stdio.println(1); };
  defer (|int n| -> _ -> { stdio.println(2 <<< n); })(big);
  ${body}
}
pub fnc main(): int { defer { stdio.println(3); }; return work(${body.includes('big') ? 64 : 0}); }`;
  const dir = mkdtempSync(join(tmpdir(), 'atto-arith-'));
  try {
    writeFileSync(join(dir, 'main.atto'), source('return 7;'));
    const built = spawnSync(attoc, [join(dir, 'main.atto'), '-o', join(dir, 'main.wasm')], { encoding: 'utf8' });
    assert.equal(built.status, 0, built.stderr);
    const exports = WebAssembly.Module.exports(new WebAssembly.Module(readFileSync(join(dir, 'main.wasm'))));
    assert.ok(!exports.some(e => e.kind === 'memory'));
  } finally { rmSync(dir, { recursive: true, force: true }); }
  returns(source('return 7;'), '2\n1\n3\n', 7n);
  // The failed cleanup is a panic (8); it outranks the pending overflow (1).
  traps(source(`return ${MAX} + big;`), '1\n3\n', 8);
});

test('a critical state write releases its guard before the error leaves it', () => {
  const dir = mkdtempSync(join(tmpdir(), 'atto-arith-'));
  try {
    writeFileSync(join(dir, 'main.atto'), `define state Counter as
  state { let int count: 0; }
  pub increment(int amount): void {
    handle_state(critical |s| -> { s.count = s.count + amount; });
  }
  pub read_count(): int { return handle_state(critical-read |s| -> s.count); }
end
pub fnc main(): int {
  val c = new Counter();
  c.increment(2);
  try { c.increment(${MAX}); } catch (Error e) { stdio.println(e.message); }
  c.increment(3);
  return c.read_count();
}`);
    const built = spawnSync(attoc, [join(dir, 'main.atto'), '-o', join(dir, 'main.wasm')], { encoding: 'utf8' });
    assert.equal(built.status, 0, built.stdout + built.stderr);
    const held = new Set();
    let ticket = 0n;
    let entered = 0;
    const instance = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(join(dir, 'main.wasm'))), { atto: {
      print_str: () => {}, print_newline: () => {}, print_i64: () => {},
      state_register: () => {},
      state_enter: () => {
        assert.equal(held.size, 0, 'guard still held');
        entered += 1; ticket += 1n; held.add(ticket); return ticket;
      },
      state_leave: t => { assert.ok(held.delete(t), 'released twice'); },
    } });
    assert.equal(instance.exports.main(), 5n);
    assert.equal(held.size, 0);
    assert.ok(entered >= 3);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test('a narrow width check alone keeps the guest catch handler reachable', () => {
  for (const [type, bound, expr] of [
    ['int32', '2147483647', 'n + 1 - 1'],
    ['u8', '0', 'n - 1'],
    ['uint32', '4294967295', 'n + 1'],
  ]) {
    returns(`pub fnc main(): int {
      try { let ${type} n = ${bound}; set n <- ${expr}; return 1; }
      catch (err) { if err.message == "ORES_I64_OVERFLOW" { return 42; } }
      return 2;
    }`, '', 42n);
  }
});
