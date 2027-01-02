// A small tenant VM for the modules in tenant/: it delivers messages, starts actors, and restarts one that failed from
// the copy of its state. `node tenant.mjs FOLDER` runs the checks. The message format is written out again here, on
// its own, so that a mistake in the compiler's codec cannot agree with itself.
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { deepStrictEqual as same, ok, throws } from 'node:assert';
import { join } from 'node:path';

const PAGE = 65536, CAPACITY = 4096;
const WRONG_MESSAGE = -2, NO_ROOM = -3;

// Shapes: 'I', 'B', 'S', 'N', or [letter, ...parts].
function parse(text) {
  let at = 0;
  const one = () => {
    const letter = text[at++];
    if (text[at] !== '[') return letter;
    const parts = [];
    at += 1;
    while (text[at] !== ']') {
      if (text[at] === ',') at += 1;
      else parts.push(one());
    }
    at += 1;
    return [letter, ...parts];
  };
  return one();
}

const big = (value, size) => Array.from({ length: size }, (_, at) => Number((value >> BigInt(8 * (size - 1 - at))) & 255n));
function number(value) {
  const n = BigInt(value);
  if (n >= -32n && n < 128n) return [Number(n & 255n)];
  const bits = n >= 0n ? [8, 16, 32, 64].find(bits => n < 1n << BigInt(bits)) : [8, 16, 32, 64].find(bits => n >= -(1n << BigInt(bits - 1)));
  const form = [8, 16, 32, 64].indexOf(bits) + (n >= 0n ? 0xcc : 0xd0);
  return [form, ...big(n & ((1n << 64n) - 1n), bits / 8)];
}
function text(value) {
  const bytes = [...Buffer.from(value, 'utf8')], n = bytes.length;
  const head = n < 32 ? [0xa0 | n] : n < 256 ? [0xd9, n] : n < 65536 ? [0xda, n >> 8, n & 255] : [0xdb, ...big(BigInt(n), 4)];
  return [...head, ...bytes];
}
const list = count => count < 16 ? [0x90 | count] : count < 65536 ? [0xdc, count >> 8, count & 255] : [0xdd, ...big(BigInt(count), 4)];
function encode(shape, value) {
  switch (shape[0]) {
    case 'I': return number(value);
    case 'B': return [value ? 0xc3 : 0xc2];
    case 'S': return text(value);
    case 'N': return [0xc0];
    case 'T': return [...list(shape.length - 1), ...value.flatMap((part, at) => encode(shape[at + 1], part))];
    case 'A': return [...list(value.length), ...value.flatMap(part => encode(shape[1], part))];
    case 'O': return value === null ? list(0) : [...list(1), ...encode(shape[1], value.some)];
    case 'R': return [...list(2), ...encode('B', 'ok' in value), ...('ok' in value ? encode(shape[1], value.ok) : encode(shape[2], value.err))];
  }
}
function decode(shape, bytes) {
  let at = 0;
  const unsigned = size => { let n = 0n; while (size--) n = n << 8n | BigInt(bytes[at++]); return n; };
  const count = () => { const b = bytes[at++]; return b < 0xa0 ? b & 15 : Number(unsigned(b === 0xdc ? 2 : 4)); };
  const one = shape => {
    switch (shape[0]) {
      case 'I': {
        const b = bytes[at++];
        if (b < 128) return b;
        if (b >= 224) return b - 256;
        const size = 1 << (b & 3), n = unsigned(size);
        return Number(b < 0xd0 ? n : BigInt.asIntN(8 * size, n));
      }
      case 'B': return bytes[at++] === 0xc3;
      case 'S': {
        const b = bytes[at++], n = b < 0xc0 ? b & 31 : Number(unsigned(1 << (b - 0xd9)));
        at += n;
        return Buffer.from(bytes.slice(at - n, at)).toString('utf8');
      }
      case 'N': at += 1; return undefined;
      case 'T': count(); return shape.slice(1).map(one);
      case 'A': return Array.from({ length: count() }, () => one(shape[1]));
      case 'O': return count() ? { some: one(shape[1]) } : null;
      case 'R': count(); return one('B') ? { ok: one(shape[1]) } : { err: one(shape[2]) };
    }
  };
  const value = one(shape);
  same(at, bytes.length);
  return value;
}

