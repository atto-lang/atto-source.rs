// Executes native-compiled guests for the defer/recover/try/raise slice and
// checks exact observable traces against atto-spec
// language/defer-recover-unwind-v1.md "Mandatory conformance traces".
// Oracles are written from the specification, not captured from the compiler.
import assert from 'node:assert/strict';
import { mkdtemp, writeFile, readFile, rm } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));

const cases = [
  {name:'catch observes original message across pipeline call', src:`fnc stage(int x): int throws(Error) { defer { stdio.println("stage cleanup"); }; throw Error("original"); }
pub fnc main(): int { try { return 5 |> stage; } catch (Error e) { stdio.println(e.message); return 42; } }`, stdout:'stage cleanup\noriginal\n', value:42n},
  {name:'nested catch does not overwrite enclosing message', src:`pub fnc main(): int {
try { throw Error("outer"); } catch (Error outer) {
  stdio.println(outer.message);
  try { throw Error("inner"); } catch (Error inner) { stdio.println(inner.message); }
  stdio.println(outer.message);
  return 42;
} }`, stdout:'outer\ninner\nouter\n', value:42n},
  {name:'sequential catches have separate snapshots', src:`pub fnc main(): int {
try { throw Error("one"); } catch (Error e) { stdio.println(e.message); }
try { throw Error("two"); } catch (Error e) { stdio.println(e.message); }
return 42; }`, stdout:'one\ntwo\n', value:42n},
];
function runGuest(bytes) {
  assert.ok(WebAssembly.validate(bytes), 'invalid guest');
  const module = new WebAssembly.Module(bytes);
  for (const imp of WebAssembly.Module.imports(module)) {
    assert.equal(imp.module, 'atto');
    assert.ok(['print_i64', 'print_bool', 'print_str', 'print_newline', 'print_f64'].includes(imp.name),
      'unexpected host import ' + imp.name);
  }
  let memory;
  let stdout = '';
  const dec = new TextDecoder();
  const instance = new WebAssembly.Instance(module, { atto: {
    print_i64: v => { stdout += String(v); },
    print_bool: v => { stdout += v ? 'true' : 'false'; },
    print_f64: v => { stdout += String(v); },
    print_str: (p, n) => { stdout += dec.decode(new Uint8Array(memory.buffer, p, n)); },
    print_newline: () => { stdout += '\n'; },
  } });
  memory = instance.exports.memory;
  try {
    return { value: instance.exports.main(), stdout, panic: instance.exports.panic_code.value };
  } catch (error) {
    return { error, stdout, panic: instance.exports.panic_code.value };
  }
}

const work = await mkdtemp(join(tmpdir(), 'atto-unwind-'));
try {
  for (const [i, c] of cases.entries()) {
    const src = join(work, `case${i}.atto`);
    const out = join(work, `case${i}.wasm`);
    await writeFile(src, c.src);
    const built = spawnSync(attoc, [src, '-o', out], { encoding: 'utf8', timeout: 30_000 });
    assert.equal(built.status, 0, c.name + ': attoc failed: ' + built.stderr);
    const r = runGuest(await readFile(out));
    assert.equal(r.stdout, c.stdout, c.name + ': stdout');
    if (c.escapes) {
      // A Wasm exception carrying a private tag: never an engine trap or panic.
      assert.ok(r.error instanceof WebAssembly.Exception, c.name + ': expected escaping guest failure, got ' + r.error);
      assert.equal(r.panic, 0, c.name + ': failure must not be relabelled a panic');
    } else if (c.panic) {
      assert.ok(r.error instanceof WebAssembly.RuntimeError, c.name + ': expected engine trap');
      assert.equal(r.panic, c.panic, c.name + ': panic code');
    } else {
      assert.ok(!r.error, c.name + ': unexpected failure ' + r.error);
      assert.equal(r.value, c.value, c.name + ': return value');
      assert.equal(r.panic, 0, c.name + ': unexpected panic');
    }
    console.log('PASS unwind guest:', c.name);
  }
  const negative = [
    ['outside scope','pub fnc main(): int { try { throw Error("x"); } catch (Error e) {} stdio.println(e.message); return 42; }','E_UNBOUND'],
    ['bare error view','pub fnc main(): int { try { throw Error("x"); } catch (Error e) { stdio.println(e); } return 42; }','E_UNSUPPORTED'],
    ['shadowing','pub fnc main(): int { try { throw Error("x"); } catch (Error e) { let int e = 3; } return 42; }','E_RESERVED'],
    ['unknown property','pub fnc main(): int { try { throw Error("x"); } catch (Error e) { stdio.println(e.other); } return 42; }','E_UNBOUND'],
  ];
  for (const [name, program, code] of negative) {
    const src = join(work, 'negative.atto'), out = join(work, 'negative.wasm');
    await rm(out, { force: true });
    await writeFile(src, program);
    const built = spawnSync(attoc, [src, '-o', out], { encoding: 'utf8', timeout: 30_000 });
    assert.notEqual(built.status, 0, name);
    assert.ok(built.stderr.includes(code), name + ': ' + built.stderr);
    await assert.rejects(readFile(out), { code: 'ENOENT' });
    console.log('PASS catch negative:', name);
  }
} finally {
  await rm(work, { recursive: true, force: true });
}
