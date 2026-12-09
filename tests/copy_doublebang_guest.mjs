// Compiles real .atto copy!! programs using native attoc and executes guest
// WebAssembly. This is a BOUNDED flat-class test, not a recursive graph proof.
import assert from 'node:assert/strict';
import { readFile, mkdtemp, rm, lstat } from 'node:fs/promises';
import { spawnSync } from 'node:child_process';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { validRejection } from './copy_guest_receipt.mjs';

const attoc = process.env.ATTOC || fileURLToPath(new URL('../target/debug/attoc', import.meta.url));
const positives = [
  '991-copy-doublebang-scalar.atto',
  '992-copy-doublebang-grouped.atto',
  '993-copy-doublebang-flat-class.atto',
  '994-copy-doublebang-two-independent-class-copies.atto',
  '995-copy-doublebang-flat-class-mixed-fields.atto',
  '996-copy-doublebang-constructor-state.atto',
  '997-copy-doublebang-private-state.atto',
  '998-copy-shallow-flat-class.atto',
  'copy-flat-exclusive-loan-roundtrip.atto',
  '999-copy-immutable-leaf.atto',
  'copy-immutable-nested-root.atto',
  '1002-copy-mutable-detachment.atto',
  '1003-copy-mutable-deep.atto',
  '1004-copy-mutable-third.atto',
  '1010-copy-lexical-release.atto',
  '1011-copy-lexical-third-release.atto',
  '1012-copy-source-recovery-on-detach.atto',
  '1020-copy-fixed-slot.atto',
  '1022-copy-tree-detach.atto',
  '1023-copy-tree-deep.atto',
  '1024-copy-tree-release.atto',
  '1030-copy-exclusive-call-detach.atto',
  '1031-copy-exclusive-call-release.atto',
];
const negatives = [
  '991-copy-doublebang-class-unproved.atto',
  '992-copy-doublebang-mut-invalid.atto',
  '996-copy-doublebang-exclusive-loan.atto',
  '997-copy-doublebang-nested-array-no-runtime.atto',
  '998-copy-shallow-exclusive-loan.atto',
  '153-copy-noncopy-class.atto',
  '999-copy-nested-handle-escape.atto',
  '1000-copy-nested-mutable-unproved.atto',
  '1001-copy-nested-write.atto',
  '1005-copy-shared-source-write.atto',
  '1006-copy-shared-copy-write.atto',
  '1007-copy-shared-third-write.atto',
  '1008-copy-mutable-control-flow.atto',
  '1009-copy-mutable-handle-escape.atto',
  '1013-copy-live-sibling-after-block.atto',
  '1014-copy-root-transfer.atto',
  '1015-copy-root-take.atto',
  '1016-copy-root-borrow.atto',
  '1017-copy-root-rebind.atto',
  '1018-copy-untracked-temp.atto',
  '1019-copy-root-call-boundary.atto',
  '1021-copy-fixed-slot-replace.atto',
  '1025-copy-tree-source-write.atto',
  '1026-copy-tree-inner-replace.atto',
  '1027-copy-tree-shared-inner-replace.atto',
  '1028-copy-tree-cycle.atto',
  '1029-copy-tree-depth.atto',
  '1032-copy-exclusive-shared-source.atto',
  '1033-copy-exclusive-shared-copy.atto',
  '1034-copy-exclusive-missing-mut.atto',
  '1035-copy-exclusive-return-escape.atto',
  '1036-copy-exclusive-nested-effect.atto',
  '1037-copy-exclusive-unproved-callee.atto',
];
const imports = {
  atto: {
    print_i64: () => { throw new Error('unexpected guest print_i64'); },
    print_bool: () => { throw new Error('unexpected guest print_bool'); },
    print_f64: () => { throw new Error('unexpected guest print_f64'); },
    print_str: () => { throw new Error('unexpected guest print_str'); },
    print_newline: () => { throw new Error('unexpected guest print_newline'); },
    actor_spawn: () => { throw new Error('unexpected guest actor_spawn'); },
    actor_send: () => { throw new Error('unexpected guest actor_send'); },
  },
};

function run(source, output) {
  return spawnSync(attoc, [source, '-o', output], {
    encoding: 'utf8', timeout: 30_000, maxBuffer: 1 << 20,
  });
}

assert.equal(new Set([...positives, ...negatives]).size, positives.length + negatives.length, 'duplicate copy fixture');
const dir = await mkdtemp(join(tmpdir(), 'atto-copy-doublebang-'));
try {
  for (const filename of positives) {
    const source = fileURLToPath(new URL('./fixtures/pass/' + filename, import.meta.url));
    const text = await readFile(source, 'utf8');
    const expected = text.match(/^\/\/ expect-exit: (\d+)$/m)?.[1];
    assert.ok(expected, filename + ': missing return-value expectation');
    const output = join(dir, filename + '.wasm');
    const result = run(source, output);
    assert.equal(result.error, undefined, filename + ': compiler process failed');
    assert.equal(result.status, 0, filename + ': compiler rejected: ' + result.stderr);
    const wasm = await readFile(output);
    assert.ok(WebAssembly.validate(wasm), filename + ': invalid guest wasm');
    const module = new WebAssembly.Module(wasm);
    for (const binding of WebAssembly.Module.imports(module)) {
      assert.equal(binding.module, 'atto', filename + ': external import');
      assert.ok(Object.hasOwn(imports.atto, binding.name), filename + ': unapproved guest import ' + binding.name);
    }
    const guest = new WebAssembly.Instance(module, imports);
    assert.equal(guest.exports.main(), BigInt(expected), filename + ': wrong guest result');
    assert.equal(guest.exports.panic_code.value, 0, filename + ': guest panic_code');
    console.log('PASS compiled guest', filename, expected);
  }
  for (const filename of negatives) {
    const source = fileURLToPath(new URL('./fixtures/fail/' + filename, import.meta.url));
    const text = await readFile(source, 'utf8');
    const expected = text.match(/^\/\/ expect-error: (E_[A-Z_]+)$/m)?.[1];
    assert.ok(expected, filename + ': missing error-code expectation');
    const output = join(dir, filename + '.wasm');
    const result = run(source, output);
    assert.equal(result.error, undefined, filename + ': compiler process failed');
    assert.equal(result.status, 1, filename + ': compiler must reject normally');
    assert.equal(result.signal, null, filename + ': compiler signal');
    await assert.rejects(lstat(output), { code: 'ENOENT' }, filename + ': rejected compiler produced output');
    assert.ok(validRejection(source, expected, result, false), filename + ': expected exact diagnostic ' + expected + ', got: ' + result.stderr);
    console.log('PASS rejected guest', filename, expected);
  }
  console.log('COPY_DEEP_GUEST_RESULT pass=' + positives.length + ' reject=' + negatives.length);
} finally {
  await rm(dir, { recursive: true, force: true });
}
