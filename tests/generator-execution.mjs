// Actual native-compiled and wasm32-host-compiled guest Wasm execution proof.
// The tests intentionally import only allowed print_* host functions; all
// generator allocate/next/close work stays inside the guest Wasm module.
import assert from 'node:assert/strict';
import { readFileSync, mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

//   node tests/generator-execution.mjs <attoc> [<atto_compiler.wasm>]
// Without the browser compiler, attoc is compared with itself.
const attoc = process.argv[2] || process.env.ATTOC || 'target/release/attoc';
const compilerWasm = process.argv[3] || process.env.ATTO_COMPILER_WASM;
const api = compilerWasm && new WebAssembly.Instance(new WebAssembly.Module(readFileSync(compilerWasm)), {}).exports;
if (api) assert.equal(api.abi_version(), 2);
const enc = new TextEncoder();
const dec = new TextDecoder('utf8', { fatal: true });

function viaWasmCompiler(source) {
  if (!api) {
    const dir = mkdtempSync(join(tmpdir(), 'atto-generator-'));
    try { writeFileSync(join(dir, 'guest.atto'), source); return viaNativeCompiler(join(dir, 'guest.atto')); }
    finally { rmSync(dir, { recursive: true }); }
  }
  const input = enc.encode(source);
  new Uint8Array(api.memory.buffer, api.input_ptr(), input.length).set(input);
  const code = api.compile(input.length);
  if (code !== 0) return { rejected: true, code: (() => {
    const data = new Uint8Array(api.memory.buffer);
    let i = api.error_ptr(); while (data[i]) i++;
    return dec.decode(data.subarray(api.error_ptr(), i)).split(':')[0];
  })() };
  return { rejected: false, wasm: new Uint8Array(
    api.memory.buffer, api.result_ptr(), api.result_length()).slice() };
}

function viaNativeCompiler(file) {
  const result = spawnSync(attoc, [file], { maxBuffer: 1 << 22 });
  if (result.status !== 0) {
    return { rejected: true, code: String(result.stderr).match(/\bE_[A-Z_]+\b/)?.[0], diagnostic: String(result.stderr).slice(0, 600) };
  }
  return { rejected: false, wasm: new Uint8Array(result.stdout) };
}

function runGuest(bytes) {
  // Construct before the generic validate assertion: engines provide an
  // exact byte offset and operand-stack reason on invalid generated code.
  const mod = new WebAssembly.Module(bytes);
  assert.ok(WebAssembly.validate(bytes), 'actual guest module must validate');
  let stdout = '';
  const atto = {
    print_i64: n => { stdout += String(n); },
    print_newline: () => { stdout += '\n'; },
    print_bool: v => { stdout += v ? 'true' : 'false'; },
    print_str: () => { throw Error('unexpected string print'); },
    print_f64: () => { throw Error('unexpected float print'); },
    actor_spawn: () => { throw Error('unexpected actor spawn'); },
    actor_send: () => { throw Error('unexpected actor send'); },
  };
  for (const imp of WebAssembly.Module.imports(mod)) {
    assert.equal(imp.module, 'atto');
    assert.ok(Object.hasOwn(atto, imp.name), 'import must be part of the guest ABI');
  }
  const instance = new WebAssembly.Instance(mod, { atto });
  const value = instance.exports.main();
  assert.equal(instance.exports.panic_code.value, 0, 'no guest trap');
  return { value, stdout };
}

for (const [name, expected, output] of [
  ['128-generator-native-yield.atto', 42n, '42\n'],
  ['129-generator-close-reuse.atto', 42n, ''],
  ['130-generator-early-return-close.atto', 42n, ''],
  ['131-generator-empty.atto', 42n, ''],
  ['132-generator-yield-star-native.atto', 10n, '10\n'],
  ['133-generator-nested-empty-yield-star.atto', 8n, ''],
  ['134-generator-delegate-break-close-reuse.atto', 168n, ''],
  ['135-generator-parameterized-original.atto', 10n, '10\n'],
  ['136-generator-parameter-bounds.atto', 6n, ''],
  ['137-generator-param-delegate-early-close.atto', 42n, ''],
  ['138-generator-max-int-boundary.atto', 42n, ''],
  ['139-generator-two-live-locals.atto', 10n, ''],
  ['140-generator-branches-and-live-locals.atto', 16n, ''],
  ['141-generator-break-continue-live.atto', 8n, ''],
  ['142-generator-multi-local-frame-reuse.atto', 42n, ''],
  ['144-generator-typed-arithmetic-yield.atto', 32n, ''],
  ['146-generator-liveness-after-yield.atto', 18n, ''],
  ['147-generator-close-scrubs-delegates.atto', 14n, ''],
]) {
  const file = join('tests/fixtures/pass', name);
  const src = readFileSync(file, 'utf8');
  const native = viaNativeCompiler(file);
  const wasmHost = viaWasmCompiler(src);
  assert.equal(native.rejected, false, name + ': native compiler emitted an error: ' + (native.diagnostic || ''));
  assert.equal(wasmHost.rejected, false, name + ': wasm-host compiler emitted an error');
  assert.deepEqual(native.wasm, wasmHost.wasm, name + ': native and wasm-host must be byte-identical');
  assert.deepEqual(runGuest(native.wasm), { value: expected, stdout: output });
  assert.deepEqual(viaWasmCompiler(src).wasm, native.wasm, 'deterministic guest bytes');
  console.log('PASS', name, 'result', String(expected), 'byte parity', native.wasm.length);
}
for (const [name, code] of [
  ['128-generator-delegation-not-yet-lowered.atto', 'E_UNSUPPORTED'],
  ['129-generator-ownership-no-discard.atto', 'E_GENERATOR_OWNERSHIP'],
  ['130-generator-scalar-iteration.atto', 'E_TYPE'],
  ['131-generator-forin-throw-not-safe.atto', 'E_UNSUPPORTED'],
  ['132-generator-delegation-cycle.atto', 'E_GENERATOR_CYCLE'],
  ['133-generator-yield-star-scalar-call.atto', 'E_TYPE'],
  ['134-generator-unsupported-loop-body.atto', 'E_UNSUPPORTED'],
  ['135-generator-unsupported-delegate-expression.atto', 'E_UNSUPPORTED'],
  ['136-generator-local-type-mismatch.atto', 'E_TYPE'],
  ['137-generator-local-reassignment-immutable.atto', 'E_IMMUTABLE'],
  ['138-generator-branch-scoped-binding.atto', 'E_UNSUPPORTED'],
  ['139-generator-duplicate-int-local.atto', 'E_DUPLICATE'],
  ['140-generator-division-effect.atto', 'E_UNSUPPORTED'],
  ['141-generator-param-immutable.atto', 'E_IMMUTABLE'],
]) {
  const file = join('tests/fixtures/fail', name);
  const src = readFileSync(file, 'utf8');
  const native = viaNativeCompiler(file);
  const wasmHost = viaWasmCompiler(src);
  assert.equal(native.rejected, true, name);
  assert.equal(wasmHost.rejected, true, name);
  assert.equal(native.code, code, name);
  assert.equal(wasmHost.code, code, name);
  console.log('PASS expected reject', name, code);
}


// Noncooperative dispatch and checked arithmetic overflow are distinct,
// deterministic guest traps. Both must pass compiler-host byte parity.
for (const [path, expectedPanic] of [
  ['tests/fixtures/panic/143-generator-dispatch-budget-trap.atto', 5],
  ['tests/fixtures/panic/145-generator-overflow-at-resumption.atto', 1],
]) {
  const source = readFileSync(path, 'utf8');
  const native = viaNativeCompiler(path);
  const browser = viaWasmCompiler(source);
  assert.equal(native.rejected, false, 'panic fixture must compile');
  assert.equal(browser.rejected, false, 'wasm-host must compile the same fixture');
  assert.deepEqual(native.wasm, browser.wasm, 'panic fixture compiler byte parity');
  const module = new WebAssembly.Module(native.wasm);
  const instance = new WebAssembly.Instance(module, { atto: {} });
  assert.throws(() => instance.exports.main(), WebAssembly.RuntimeError);
  assert.equal(instance.exports.panic_code.value, expectedPanic,
    'guest panic must preserve the expected checked error category');
  console.log('PASS expected guest Wasm panic', expectedPanic, path);
}


// Inspect the actual native guest Wasm arena after early closure and reuse.
// The two 56-byte frames start at offsets 8 and 64 (no data strings or
// other allocations in this fixture). Parent and child close exactly once;
// reuse advances each generation, and no captured/yielded payload survives.
{
  const path = 'tests/fixtures/pass/147-generator-close-scrubs-delegates.atto';
  const source = readFileSync(path, 'utf8');
  const native = viaNativeCompiler(path);
  const wasmHost = viaWasmCompiler(source);
  assert.equal(native.rejected, false, native.diagnostic || 'native compilation');
  assert.equal(wasmHost.rejected, false, 'wasm-host compilation');
  assert.deepEqual(native.wasm, wasmHost.wasm, 'lifecycle guest byte parity');
  const mod = new WebAssembly.Module(native.wasm);
  const imports = WebAssembly.Module.imports(mod);
  assert.deepEqual(imports, [], 'lifecycle test has no external guest imports');
  const instance = new WebAssembly.Instance(mod, {});
  assert.equal(instance.exports.main(), 14n);
  assert.equal(instance.exports.panic_code.value, 0);
  const view = new DataView(instance.exports.memory.buffer);
  const frameSize = 56;
  for (const offset of [8, 8 + frameSize]) {
    assert.equal(view.getUint32(offset + 8, true), 5, 'CLOSED frame');
    assert.equal(view.getUint32(offset + 12, true), 2, 'generation bumped upon reuse');
    assert.equal(view.getUint32(offset + 4, true), 0, 'closed frame cannot resume at stale PC');
    for (const slot of [16, 32, 40, 48, ...Array.from({ length: (frameSize-56)/8 }, (_, i) => 56 + 8 * i)]) {
      assert.equal(view.getBigInt64(offset + slot, true), 0n,
        'frame must be zeroized at offset ' + (offset + slot));
    }
  }
  assert.equal(view.getUint32(8 + 24, true), 8 + frameSize,
    'parent free-list next points to child exactly once');
  assert.equal(view.getUint32(8 + frameSize + 24, true), 0, 'child next is null');
  console.log('PASS nested iterator deterministic close, generation bump, and frame scrub');
}

 // A generator with two declared locals but only one live across yields
 // uses one persistent slot. Inspect adjacent simultaneous nested frames
 // separately in the existing delegation fixture; here verify the result
 // and exact scrubbed payload at the known first allocation.
{
  const path = 'tests/fixtures/pass/146-generator-liveness-after-yield.atto';
  const native = viaNativeCompiler(path);
  const browser = viaWasmCompiler(readFileSync(path,'utf8'));
  assert.equal(native.rejected,false); assert.equal(browser.rejected,false);
  assert.deepEqual(native.wasm,browser.wasm);
  const instance = new WebAssembly.Instance(new WebAssembly.Module(native.wasm),{});
  assert.equal(instance.exports.main(),18n);
  const view=new DataView(instance.exports.memory.buffer);
  assert.equal(view.getUint32(8+8,true),5);
  assert.equal(view.getBigInt64(8+56,true),0n);
  console.log('PASS compact one-slot generator output and scrub');
}

{
  const path = 'tests/fixtures/pass/148-generator-disjoint-yield-slots.atto';
  const native = viaNativeCompiler(path);
  const browser = viaWasmCompiler(readFileSync(path,'utf8'));
  assert.equal(native.rejected,false,native.diagnostic);
  assert.equal(browser.rejected,false);
  assert.deepEqual(native.wasm,browser.wasm);
  const instance = new WebAssembly.Instance(new WebAssembly.Module(native.wasm),{});
  assert.equal(instance.exports.main(),21n);
  assert.equal(instance.exports.panic_code.value,0);
  const view = new DataView(instance.exports.memory.buffer);
  // The module has a legacy 0-slot outer and a typed child with one live
  // slot. They are now in different size classes: the outer costs 56 bytes
  // and the child 64 bytes, so the two frames are 56 bytes apart.
  assert.equal(view.getUint32(8+8,true),5);
  assert.equal(view.getUint32(8+12,true),1);
  assert.equal(view.getUint32(64+8,true),5);
  assert.equal(view.getUint32(64+12,true),1);
  // Only the one-slot child has a persistent slot, and it is scrubbed.
  assert.equal(view.getBigInt64(64+56,true),0n);
  // Distinct classes have distinct free-list heads, so neither closed frame
  // links to the other.
  assert.equal(view.getUint32(8+24,true),0,'0-slot class head links to null');
  assert.equal(view.getUint32(64+24,true),0,'1-slot class head links to null');
  console.log('PASS mixed 0-slot (56B) and 1-slot (64B) classes in one module');
}

{
  // Allocation-start provenance: every frame stamps its own arena offset at
  // header+28, and checked_ptr refuses a handle that is aligned, in bounds and
  // generation-correct but points into the middle of a live or recycled frame.
  const path = 'tests/fixtures/pass/148-generator-disjoint-yield-slots.atto';
  const native = viaNativeCompiler(path);
  assert.equal(native.rejected,false,native.diagnostic);
  const instance = new WebAssembly.Instance(new WebAssembly.Module(native.wasm),{});
  assert.equal(instance.exports.main(),21n);
  const view = new DataView(instance.exports.memory.buffer);
  for (const offset of [8,64]) {
    assert.equal(view.getUint32(offset+28,true),offset,'frame stamps its own start');
  }
  // Recycle the head frame with a forged interior start word, then re-enter
  // main. The reused frame must trap instead of aliasing its own slot area.
  view.setUint32(8+28,8+56,true);
  assert.throws(() => instance.exports.main(), WebAssembly.RuntimeError,
    'forged interior frame start must trap');
  console.log('PASS allocation-start provenance rejects forged frame start');
}

{
  // Generator classes share the global section with the task runtime. Adding
  // a class shifts the task globals, so drive a suspends main through the
  // task ABI and require the correct result plus a real generator frame.
  const scratch = mkdtempSync(join(tmpdir(), 'atto-gen-task-'));
  const source = [
    'fnc *gen g(): Generator<int> {',
    '  yield 1;',
    '  yield 2;',
    '}',
    'fnc work(): int {',
    '  let s = 0;',
    '  for v in g() do s += v; done',
    '  return s;',
    '}',
    'pub suspends fnc main(): int {',
    '  return work();',
    '}',
    '',
  ].join('\n');
  const file = join(scratch, 'gen-task.atto');
  writeFileSync(file, source);
  const native = viaNativeCompiler(file);
  const browser = viaWasmCompiler(source);
  assert.equal(native.rejected, false, native.diagnostic);
  assert.equal(browser.rejected, false, 'task module rejected by wasm host');
  assert.deepEqual(native.wasm, browser.wasm, 'task module byte parity');
  const instance = new WebAssembly.Instance(new WebAssembly.Module(native.wasm), {});
  const handle = instance.exports.atto_task_main();
  assert.notEqual(handle, 0n, 'task main handle');
  assert.equal(instance.exports.atto_task_resume(handle, 0n), 0, 'finishes immediately');
  assert.equal(instance.exports.atto_task_result(handle), 3n, 'generator sum through the task ABI');
  instance.exports.atto_task_close(handle);
  assert.equal(instance.exports.panic_code.value, 0);
  const view = new DataView(instance.exports.memory.buffer);
  let frames = 0;
  for (let off = 8; off + 56 <= view.byteLength; off += 8) {
    if (view.getUint32(off, true) < 2 && view.getUint32(off + 4, true) < 4096
      && view.getUint32(off + 8, true) === 5 && view.getUint32(off + 28, true) === off) frames++;
  }
  assert.ok(frames >= 1, 'generator frame coexists with the task runtime');
  rmSync(scratch, { recursive: true, force: true });
  console.log('PASS generator classes coexist with the task ABI globals');
}

// Measured per-class frame sweep. Each class is 56 + 8*k bytes for its own
// maximum simultaneous yield-live slot count. Build one module containing a
// k-slot generator and a distinct 0-slot generator, run them sequentially so
// the 0-slot frame is allocated after the k-slot frame, then read the real
// arena offsets. The distance proves the k-slot class size on its own; a
// module-wide maximum would have made both frames identical.
{
  const scratch = mkdtempSync(join(tmpdir(), 'atto-frames-'));
  const measure = (wasm, expected) => {
    const instance = new WebAssembly.Instance(new WebAssembly.Module(wasm), { atto: {} });
    assert.equal(instance.exports.main(), BigInt(expected), 'main runs without trapping');
    const view = new DataView(instance.exports.memory.buffer);
    const offsets = [];
    // A frame is identified by its own allocation-start provenance word plus
    // a closed status and a small type id, so recycled frames (generation 2)
    // are still found.
    for (let off = 8; off + 56 <= view.byteLength; off += 8) {
      const type = view.getUint32(off, true);
      const pc = view.getUint32(off + 4, true);
      const status = view.getUint32(off + 8, true);
      const prov = view.getUint32(off + 28, true);
      if (type < 2 && pc < 4096 && status === 5 && prov === off) offsets.push(off);
    }
    return offsets;
  };
  for (const k of [0, 1, 2, 4, 8, 16]) {
    const lines = [
      'fnc *gen sized(): Generator<int> {',
      ...Array.from({ length: k }, (_, i) => `  let v${i} = 1;`),
      '  yield 1;',
      ...Array.from({ length: k }, (_, i) => `  yield v${i};`),
      '}',
      'fnc *gen probe(): Generator<int> {',
      '  yield 2;',
      '}',
      'pub fnc main(): int {',
      '  let sum = 0;',
      '  for value in sized() do sum += value; done',
      '  for value in probe() do sum += value; done',
      '  return sum;',
      '}',
      '',
    ];
    const source = lines.join('\n');
    const file = join(scratch, `live-${k}.atto`);
    writeFileSync(file, source);
    const native = viaNativeCompiler(file);
    const browser = viaWasmCompiler(source);
    assert.equal(native.rejected, false, `k=${k}: ${native.diagnostic || ''}`);
    assert.equal(browser.rejected, false, `k=${k}: wasm host rejected`);
    assert.deepEqual(native.wasm, browser.wasm, `k=${k}: compiler byte parity`);
    assert.equal(runGuest(native.wasm).value, BigInt(3 + k), `k=${k}: guest result`);
    const offsets = measure(native.wasm, 3 + k);
    assert.equal(offsets[0], 8, `k=${k}: first frame at arena offset 8`);
    if (k === 0) {
      // Both generators are the 0-slot class, so the closed frame is reused
      // in place instead of a second bump allocation.
      assert.equal(offsets.length, 1, `k=0: the shared 0-slot frame is reused`);
      console.log('PASS measured frame class 0 live slots -> 56 bytes (reused in place)');
      continue;
    }
    assert.equal(offsets.length, 2, `k=${k}: sized frame plus probe frame`);
    const stride = offsets[1] - offsets[0];
    assert.equal(stride, 56 + 8 * k, `k=${k}: measured frame class`);
    console.log(`PASS measured frame class ${k} live slots -> ${stride} bytes`);
  }
  rmSync(scratch, { recursive: true, force: true });
}
