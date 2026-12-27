// End-to-end negative and positive type-casting checks on actual Atto guest Wasm.
// This proves only statically monomorphic scalar Any, NOT general dynamic casts.
import assert from 'node:assert/strict';
import {mkdtemp, readFile, rm, stat, writeFile} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

const attoc = process.env.ATTOC || 'target/release/attoc';
const program = body => 'fnc f(Any v): int { ' + body +
  ' } pub fnc main(): int { val value: Any = 41; return f(value); }';
// The `Any` proof is static, but the signed value and guard outcome must be
// checked by executing the *compiled* guest, not merely by compiling source.
const signedInt = literal => `
  fnc classify(Any value): int {
    match value over
      on is int when value > 0 -> { return 0; }
      on is int -> { return 42; }
      on _ -> { return 0; }
    end
  }
  pub fnc main(): int {
    val value: Any = ${literal};
    if value is int && value eq ${literal} then
      return classify(value);
    fi
    return 0;
  }`;
const signedFloat = `
  fnc classify(Any value): int {
    match value over
      on is float when value < 0 -> { return 42; }
      on is float -> { return 0; }
      on _ -> { return 0; }
    end
  }
  pub fnc main(): int {
    val value: Any = -3.5;
    if value is float && value eq -3.5 then
      return classify(value);
    fi
    return 0;
  }`;
const signedMismatch = `
  fnc classify(Any value): int {
    match value over
      on is int when value > 0 -> { return 0; }
      on is int -> { return 42; }
      on _ -> { return 0; }
    end
  }
  pub fnc main(): int {
    val value: Any = -42;
    if value is int && value eq 42 then
      return 0;
    fi
    return classify(value);
  }`;
const invalidSigned = expr =>
  'fnc classify(Any value): int { return 42; } ' +
  'pub fnc main(): int { val value: Any = ' + expr + '; return classify(value); }';

