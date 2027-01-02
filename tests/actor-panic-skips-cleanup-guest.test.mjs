// Native CLI -> actual Wasm. atto-spec language/defer-recover-unwind-v1.md
// "Panic cleanup scope" (decision 2026-12-27): a panic inside an actor runs
// no guest `defer` or `finally`; outside an actor it runs them.
//
// This backend meets the actor half by construction today: cleanup is only
// admitted in top-level functions (`unwind_frame` in src/check.rs), and actor
// code cannot call one that reaches cleanup (E_ISOLATION, `call_effect` in
// src/actor_stack_bound.rs). These tests pin both
// gates so lifting either one fails here first and forces the runtime rule
// (skip guest cleanup on a panic inside an actor) to be implemented with it.
// Oracles come from the spec, not from compiler output.
import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync, spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {createStateRuntime} from './browser/state-runtime.mjs';

const compiler = resolve(process.env.ATTOC || 'target/debug/attoc');
// BIG * BIG overflows. atto-spec numeric-semantics-v1 makes that an ordinary
// throw, while this backend currently traps; the assertions below hold under
// either reading, so they do not pin the trap. This backend has no explicit
// `panic` statement yet (E_UNSUPPORTED), so no construct here is a
// spec-conformant panic; the gate test above is what the panic rule relies on.
const BIG = 4611686018427387904n;

function withDir(f) {
  const dir = mkdtempSync(join(tmpdir(), 'atto-actor-panic-'));
  try { return f(dir); } finally { rmSync(dir, {recursive: true, force: true}); }
}

function reject(dir, name, src, code) {
  const input = join(dir, name + '.atto'), artifact = join(dir, name + '.wasm');
  writeFileSync(input, src);
  const r = spawnSync(compiler, [input, '-o', artifact], {encoding: 'utf8', timeout: 60000});
  assert.equal(r.error, undefined);
  assert.equal(r.signal, null);
  assert.notEqual(r.status, 0, name + ': unexpectedly compiled');
  assert.match(r.stderr, code, name + ': ' + r.stderr);
  assert.equal(existsSync(artifact), false, name + ': rejected source published an artifact');
}

function build(dir, name, src) {
  const input = join(dir, name + '.atto'), artifact = join(dir, name + '.wasm');
  writeFileSync(input, src);
  execFileSync(compiler, [input, '-o', artifact], {timeout: 60000});
  const bytes = readFileSync(artifact);
  assert.ok(WebAssembly.validate(bytes));
  return new WebAssembly.Module(bytes);
}

function host(module) {
  const output = [], actors = [];
  function instantiate() {
    const state = createStateRuntime();
    let instance;
    const atto = {
      ...state.imports,
      print_i64: v => output.push(String(v)),
      print_bool: v => output.push(v ? 'true' : 'false'),
      print_f64: v => output.push(String(v)),
      print_str: (p, n) => output.push(new TextDecoder().decode(
        new Uint8Array(instance.exports.memory.buffer, p, n))),
      print_newline: () => output.push('\n'),
      actor_spawn: type => {
        const actor = instantiate();
        actor.instance.exports.actor_init(type);
        actors.push({...actor, type, queue: []});
        return actors.length - 1;
      },
      actor_send: (ref, value) => { actors[ref].queue.push(value); },
    };
    const imports = Object.fromEntries(WebAssembly.Module.imports(module)
      .filter(i => i.module === 'atto').map(i => [i.name, atto[i.name]]));
    instance = new WebAssembly.Instance(module, {atto: imports});
    return {instance, state};
  }
  return {output, actors, main: instantiate()};
}

test('actor code cannot register guest cleanup (gate pinned by the panic rule)', () => withDir(dir => {
  for (const [name, body] of [
    ['defer', 'defer { stdio.println("cleanup"); }; stdio.println(mail.value);'],
    ['finally', 'try { stdio.println(mail.value); } finally { stdio.println("cleanup"); }'],
  ]) {
    reject(dir, 'actor-' + name, `define actor Worker as
  receive(ActorMail<int> mail): void { ${body} }
end
pub fnc main(): int { val w = spawn Worker(); w.send(1); return 0; }`, /E_UNSUPPORTED/);
  }
  // Nor can it reach a top-level function that registers cleanup.
  reject(dir, 'actor-calls-cleanup-fn', `fnc square(int v): int {
  defer { stdio.println("cleanup"); };
  return v * v;
}
define actor Worker as
  receive(ActorMail<int> mail): void { stdio.println(square(mail.value)); }
end
pub fnc main(): int { val w = spawn Worker(); w.send(1); return 0; }`, /E_ISOLATION/);
}));

test('in one module, a failing actor turn runs no guest cleanup and a failing main runs it', () => withDir(dir => {
  // main registers cleanup, so the module carries the private panic tag.
  const src = (mainTail) => `define actor Worker as
  receive(ActorMail<int> mail): void { stdio.println(mail.value * mail.value); }
end
pub fnc main(): int {
  defer { stdio.println("main defer"); };
  val w = spawn Worker();
  w.send(3);
  w.send(${BIG});
  ${mainTail}
}`;
  const h = host(build(dir, 'mixed', src('return 0;')));
  assert.equal(h.main.instance.exports.main(), 0n);
  assert.equal(h.output.join(''), 'main defer\n');
  h.output.length = 0;
  const [actor] = h.actors;
  // Control turn, then the overflowing turn: it fails with no guest output.
  actor.instance.exports.actor_receive(actor.type, actor.queue[0], 0n);
  assert.equal(h.output.join(''), '9\n');
  assert.throws(() => actor.instance.exports.actor_receive(actor.type, actor.queue[1], 1n));
  assert.equal(h.output.join(''), '9\n');

  // Outside an actor the same failure runs main's defer before escaping.
  const m = host(build(dir, 'main-panic', src(`return ${BIG} * ${BIG};`)));
  assert.throws(() => m.main.instance.exports.main());
  assert.equal(m.output.join(''), 'main defer\n');
}));