class Type {
  constructor([name, schema, shape]) {
    same(schema, 'atto.type.v1.' + createHash('sha256').update(name).digest('hex'));
    this.name = name;
    this.shape = parse(shape);
    const digest = createHash('sha256').update('oreslang.actor.shape.v2/' + shape).digest();
    this.prefix = [0x94, 2, ...text(schema), 0xc4, 32, ...digest];
  }
  frame(value) { return [...this.prefix, ...encode(this.shape, value)]; }
  value(bytes) {
    same(bytes.slice(0, this.prefix.length), this.prefix);
    return decode(this.shape, bytes.slice(this.prefix.length));
  }
}

class Tenant {
  constructor(file) {
    this.module = new WebAssembly.Module(readFileSync(file));
    const [note] = WebAssembly.Module.customSections(this.module, 'atto.tenant.actors.v1');
    this.kinds = [];
    for (const line of Buffer.from(note).toString('utf8').trimEnd().split('\n')) {
      const [what, ...rest] = line.split('\t');
      const kind = this.kinds.at(-1);
      if (what === 'state_bytes') this.stateBytes = Number(rest[0]);
      else if (what === 'actor') this.kinds.push({ name: rest[0], messages: [], replies: [], fields: [], blocks: [], export: `atto_turn_${this.kinds.length}` });
      else if (what === 'state') { ok(!kind.init && !kind.messages.length); kind.state = rest[0]; }
      else if (what === 'field') kind.fields.push({ text: rest[0], forms: rest[1], literal: rest[2] === '1' });
      else if (what === 'upgrade' || what === 'downgrade') kind.blocks.push({ back: what === 'downgrade', others: [] });
      else if (what === 'other') kind.blocks.at(-1).others.push({ text: rest[0], cells: Number(rest[1]) });
      else if (what === 'init') kind.init = new Type(rest);
      else if (what === 'message') kind.messages.push(new Type(rest));
      else if (what === 'reply') kind.replies.push(new Type(rest));
      else if (what === 'main') this.kinds.push({ name: 'main', messages: [], replies: [new Type(rest)], export: 'atto_turn_main' });
      else throw new Error(what);
    }
    this.actors = [];
    this.mail = [];
    this.log = [];
  }
  spawn(kind) {
    this.actors.push({ kind, kept: null, restarts: 0, full: false, turns: 0n });
    return this.actors.length;
  }
  instance(actor) {
    // One page more than the module asks for; a message and its reply are in the last one.
    const memory = new WebAssembly.Memory({ initial: 3 });
    const read = (at, length) => [...new Uint8Array(memory.buffer, at, length)];
    const env = {
      memory,
      oreslang_vm_spawn: kind => BigInt(this.spawn(Number(kind))),
      // Test VM only. The harness supplies the exact authorized list at init.
      atto_vm_broadcast_v1: (start, bytes, at, length, output) => {
        const list = Buffer.from(read(start, bytes)).toString();
        if (list !== actor.edges) return -1;
        const frame = read(at, length);
        const ids = list.split(',').slice(0, -1).map(entry => Number(entry.split(':')[0]));
        if (ids.length > 256) return -1;
        const statuses = ids.map(id => {
          const to = this.actors[id - 1];
          if (!to) return 52;
          if (to.full) return 49;
          this.kinds[to.kind].messages[0].value(frame);
          actor.staged.push([id, frame]);
          return 48;
        });
        new Uint8Array(memory.buffer).set(statuses, output);
        return statuses.length;
      },
      atto_vm_send: (target, at, length) => {
        const to = this.actors[Number(target) - 1];
        if (!to || to.full || to.stopped) return 0;
        const message = read(at, length);
        this.log.push([to.kind, message]);
        this.mail.push([Number(target), message]);
        return 1;
      },
      atto_vm_stop: target => { this.actors[Number(target) - 1].stopped = true; return 1; },
    };
    const code = new WebAssembly.Instance(this.module, { env }).exports;
    const view = { code, memory, read };
    if (actor.kept) {
      new Uint8Array(memory.buffer).set(actor.kept, code.atto_state_at());
      code.atto_restore(actor.kept.length);
    }
    return view;
  }
  // The reply's bytes, a negative number, or 'failed'.
  turn(reference, message, capacity = CAPACITY) {
    const actor = this.actors[reference - 1];
    actor.turns += 1n;
    actor.staged = [];
    const main = this.kinds[actor.kind].name === 'main';
    const input = 2 * PAGE, output = input + PAGE / 2;
    const one = bytes => {
      const { code, memory, read } = actor.live;
      new Uint8Array(memory.buffer).set(bytes, input);
      const length = Number(code[this.kinds[actor.kind].export](input, bytes.length, output, capacity, actor.turns));
      const kept = code.atto_state_length();
      if (kept && !main) {
        ok(kept <= this.stateBytes);
        actor.kept = read(code.atto_state_at(), kept);
      }
      return length < 0 ? length : read(output, length);
    };
    try {
      if (!actor.live) {
        actor.live = this.instance(actor);
        if (!main) same(one([]), []);
      }
      const answer = one(message);
      if (Array.isArray(answer)) this.mail.push(...actor.staged);
      return answer;
    } catch (error) {
      ok(error instanceof WebAssembly.RuntimeError, error);
      actor.live = null;
      actor.restarts += 1;
      return 'failed';
    }
  }
  // Delivers what actors sent each other until nothing is left.
  settle() {
    for (let next; (next = this.mail.shift());) ok(Array.isArray(this.turn(...next)), 'a sent message failed');
  }
  ask(reference, at, value) {
    const kind = this.kinds[this.actors[reference - 1].kind];
    const answer = this.turn(reference, kind.messages[at].frame(value));
    return Array.isArray(answer) ? kind.replies[at]?.value(answer) : answer;
  }
  start(name, ...init) {
    const kind = this.kinds.findIndex(kind => kind.name === name);
    const reference = this.spawn(kind);
    if (init.length) same(this.turn(reference, this.kinds[kind].init.frame(init)), []);
    return reference;
  }
  // What was sent to actors of this kind since the last call, as values.
  sent(name) {
    const kind = this.kinds.findIndex(kind => kind.name === name);
    const sent = this.log.filter(([to]) => to === kind).map(([, message]) => message);
    this.log = this.log.filter(([to]) => to !== kind);
    return sent.map(message => {
      const type = [...this.kinds[kind].messages, this.kinds[kind].init].find(type => type && same_start(type.prefix, message));
      return type ? type.value(message) : message;
    });
  }
}
// How the state of an actor gets from one version of its kind to another: who does it, which way, and where each cell of
// the other version is for that code. Null if there is no way.
function plan(had, has) {
  // One entry for each cell of `stored`, numbered as in `list`.
  const cells = (stored, list) => stored.flatMap(field => {
    const before = list.slice(0, list.findIndex(each => each.text === field.text));
    const first = before.reduce((sum, each) => sum + (each.cells ?? each.forms.length), 0);
    return [...field.forms].map((form, at) => [form.charCodeAt(0), first + at & 255, first + at >> 8]).flat();
  });
  const names = list => list.map(field => field.text).sort().join('\n');
  const block = (kind, back, other) => kind.blocks.findIndex(each => each.back === back && names(each.others) === names(other.fields));
  let at = block(has, false, had);
  if (at >= 0) return { old: false, input: [at + 1, ...cells(had.fields, has.blocks[at].others)] };
  at = block(had, true, has);
  if (at >= 0) return { old: true, input: [at + 1, ...cells(has.fields, had.blocks[at].others)] };
  const known = (list, field) => list.some(each => each.text === field.text);
  if (!had.fields.every(field => known(has.fields, field)) || !has.fields.every(field => field.literal || known(had.fields, field))) return null;
  return { old: false, input: [0, ...cells(had.fields, has.fields)] };
}
// The state block of the actor for `to`. Runs in an instance of its own, so a failure changes nothing.
function migrated(from, to, kind, kept) {
  const { old, input } = plan(from.kinds[kind], to.kinds[kind]);
  const { code, memory, read } = (old ? from : to).instance({ kept });
  new Uint8Array(memory.buffer).set(input, 2 * PAGE);
  code[`atto_migrate_${kind}`](2 * PAGE, input.length);
  return read(code.atto_state_at(), code.atto_state_length());
}
function upgrade(vm, next, reference) {
  const actor = vm.actors[reference - 1];
  actor.kept = migrated(vm, next, actor.kind, actor.kept);
  Object.assign(vm, { module: next.module, kinds: next.kinds });
  actor.live = vm.instance(actor);
}
const same_start = (prefix, bytes) => prefix.every((byte, at) => bytes[at] === byte);

