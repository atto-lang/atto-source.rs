// Native CLI -> actual Wasm -> bounded host mailbox drain. Not browser
// worker scheduling or sealed-state/reply-sidecar qualification.
import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync, spawnSync} from 'node:child_process';
import {mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {createStateRuntime} from './browser/state-runtime.mjs';

const compiler = resolve(process.env.ATTOC || 'target/debug/attoc');
const original = `
define actor Worker as
  receive(ActorMail<int> mail): void {
    stdio.println(mail.value);
  }
end
pub fnc main(): int {
  val left = spawn Worker();
  val right = spawn Worker();
  left.send(40);
  right.send(7);
  left.send(2);
  return 0;
}
`;

function run(bytes) {
  assert.ok(WebAssembly.validate(bytes));
  const module = new WebAssembly.Module(bytes);
  const actors = [], output = [];
  let main;
  function instantiate(inActor) {
    const state = createStateRuntime();
    const atto = {
      ...state.imports,
      print_i64: value => output.push(String(value)),
      print_newline: () => output.push('\n'),
      actor_spawn: type => {
        assert.equal(inActor, false);
        assert.equal(type, 0);
        assert.ok(actors.length < 2);
        const actor = instantiate(true);
        actor.instance.exports.actor_init(type);
        actors.push({...actor, type, queue: []});
        return actors.length - 1;
      },
      actor_send: (ref, value) => {
        assert.equal(inActor, false);
        assert.ok(actors[ref]);
        assert.equal(typeof value, 'bigint');
        assert.ok(actors[ref].queue.length < 2);
        actors[ref].queue.push(value);
      },
    };
    const instance = new WebAssembly.Instance(module, {atto});
    return {instance, state};
  }
  main = instantiate(false);
  assert.equal(main.instance.exports.main(), 0n);
  main.state.complete();
  assert.equal(actors.length, 2);
  assert.deepEqual(actors.map(a => a.queue), [[40n, 2n], [7n]]);
  assert.deepEqual(output, [], 'admission is not processing');
  assert.equal(new Set([main, ...actors].map(a => a.instance.exports.memory)).size, 3);
  let turns = 0;
  for (const actor of actors) {
    for (const [i, value] of actor.queue.entries()) {
      actor.instance.exports.actor_receive(actor.type, value, BigInt(i));
      turns++;
    }
    actor.state.complete();
    assert.equal(actor.instance.exports.panic_code.value, 0);
  }
  assert.equal(turns, 3);
  return output.join('');
}

test('bare and mtd receive compile and drain identical guest mailboxes', () => {
  const dir = mkdtempSync(join(tmpdir(), 'atto-receive-mtd-'));
  try {
    function build(name, src) {
      const input = join(dir, name + '.atto'), artifact = join(dir, name + '.wasm');
      writeFileSync(input, src);
      execFileSync(compiler, [input, '-o', artifact], {timeout:60000});
      return readFileSync(artifact);
    }
    const marked = original.replace('receive(ActorMail', 'mtd receive(ActorMail');
    const bareBytes = build('bare', original), markedBytes = build('marked', marked);
    assert.deepEqual(markedBytes, bareBytes);
    for (const bytes of [bareBytes, markedBytes]) assert.equal(run(bytes), '40\n2\n7\n');
    // Independent control: an observable source change must change execution.
    const mutated = build('mutant', marked.replace('println(mail.value)', 'println(mail.value + 1)'));
    assert.notDeepEqual(mutated, markedBytes);
    assert.equal(run(mutated), '41\n3\n8\n');
    const input = join(dir, 'forged.atto'), artifact = join(dir, 'forged.wasm');
    writeFileSync(input, marked.replace('mtd receive', 'pub mtd receive'));
    const denied = spawnSync(compiler, [input, '-o', artifact], {encoding:'utf8', timeout:60000});
    assert.equal(denied.error, undefined);
    assert.equal(denied.signal, null);
    assert.notEqual(denied.status, 0);
    assert.match(denied.stderr, /E_ACTOR/);
    assert.equal(existsSync(artifact), false);
  } finally { rmSync(dir, {recursive:true, force:true}); }
});
