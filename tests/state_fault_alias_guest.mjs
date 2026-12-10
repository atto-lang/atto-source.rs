// Run after cargo build --release: node tests/state_fault_alias_guest.mjs
// Restricted Worker-local container guest, not full actor or cross-Worker parity.
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { tmpdir } from 'node:os';
import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import { createStateRuntime } from './browser/state-runtime.mjs';
import { assertStateTrace } from './state-trace-oracle.mjs';

const aliases = [
  'handle_state(critical-write ', 'handle_state(critical ',
  'self.handle_state(critical-write ', 'state_w(',
  'self.state_w(', 'handle_state_w(', 'self.handle_state_w(',
];
const source = (write, amount) => [
  'define state container Counter as',
  '  state { let int count: 9223372036854775806; }',
  '  pub add(int amount): int {',
  '    return ' + write + '|s| -> {',
  '      s.count = s.count + amount;',
  '      return s.count;',
  '    });',
  '  }',
  'end',
  'pub fnc main(): int {',
  '  val counter = new Counter();',
  '  stdio.println(counter.add(' + amount + '));',
  '  return 0;',
  '}',
].join('\n') + '\n';

const dir = mkdtempSync(join(tmpdir(), 'atto-state-fault-alias-'));
const compiler = resolve(process.env.ATTOC ?? 'target/release/attoc');
try {
  for (const write of aliases) for (const amount of [1, 2]) {
    const input = join(dir, 'case.atto'), output = join(dir, 'case.wasm');
    rmSync(output, {force:true});
    writeFileSync(input, source(write, amount));
    execFileSync(compiler, [input, '-o', output]);
    const events = [], printed = [];
    const runtime = createStateRuntime({onEvent:e => events.push(e)});
    const {instance} = await WebAssembly.instantiate(readFileSync(output), {atto:{
      ...runtime.imports,
      print_i64: v => { assert.equal(runtime.snapshot().active, 0); printed.push(v); },
      print_newline: () => assert.equal(runtime.snapshot().active, 0),
    }});
    const label = write + ' amount=' + amount;
    if (amount === 1) {
      assert.equal(instance.exports.main(), 0n, label);
      runtime.complete();
      assert.deepEqual(printed, [9223372036854775807n], label);
      assertStateTrace({ok:true,state:runtime.snapshot(),events},
        {claims:[[1,1]],containers:1,terminal:'complete'});
    } else {
      // Catch only the actual guest trap, not an assertion or a host failure.
      assert.throws(() => instance.exports.main(), WebAssembly.RuntimeError, label);
      assert.equal(instance.exports.panic_code.value, 1, label);
      assert.deepEqual(printed, [], label);
      // The restricted backend may leave a claim outstanding until physical
      // guest unwind. Only after main has trapped may the host retire it.
      const outstanding = runtime.snapshot().active;
      assert.ok(outstanding === 0 || outstanding === 1, label);
      runtime.abort();
      assertStateTrace({ok:false,state:runtime.snapshot(),events},
        {claims:[[1,1]],containers:1,terminal:'abort',outstanding});
      assert.throws(() => runtime.complete(), /aborted/, label);
    }
    assert.equal(runtime.snapshot().quiescent, true, label);
  }
  console.log('STATE_FAULT_ALIAS_GUEST_OK: 7 spellings x 2 boundary cases');
} finally {
  rmSync(dir, {recursive:true,force:true});
}