// A `Step` as the messages of store.atto have it: its number, and then the fields of every case.
function step_of(vm, name, ...values) {
  same(vm.kinds[1].messages[0].shape, ['T', 'I', 'I', 'S']);
  return { Add: by => [0, by, ''], Label: text => [1, 0, text], Raise: (by, why) => [2, by, why] }[name](...values);
}

const folder = process.argv[2];
const checks = {
  'typed broadcast stages one frame per admitted slot and drops failed turns'() {
    for (const size of [0, 3, 32, 40, 256]) {
      const vm = new Tenant(join(folder, 'broadcast.wasm'));
      const ids = Array.from({ length: size }, () => vm.start('Sink'));
      const edges = ids.map(id => id + ':0,').join('');
      const sensor = vm.start('Sensor', [0, edges]);
      vm.actors[sensor - 1].edges = edges;
      if (size === 3) vm.actors[ids[1] - 1].full = true;
      const value = size === 3 ? 7 : 6;
      same(vm.ask(sensor, 0, value), undefined);
      const frame = vm.kinds.find(k => k.name === 'Sink').messages[0].frame([0, value]);
      same(vm.mail, ids.filter(id => !vm.actors[id - 1].full).map(id => [id, frame]));
      vm.settle();
      same(vm.ask(sensor, 0, 8), 'failed');
      same(vm.mail, []);
      same(vm.ask(sensor, 0, 9), 'failed');
      same(vm.mail, []);
    }
  },
  'the frame of a known shape is the one other compilers write'() {
    // contracts/v1/design/messagepack_collection_vectors.json of atto-source.llvm, demo.TupleBoolString.v1
    const digest = createHash('sha256').update('oreslang.actor.shape.v2/T[B,S]').digest('hex');
    same(digest, 'd254b4ecd3d7964454dcdf86fd10ede585a17b3af27982a289819afdc2379ab2');
    same(Buffer.from(encode(parse('T[B,S]'), [true, 'foo'])).toString('hex'), '92c3a3666f6f');
  },

  'a request actor answers with its own type and keeps its state'() {
    const vm = new Tenant(join(folder, 'shop.wasm'));
    const cart = vm.start('Cart', 10);
    same(vm.ask(cart, 0, ['tea', 2]), [2, 12, 'tea']);
    same(vm.ask(cart, 0, ['ü', 3000]), [3, 3012, 'teaü']);
    // A failed turn changes nothing, and `init` does not run again.
    same(vm.ask(cart, 0, ['lost', -1]), 'failed');
    same(vm.ask(cart, 0, ['!', 1]), [4, 3013, 'teaü!']);
    same(vm.actors[cart - 1].restarts, 1);
  },

  'an actor with arguments waits for them'() {
    const vm = new Tenant(join(folder, 'shop.wasm'));
    const cart = vm.spawn(0), { init, messages } = vm.kinds[0];
    same(vm.turn(cart, messages[0].frame(['tea', 2])), WRONG_MESSAGE);
    same(vm.turn(cart, [0xc0]), WRONG_MESSAGE);
    same(vm.turn(cart, init.frame([1]).slice(0, -1)), WRONG_MESSAGE);
    same(vm.turn(cart, init.frame([1])), []);
    same(vm.turn(cart, init.frame([1])), WRONG_MESSAGE);
    same(vm.ask(cart, 0, ['tea', 2]), [2, 3, 'tea']);
  },

  'a reply that does not fit changes nothing'() {
    const vm = new Tenant(join(folder, 'shop.wasm'));
    const cart = vm.start('Cart', 0), add = vm.kinds[0].messages[0];
    same(vm.turn(cart, add.frame(['tea', 2]), 20), NO_ROOM);
    same(vm.ask(cart, 0, ['tea', 2]), [2, 2, 'tea']);
  },

  'memory does not grow with the number of messages'() {
    const vm = new Tenant(join(folder, 'shop.wasm'));
    const cart = vm.start('Cart', 0);
    for (let turn = 1; turn <= 3000; turn += 1) same(vm.ask(cart, 0, ['', 1])[1], turn);
    same(vm.actors[cart - 1].restarts, 0);
  },

  'every kind of value goes in and out unchanged'() {
    const vm = new Tenant(join(folder, 'echo.wasm'));
    const echo = vm.start('Echo'), type = vm.kinds[0].messages[0];
    const edges = [0, 1, 127, 128, 255, 256, 65535, 65536, 2 ** 32 - 1, 2 ** 32, -1, -32, -33, -128, -129, -32768, -32769, -(2 ** 31), -(2 ** 31) - 1];
    const long = [2n ** 63n - 1n, -(2n ** 63n), -(2n ** 31n) - 1n];
    const texts = ['', 'a', 'ß€😀', '\0', 'x'.repeat(31), 'x'.repeat(32), 'é'.repeat(127), 'é'.repeat(128), 'x'.repeat(900)];
    const values = [
      [1, true, 'text', 2, [2, 0, 0, 'label'], [3, -4], { some: 5 }, { some: { some: 'deep' } }, { ok: 6 }, [], []],
      [-1, false, '', 0, [0, 0, 0, ''], [0, 0], null, null, { err: 'why' }, edges, texts],
      [0, false, '', 1, [1, 9, 1, ''], [0, 0], null, { some: null }, { err: '' }, Array(15).fill(7), Array(17).fill('')],
      ...long.map(n => [n, false, '', 1, [1, n, 1, ''], [n, n], { some: n }, null, { ok: n }, Array(300).fill(n), []]),
    ];
    for (const value of values) {
      const frame = type.frame(value);
      same(vm.turn(echo, frame), frame);
    }
  },

  'bytes that are not exactly one message never reach the actor'() {
    const vm = new Tenant(join(folder, 'echo.wasm'));
    const echo = vm.start('Echo'), type = vm.kinds[0].messages[0];
    const value = [300, true, 'text€', 2, [1, 70000, 1, 'label'], [3, -40], { some: 5 }, { some: { some: 'deep' } }, { err: 'no' }, [1, 2], ['a', 'b']];
    const frame = type.frame(value);
    for (let length = 1; length < frame.length; length += 1) same(vm.turn(echo, frame.slice(0, length)), WRONG_MESSAGE);
    same(vm.turn(echo, [...frame, 0]), WRONG_MESSAGE);
    // Any other byte anywhere: refused, or another value in its one valid form.
    let other = 0, refused = 0;
    for (let at = 0; at < frame.length; at += 1) {
      for (let byte = 0; byte < 256; byte += 1) {
        if (byte === frame[at]) continue;
        const changed = frame.with(at, byte), answer = vm.turn(echo, changed);
        if (answer === WRONG_MESSAGE) refused += 1;
        else { same(answer, changed); other += 1; ok(at >= type.prefix.length); }
      }
    }
    same(other + refused, 255 * frame.length);
    ok(other > 500 && refused > 30000, `${other} ${refused}`);
    const flag = frame.indexOf(0xc3, type.prefix.length);
    for (let byte = 0; byte < 256; byte += 1) ok((vm.turn(echo, frame.with(flag, byte)) === WRONG_MESSAGE) === (byte !== 0xc2 && byte !== 0xc3), byte);
    same(vm.turn(echo, frame), frame);
    same(vm.actors[echo - 1].restarts, 0);
    for (const bad of [[0xed, 0xa0, 0x80], [0xc0, 0x80], [0xf4, 0x90, 0x80, 0x80], [0xe0, 0x80, 0x80], [0x80], [0xff]]) {
      const start = frame.indexOf(0xa7, type.prefix.length);
      same(frame.slice(start + 1, start + 5), [...Buffer.from('text')]);
      const text = [0xa0 | bad.length, ...bad];
      same(vm.turn(echo, [...frame.slice(0, start), ...text, ...frame.slice(start + 8)]), WRONG_MESSAGE);
    }
  },

  'general actors message each other, and the sender sees what was refused'() {
    const vm = new Tenant(join(folder, 'office.wasm'));
    const printer = vm.start('Printer');
    const clerk = vm.spawn(vm.kinds.findIndex(kind => kind.name === 'Clerk'));
    const first = vm.kinds.find(kind => kind.name === 'Clerk').init.frame([printer, 'first']);
    same(vm.turn(clerk, first.slice(1)), WRONG_MESSAGE);
    same(vm.turn(clerk, first), []);
    const write = (text, times) => vm.ask(clerk, 0, [0, text, times]);
    same(write('ab', 2), undefined);
    same(vm.sent('Printer'), [['first>ab', 101002], ['first>ab', 101002]]);
    vm.settle();
    same(write('cde', 1), undefined);
    same(vm.sent('Printer'), [['ab>cde', 201005]]);
    // The change before the failure is undone, and the actor started once more.
    same(vm.ask(clerk, 0, [2, '', 0]), 'failed');
    same(write('f', 1), undefined);
    same(vm.sent('Printer'), [['cde>f', 402006]]);
    // Each start counts, even if the message after it fails too.
    same(vm.ask(clerk, 0, [2, '', 0]), 'failed');
    same(vm.ask(clerk, 0, [2, '', 0]), 'failed');
    same(write('f', 1), undefined);
    same(vm.sent('Printer'), [['f>f', 704007]]);
    same(vm.actors[clerk - 1].restarts, 3);
    vm.actors[printer - 1].full = true;
    same(write('g', 3), undefined);
    same(vm.sent('Printer'), []);
    vm.actors[printer - 1].full = false;
    same(write('h', 1), undefined);
    same(vm.sent('Printer').map(([text]) => text), ['the actor does not take messages>h']);
    same(vm.ask(clerk, 0, [1, '', 0]), undefined);
    same(write('h', 1), undefined);
    same(vm.sent('Printer').map(([text]) => text), ['forgot>h']);
  },

  'a restart keeps first values from on_start, and a failed message its number'() {
    for (const first of [[], [[0xc0]]]) {
      const vm = new Tenant(join(folder, 'office.wasm'));
      const printer = vm.start('Printer'), guard = vm.start('Guard');
      for (const message of first) same(vm.turn(guard, message), []);
      same(vm.ask(guard, 0, [printer, false]), undefined);
      same(vm.ask(guard, 0, [printer, true]), 'failed');
      same(vm.ask(guard, 0, [printer, false]), undefined);
      same(vm.sent('Printer'), [['guard', 11001], ['guard', 22003]]);
      same(vm.turn(guard, [0xc0]), []);
      same(vm.ask(guard, 0, [printer, false]), undefined);
      same(vm.sent('Printer'), [['guard', 32004]]);
    }
  },

  'an actor can catch an error, and a panic skips its cleanups'() {
    const vm = new Tenant(join(folder, 'careful.wasm'));
    const listener = vm.start('Listener'), careful = vm.start('Careful');
    const [THROW, OVERFLOW, PANIC, UNCAUGHT, NOTHING] = [0, 1, 2, 3, 4];
    const told = (how, number, answer) => {
      same(vm.ask(careful, 0, [listener, how, number]), answer);
      return vm.sent('Listener').map(([text]) => text);
    };
    same(told(NOTHING, 5), ['finally', 'total 5', 'deferred']);
    same(told(THROW, 1), ['caught thrown', 'finally', 'total 5', 'deferred']);
    same(told(OVERFLOW, 4), ['finally', 'total 21', 'deferred']);
    same(told(OVERFLOW, 2 ** 40), ['caught integer overflow', 'finally', 'total 21', 'deferred']);
    same(told(PANIC, 1, 'failed'), []);
    // This small VM sends at once. The real one holds what a turn sends until the turn is committed.
    same(told(UNCAUGHT, 1, 'failed'), ['finally', 'deferred']);
    same(told(NOTHING, 1), ['finally', 'total 22', 'deferred']);
  },

  'a second error from a finally is a panic'() {
    const vm = new Tenant(join(folder, 'late.wasm'));
    const listener = vm.start('Listener'), late = vm.start('Late');
    const told = (first, answer) => {
      same(vm.ask(late, 0, [listener, first]), answer);
      return vm.sent('Listener').map(([text]) => text);
    };
    same(told(false), ['caught late', 'finally']);
    same(told(true, 'failed'), []);
    same(told(false), ['caught late', 'finally']);
  },

  'an actor starts others and gives them their arguments'() {
    const vm = new Tenant(join(folder, 'office.wasm'));
    const boss = vm.start('Boss');
    same(vm.ask(boss, 1, 'a text'), undefined);
    same(vm.ask(boss, 0, 2), undefined);
    same(vm.actors.map(actor => vm.kinds[actor.kind].name), ['Boss', 'Printer', 'Clerk']);
    same(vm.sent('Clerk'), [[2, 'boss'], [0, 'job', 1], [0, 'job', 1]]);
    vm.settle();
    same(vm.sent('Printer'), [[0xc0], ['boss>job', 101003], ['job>job', 201006]]);
  },

  'an actor goes on with another version of its code'() {
    const vm = new Tenant(join(folder, 'shop.wasm')), next = new Tenant(join(folder, 'shop_next.wasm'));
    same(next.kinds[0].state, vm.kinds[0].state);
    const cart = vm.start('Cart', 100);
    same(vm.ask(cart, 0, ['tea', 2]), [2, 102, 'tea']);
    // The host's part of a hot upgrade: no turn without a message, which would be a start.
    vm.module = next.module;
    vm.actors[cart - 1].live = vm.instance(vm.actors[cart - 1]);
    same(vm.ask(cart, 0, ['milk', 3]), [3, 1105, 'teamilk']); // the new code adds 1000 more
    same(vm.ask(cart, 0, ['jam', -1]), 'failed');
    same(vm.ask(cart, 0, ['', 0]), [4, 2105, 'teamilk']);     // and a restart is one on the new code
  },

  'a block builds the state of the next version, and one the way back'() {
    const [vm, v1, v2] = ['store', 'store', 'store_blocks'].map(name => new Tenant(join(folder, `${name}.wasm`)));
    const log = vm.start('Log'), store = vm.start('Store', log);
    const said = (...step) => { vm.ask(store, 0, step_of(vm, ...step)); return vm.sent('Log').at(-1); };
    said('Label', 'tea'), said('Raise', 7, 'why');
    same(said('Add', 5), ['1 tea why7 open', 5]);
    upgrade(vm, v2, store);
    same(said('Add', 1), ['2 tea+ open new41 why7', 51]);
    upgrade(vm, v1, store); // the old code's `downgrade to`
    same(said('Add', -2), ['1 tea+ why7 shut', 3]);
    upgrade(vm, v2, store);
    same(said('Label', 'milk'), ['2 milk shut new40 why7', 30]);
    same(vm.actors[store - 1].restarts, 0);
  },

  'fields are carried by name, and new ones start from their literals'() {
    const [vm, v3] = ['store', 'store_more'].map(name => new Tenant(join(folder, `${name}.wasm`)));
    const log = vm.start('Log'), store = vm.start('Store', log);
    vm.ask(store, 0, step_of(vm, 'Label', 'ü'));
    vm.ask(store, 0, step_of(vm, 'Raise', -1, 'x'));
    upgrade(vm, v3, store);
    vm.ask(store, 0, step_of(vm, 'Add', 4));
    same(vm.sent('Log').at(-1), ['3 hé-3ü x-1 open', 4]);
    same(plan(v3.kinds[1], new Tenant(join(folder, 'store.wasm')).kinds[1]), null); // it would lose a field
  },

  'a block that fails leaves the state as it was'() {
    const [vm, v1, v2] = ['store', 'store', 'store_blocks'].map(name => new Tenant(join(folder, `${name}.wasm`)));
    const log = vm.start('Log'), store = vm.start('Store', log), actor = vm.actors[store - 1];
    vm.ask(store, 0, step_of(vm, 'Add', 13));
    const kept = [...actor.kept];
    throws(() => migrated(vm, v2, 1, actor.kept), WebAssembly.RuntimeError);
    same(actor.kept, kept);
    vm.ask(store, 0, step_of(vm, 'Add', 1));
    same(vm.sent('Log').at(-1), ['1  low open', 14]);
    upgrade(vm, v2, store);
    vm.ask(store, 0, step_of(vm, 'Add', -63));
    throws(() => migrated(vm, v1, 1, actor.kept), WebAssembly.RuntimeError);
    vm.ask(store, 0, step_of(vm, 'Add', 3));
    same(vm.sent('Log').at(-1), ['2 + open new42 low', 80]);
  },

  'a migration takes no wrong description of the cells'() {
    const [vm, v2] = ['store', 'store_blocks'].map(name => new Tenant(join(folder, `${name}.wasm`)));
    const store = vm.start('Store', vm.start('Log')), { kept } = vm.actors[store - 1];
    const { input } = plan(vm.kinds[1], v2.kinds[1]);
    const run = input => {
      const { code, memory } = v2.instance({ kept });
      new Uint8Array(memory.buffer).set(input, 2 * PAGE);
      code.atto_migrate_1(2 * PAGE, input.length);
    };
    run(input);
    const other = (at, byte) => input.map((each, index) => index === at ? byte : each);
    for (const wrong of [[], input.slice(0, -1), input.slice(0, -3), [...input, 73, 0, 0], other(0, 3), other(0, 9), other(1, 83), other(1, 65), other(3, 255)])
      throws(() => run(wrong), WebAssembly.RuntimeError, String(wrong));
  },

  'main runs once, as an actor of its own'() {
    const vm = new Tenant(join(folder, 'office.wasm'));
    const main = vm.start('main');
    same(vm.kinds.at(-1).replies[0].value(vm.turn(main, [])), 7);
    same(vm.turn(main, []), -4);
  },

  'a copy of the state that is too long is refused'() {
    const vm = new Tenant(join(folder, 'shop.wasm'));
    const { code } = vm.instance({});
    throws(() => code.atto_restore(vm.stateBytes + 1), WebAssembly.RuntimeError);
  },
};
let failed = 0;
for (const [name, check] of Object.entries(checks)) {
  try {
    check();
    console.log(`ok   ${name}`);
  } catch (error) {
    failed += 1;
    console.log(`FAIL ${name}\n${error.stack}`);
  }
}
console.log(`${Object.keys(checks).length - failed} of ${Object.keys(checks).length} passed`);
process.exitCode = failed ? 1 : 0;
