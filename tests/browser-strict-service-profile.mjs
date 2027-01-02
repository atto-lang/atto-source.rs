import test from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';

test('actual retained strict service accepts, rejects without stale bytes, and recovers', async () => {
  assert.ok(process.env.ATTO_COMPILER_WASM);
  const {instance} = await WebAssembly.instantiate(await readFile(process.env.ATTO_COMPILER_WASM), {});
  const api = instance.exports;
  assert.equal(typeof api.compile_strict_i64, 'function');
  // Strict mode admits only typed quantity programs.
  const positive = Buffer.from('type Bounded = int where self >= 1 and self <= 42; ' +
    'pub fnc main() -> int { let Bounded x=1; while x<42 { set x <- x+1; } return x; }');
  const negative = await readFile(new URL('./fixtures/strict_aot_negative/unknown-callee.atto', import.meta.url));
  function stage(source) {
    assert.ok(source.length <= api.input_capacity());
    new Uint8Array(api.memory.buffer, api.input_ptr(), source.length).set(source);
    return source.length;
  }
  function accept() {
    assert.equal(api.compile_strict_i64(stage(positive)), 0);
    const result = new Uint8Array(api.memory.buffer, api.result_ptr(), api.result_length()).slice();
    assert.ok(WebAssembly.validate(result));
    const guest = new WebAssembly.Instance(new WebAssembly.Module(result), {});
    assert.equal(guest.exports.main(), 42n);
    return result;
  }
  const before = accept();
  for (const length of [stage(negative), -1, api.input_capacity() + 1]) {
    // Restage the negative before its own invocation; accept() overwrites INPUT.
    accept();
    stage(negative);
    assert.equal(api.compile_strict_i64(length), 1);
    assert.equal(api.result_length(), 0);
    assert.ok(api.error_line_number() > 0 && api.error_column_number() > 0);
    assert.deepEqual(accept(), before);
  }
});