const pass = [
  // Spec #242 and Rust #474 admit checked identity casts after scalar specialization.
  ['checked-as-int-identity', program('return (v as int) + 1;')],
  ['checked-as-int-negative-identity', 'fnc f(Any v): int { return (v as int) + 84; } pub fnc main(): int { val value: Any = -42; return f(value); }'],
  ['type-list-hit', program('match v over is in [string, int] -> { return v + 1; } on _ -> { return 0; } end')],
  ['type-list-miss', program('match v over is in [string, bool] -> { return 0; } is int -> { return v + 1; } end')],
  ['type-list-guard-fallback', program('match v over is in [int, string] when v > 90 -> { return 0; } on is in [bool, int] as val n -> { return n + 1; } on _ -> { return 0; } end')],
  ['type-list-singleton', program('match v over is in [int] -> { return v + 1; } end')],
  ['signed-negative-int', signedInt('-42')],
  ['signed-spaced-unary-minus', signedInt('- 42')],
  ['signed-comment-separated-minus', signedInt('-/* comment */42')],
  ['signed-not-equal-positive-42', signedMismatch],
  ['signed-negative-zero', signedInt('-0')],
  ['signed-i64-min', signedInt('-9223372036854775808')],
  ['signed-negative-binary', signedInt('-0b101010')],
  ['signed-negative-float', signedFloat],
  ['capture-when', program('match v over on is int as val n when n > 40 -> { return n + 1; } on is int -> { return 0; } on _ -> { return -1; } end')],
  ['negated-capture', program('match v over on is !string as val n when n > 40 -> { return n + 1; } on _ -> { return 0; } end')],
  ['negated-is-expression', program('if v is !string && v == 41 then return v + 1; fi return 0;')],
  ['guard-fallback', program('match v over on is int as val n when n > 90 -> { return 0; } on is int as val m -> { return m + 1; } on _ -> { return -1; } end')],
  ['negated-nonmatch', program('match v over on is !int -> { return 0; } on is int as val n -> { return n + 1; } end')],
  ['mismatch-else', program('if v is string then return 0; fi return 42;')],
  ['conditional-val-capture', program('if v is int as val n then return n + 1; fi return 0;')],
  ['conditional-negated-capture', program('if v is !string as val n then return n + 1; fi return 0;')],
  ['conditional-capture-mismatch', program('if v is string as val s then return 0; fi return v + 1;')],
  ['conditional-capture-nested', program('if v is int as val n then if n > 0 then return n + 1; fi fi return 0;')],
  ['guarded-wildcard-fallthrough', program('match v over on _ when v > 100 -> { return 0; } on is int as val n -> { return n + 1; } end')]
];
const fail = [
  ['type-list-empty', 'E_SYNTAX', program('match v over is in [] -> { return 42; } on _ -> { return 0; } end')],
  ['type-list-alias-duplicate', 'E_MATCH', program('match v over is in [string, String] -> { return 42; } on _ -> { return 0; } end')],
  ['type-list-not-a-type', 'E_UNSUPPORTED_TYPE', program('match v over is in [int, 42] -> { return 42; } on _ -> { return 0; } end')],
  ['type-list-missing-comma', 'E_SYNTAX', program('match v over is in [int string] -> { return 42; } on _ -> { return 0; } end')],
  ['type-list-covered', 'E_MATCH', program('match v over is in [int, string] -> { return 42; } is string -> { return 0; } end')],
  ['type-list-no-coverage', 'E_MATCH', program('match v over is in [string, bool] -> { return 42; } end')],
  ['signed-computation-must-remain-rejected', 'E_UNSUPPORTED_TYPE', invalidSigned('-42 + 1')],
  ['signed-parentheses-must-remain-rejected', 'E_UNSUPPORTED_TYPE', invalidSigned('-(42)')],
  ['signed-double-minus-must-remain-rejected', 'E_UNSUPPORTED_TYPE', invalidSigned('--42')],
  ['signed-bool-must-remain-rejected', 'E_UNSUPPORTED_TYPE', invalidSigned('-true')],
  ['signed-i64-underflow', 'E_INTEGER_RANGE', invalidSigned('-9223372036854775809')],
  ['signed-mutable-any-rejected', 'E_UNSUPPORTED_TYPE',
    'fnc classify(Any value): int { return 42; } pub fnc main(): int { let value: Any = -42; return classify(value); }'],
  ['missing-capture-qualifier', 'E_SYNTAX', program('match v over on is int as n -> { return n; } on _ -> { return 0; } end')],
  ['mutable-capture-not-proven', 'E_SYNTAX', program('match v over on is int as let n -> { return n; } on _ -> { return 0; } end')],
  ['unknown-runtime-type', 'E_UNSUPPORTED_TYPE', program('match v over on is Widget -> { return 0; } on _ -> { return 1; } end')],
  ['no-dynamic-any', 'E_UNSUPPORTED_TYPE', 'fnc f(Any v): int { return 42; } pub fnc main(): int { val value: Any = 40 + 1; return f(value); }'],
  ['using-is-not-cast', 'E_UNSUPPORTED', 'pub fnc main(): int { using 41 as r { return 42; } return 0; }'],
  ['unsupported-monomorphic-int-to-bool-cast', 'E_UNSUPPORTED_CAST', program('val b = v as bool; return 42;')],
  ['unsupported-monomorphic-int-to-string-cast', 'E_UNSUPPORTED_CAST', program('val s = v as string; return 42;')],
  ['conditional-capture-no-implicit-qualifier', 'E_SYNTAX', program('if v is int as n then return n; fi return 0;')],
  ['conditional-capture-no-let-substitution', 'E_SYNTAX', program('if v is int as let n then return n; fi return 0;')],
  ['conditional-capture-fresh-name', 'E_UNSUPPORTED', program('if v is int as val v then return v; fi return 0;')],
  ['conditional-capture-requires-then', 'E_SYNTAX', program('if v is int as val n { return n; } return 0;')],
  ['conditional-binder-never-escapes-fi', 'E_UNBOUND', program('if v is int as val n then val x = n + 1; fi return n;')],
  ['conditional-binder-not-in-else', 'E_UNBOUND', program('if v is string as val n then return 0; else return n; fi')],
  ['reject-shadowing-local-type-facts', 'E_UNSUPPORTED', program('if true then val v: int = 10; fi if v is int then return 42; fi return 0;')],
  ['reject-unrelated-function-param-proof', 'E_UNSUPPORTED',
    'fnc f(Any v): int { if v is int then return 42; fi return 0; } fnc g(int v): int { return v; } pub fnc main(): int { val value: Any = 41; return f(value); }'],
  ['duplicate-unconditional-positive-tag', 'E_MATCH', program('match v over on is int -> { return 42; } on is int -> { return 0; } on _ -> { return -1; } end')],
  ['duplicate-unconditional-negated-tag', 'E_MATCH', program('match v over on is !string -> { return 42; } on is !string -> { return 0; } end')],
  ['unreachable-after-unconditional-wildcard', 'E_MATCH', program('match v over on _ -> { return 42; } on is int -> { return 0; } end')],
  ['duplicate-mismatched-tag', 'E_MATCH', program('match v over on is string -> { return 0; } on is String -> { return 0; } on is int -> { return 42; } end')]
];
const noIo = () => { throw Error('unexpected host capability'); };
const imports = {atto: {
  print_i64: noIo, print_bool: noIo, print_str: noIo,
  print_newline: noIo, print_f64: noIo, actor_spawn: noIo, actor_send: noIo
}};
const work = await mkdtemp(join(tmpdir(), 'atto-type-casts-'));
try {
  for (const [name, source] of pass) {
    const src = join(work, name + '.atto');
    const output = join(work, name + '.wasm');
    await writeFile(src, source);
    const built = spawnSync(attoc, [src, '-o', output], {encoding:'utf8', timeout:30000});
    assert.equal(built.status, 0, name + ': ' + built.stderr);
    const bytes = await readFile(output);
    assert.ok(WebAssembly.validate(bytes), name + ': invalid guest Wasm');
    const mod = new WebAssembly.Module(bytes);
    for (const imp of WebAssembly.Module.imports(mod)) {
      assert.equal(imp.module, 'atto', name + ': wrong import module');
      assert.ok(Object.hasOwn(imports.atto, imp.name), name + ': unexpected host import');
    }
    const guest = new WebAssembly.Instance(mod, imports);
    assert.equal(guest.exports.main(), 42n, name + ': incorrect guest result');
    assert.equal(guest.exports.panic_code.value, 0, name + ': unexpected panic');
    console.log('PASS guest execution', name);
  }
  for (const [name, code, source] of fail) {
    const src = join(work, name + '.atto');
    const output = join(work, name + '.wasm');
    await writeFile(src, source);
    const built = spawnSync(attoc, [src, '-o', output], {encoding:'utf8', timeout:30000});
    assert.equal(built.status, 1, name + ': invalid code compiled');
    assert.ok(built.stderr.includes(code), name + ': expected ' + code + ', got ' + built.stderr);
    await assert.rejects(stat(output), {code:'ENOENT'}, name + ': rejection emitted an artifact');
    console.log('PASS fail-closed rejection', name, code);
  }
} finally {
  await rm(work, {recursive:true, force:true});
}
