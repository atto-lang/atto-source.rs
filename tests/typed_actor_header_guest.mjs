// Executes real compiler-generated actor guest on a minimal trusted synthetic host.
// No production scheduler, isolation, ADT wire or CONTROL claim.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
const mod = new WebAssembly.Module(readFileSync(process.argv[2]));
const live = new Map();
let out = '', id = 0;
const host = {
  print_i64: v => { out += String(v); },
  print_newline: () => { out += '\n'; },
  actor_spawn: type => {
    const instance = new WebAssembly.Instance(mod, {atto: host});
    instance.exports.actor_init(type);
    live.set(++id, {type, instance, sequence: 0n});
    return id;
  },
  actor_send: (ref, value) => {
    const actor = live.get(ref);
    assert.ok(actor);
    actor.instance.exports.actor_receive(actor.type, value, actor.sequence++);
  }
};
assert.deepEqual(WebAssembly.Module.imports(mod).map(x => x.module + '.' + x.name).sort(),
  ['atto.actor_send','atto.actor_spawn','atto.print_i64','atto.print_newline']);
const guest = new WebAssembly.Instance(mod, {atto: host});
assert.equal(guest.exports.main(), 0n);
assert.equal(live.size, 1);
assert.equal(out, '42\n');
console.log('PASS: compiled typed direct actor header / int DATA send and receive');
