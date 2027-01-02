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
      atto_vm_send: (target, at, length) => {
        // A service of this VM, by the number of its kind.
        if (target < 0n) return this.files ? this.files(Number(-1n - target), read(at, length)) : 0;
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
    actor.waits = 0;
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
        actor.waits = code.atto_waiting?.() ?? 0;
      }
      return length < 0 ? length : read(output, length);
    };
    try {
      if (!actor.live) {
        actor.live = this.instance(actor);
        if (!main) same(one([]), []);
      }
      return one(message);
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

// A VM with a `Log`, a `Reader` and a file service that answers when `next` is called, in any order.
class Waits {
  constructor(files = {}, name = 'waits') {
    this.vm = new Tenant(join(folder, `${name}.wasm`));
    this.files = { other: 'o', ...files };
    this.asked = [];
    this.service = this.vm.kinds.findIndex(kind => kind.name === 'atto.std.fs');
    this.log = this.vm.start('Log');
    this.reader = this.vm.start('Reader');
    this.actor = this.vm.actors[this.reader - 1];
    const kind = this.vm.kinds[this.actor.kind];
    this.answer = kind.messages.at(-1);
    same([this.answer.name, this.answer.shape], ['class std.fs.FileAnswer{val id:int;val outcome:Result<String,String>;}', ['T', 'I', ['R', 'S', 'S']]]);
    this.vm.files = (service, message) => {
      same(service, this.service);
      if (this.refuses) return -1;
      const type = this.vm.kinds[service].messages.find(type => same_start(type.prefix, message));
      this.asked.push({ name: /std\.fs\.(\w+)/.exec(type.name)[1], value: type.value(message) });
      return 1;
    };
  }
  ask(what, path, number = 0) { return this.vm.ask(this.reader, 0, [this.log, what, path, number]); }
  // Answers the request at this place, and returns its path.
  next(at = 0) {
    const [{ name, value: [id, path, text] }] = this.asked.splice(at, 1);
    if (name === 'WriteText') this.files[path] = text;
    const outcome = path in this.files ? { ok: name === 'ReadText' ? this.files[path] : '' } : { err: 'not_found' };
    this.last = [id, outcome];
    same(this.give(id, outcome), []);
    return path;
  }
  give(id, outcome) { return this.vm.turn(this.reader, this.answer.frame([id, outcome])); }
  // What the log got once nothing waits any more.
  all() {
    while (this.asked.length) this.next();
    same(this.actor.waits, 0);
    return this.said();
  }
  said() { return this.vm.sent('Log').map(([text]) => text); }
}

// A VM with a `Browser`. `pages` has the answers: [status, headers, body], or the name of an error.
class Pages {
  constructor(pages = {}) {
    this.vm = new Tenant(join(folder, 'pages.wasm'));
    this.pages = pages;
    this.calls = [], this.waiting = [];
    this.log = this.vm.start('Log');
    this.browser = this.vm.start('Browser');
    this.actor = this.vm.actors[this.browser - 1];
    const answers = this.vm.kinds[this.actor.kind].messages.slice(1);
    same(answers.map(answer => answer.shape), [['T', 'I', ['R', 'S', 'S']], ['T', 'I', ['R', ['T', 'I', ['A', ['T', 'S', 'S']], 'S'], 'S']]]);
    [this.file, this.web] = answers;
    this.vm.files = (service, message) => {
      const { name, messages } = this.vm.kinds[service];
      const type = messages.find(type => same_start(type.prefix, message));
      if (name === 'atto.std.fs') this.waiting.push([this.file, type.value(message)[0], { ok: 'saved ' }]);
      else {
        same([name, messages.length], ['atto.std.http', 1]);
        const [id, method, url, headers, body] = type.value(message);
        same([method, headers, body], ['GET', [], '']);
        this.calls.push(url);
        const page = this.pages[url] ?? 'not_resolved';
        this.waiting.push([this.web, id, typeof page === 'string' ? { err: page } : { ok: page }]);
      }
      return 1;
    };
  }
  ask(what, url) { return this.vm.ask(this.browser, 0, [this.log, what, url]); }
  next(at = 0) {
    const [[type, id, outcome]] = this.waiting.splice(at, 1);
    return this.vm.turn(this.browser, type.frame([id, outcome]));
  }
  // What the log got once nothing waits any more.
  all() {
    while (this.waiting.length) same(this.next(), []);
    same(this.actor.waits, 0);
    return this.vm.sent('Log').map(([text]) => text);
  }
  get(url) { this.calls = []; this.ask('page', url); return this.all()[0].replace(/^\d+ /, ''); }
}

const folder = process.argv[2];
const checks = {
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

  'init of an actor that answers runs once'() {
    const vm = new Tenant(join(folder, 'begins.wasm'));
    const shop = vm.start('Shop', 3, [4], 'ab');
    same(vm.ask(shop, 0, [10, 'x']), [18, 1, 4, 'first-ab-x', [1, 4, 3, 18]]);
    same(vm.ask(shop, 0, [-1, 'y']), 'failed');
    same(vm.ask(shop, 0, [1, 'z']), [19, 1, 5, 'first-ab-x-z', [1, 4, 3, 18, 19]]);
    same(vm.ask(vm.start('Shop', 101, [], ''), 0, [0, '']), [1000106, 1, 3, 'first-', [0, 101, 106]]);
    same(vm.ask(vm.start('Shop', -5, [], 'q'), 0, [0, '']), [0, 1, 3, 'first-q', [0, -5, 0]]);
  },

  'on_start of an actor that answers runs at every start, and keeps first values'() {
    const vm = new Tenant(join(folder, 'begins.wasm'));
    const diary = vm.start('Diary');
    same(vm.ask(diary, 0, [5, '']), [12, 1, 3, 's', [1, 2, 5]]);
    same(vm.ask(diary, 0, [-1, '']), 'failed');
    same(vm.ask(diary, 0, [1, '']), [13, 2, 4, 'ss', [1, 2, 5, 1]]);
    same(vm.ask(diary, 0, [-1, '']), 'failed');
    same(vm.ask(diary, 0, [1, '']), [14, 3, 5, 'sss', [1, 2, 5, 1, 1]]);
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

  'an Option is kept with its value, and a failed turn changes none'() {
    const vm = new Tenant(join(folder, 'slots.wasm'));
    const log = vm.start('Log'), keeper = vm.start('Keeper', log);
    const said = n => { vm.ask(keeper, 0, n); return vm.sent('Log').at(-1); };
    same(said(-1), ['-7 nobody unmarked never']);
    same(said(3), ['3 n-50 é3 odd']);
    same(vm.ask(keeper, 0, 5), 'failed');
    same(said(-1), ['3 n-50 é3 odd']);
    same(said(0), ['-7 nobody unmarked forgotten']);
    same(said(1), ['1 n-25 plain odd']);
    upgrade(vm, new Tenant(join(folder, 'slots_more.wasm')), keeper); // in another order
    same(said(-1), ['1001 n-25 plain odd']);
    same(said(8), ['1008 n33 é8 even']);
  },

  'arrays move to the next version and back, as they are'() {
    const [vm, v1, v2] = ['lists', 'lists', 'lists_blocks'].map(name => new Tenant(join(folder, `${name}.wasm`)));
    const log = vm.start('Log'), lists = vm.start('Lists', log);
    const said = n => { vm.ask(lists, 0, n); return vm.sent('Log').at(-1); };
    same(said(-1), ['   0']);
    upgrade(vm, v2, lists); // without elements
    same(said(-1), ['    0']);
    upgrade(vm, v1, lists);
    same(said(4), ['4, é4, y 4']);
    same(said(7), ['4,7, é4,é7, yn 11']);
    same(vm.ask(lists, 0, 13), 'failed');
    upgrade(vm, v2, lists);
    same(said(-1), ['4,7, 4,7, é4,é7,  110']);
    same(said(1), ['4,7, 4,7,1, é4,é7, +1, 110']); // the copy is another array
    upgrade(vm, v1, lists);
    same(said(-1), ['4,7,1, é4,é7,  11']);
    same(said(2), ['4,7,1,2, é4,é7,é2, y 13']);
  },

  'an array is carried by name, and a new one has no elements'() {
    const [vm, more] = ['lists', 'lists_more'].map(name => new Tenant(join(folder, `${name}.wasm`)));
    const log = vm.start('Log'), lists = vm.start('Lists', log);
    const said = n => { vm.ask(lists, 0, n); return vm.sent('Log').at(-1); };
    same(said(300), ['300, é300, y 300']);
    upgrade(vm, more, lists); // in another order
    same(said(-1), ['300, é300, y 300 ']);
    same(said(5), ['300,5, é300,é5, yn 305 5,']);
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

  'a function value, a kept call and an object behind an interface can wait'() {
    const files = { a: 'b', b: 'c', c: 'C', p0: 'a', p1: 'b', p2: 'c', b2: 'q', c2: 'r' };
    const said = (what, number) => {
      const w = new Waits(files, 'values');
      same(w.ask(what, '', number), undefined);
      return w.all().map(text => text.slice(2));
    };
    same(said('function', 0), ['a,b,c,']);
    same(said('function', 1), ['ab,bc,cC,']);
    same(said('function', 2), ['<p0>,<p1>,<p2>,']);
    same(said('function', 3), ['s3a11,s3b22,s3c33,']); // it keeps what it changed
    same(said('source', 0), ['b7|c7']);
    same(said('source', 1), ['fixed|fixed']);
    same(said('source', 2), ['b2+q2|c2+r2']);
    same(said('later', 0), ['c,<x>']);
    same(said('later', 1), ['c,b5']);
    same(said('later', 2), ['c,bc']);
    same(said('fails', 0), ['read_text none']);
    same(said('fails', 3), ['read_text none']);
    // Several receives of one actor, each in another function.
    const w = new Waits(files, 'values');
    w.ask('function', '', 3), w.ask('source', '', 2), w.ask('function', '', 4), w.ask('later', '', 2);
    same(w.actor.waits, 4);
    while (w.asked.length) w.next(w.asked.length >> 1);
    same(w.said().map(text => text.slice(2)).sort(), ['b2+q2|c2+r2', 'c,bc', 's3a11,s3b22,s3c33,', 's4a11,s4b22,s4c33,']);
  },

  'a tuple and a function value that own objects are kept while a receive waits'() {
    const files = { a: 'b', b: 'c', c: 'C' };
    const said = (what, path, number) => {
      const w = new Waits(files, 'owners');
      same(w.ask(what, path, number), undefined);
      return w.all().map(text => text.slice(2));
    };
    same(said('tuple', 'a', 3), ['p3cb+13,x,y,b,0']);
    same(said('tuple', 'b', 8), ['p8Cb+18,x,y,c,8']);
    same(said('function', '', 5), ['t+6/1b t++7/2c t+51/1b C100/3C C+101/4b']);
    // Receives of one actor do not share them.
    const w = new Waits(files, 'owners');
    w.ask('function', '', 5), w.ask('tuple', 'a', 3), w.ask('function', '', 7);
    while (w.asked.length) w.next(w.asked.length >> 1);
    same(w.said().map(text => text.slice(2)).sort(), ['p3cb+13,x,y,b,0', 't+6/1b t++7/2c t+51/1b C100/3C C+101/4b', 't+8/1b t++9/2c t+51/1b C100/3C C+101/4b']);
  },

  'a receive waits for the host, and others run meanwhile'() {

    const w = new Waits({ a: 'A', b: 'B' });
    same(w.ask('none', ''), undefined);
    same(w.said(), ['1 none ? after none']);
    const empty = w.actor.kept.length;
    same(w.ask('read', 'a'), undefined);
    same([w.actor.waits, w.said()], [1, []]);
    same(w.ask('read', 'b'), undefined);
    same(w.ask('none', ''), undefined);
    same([w.actor.waits, w.said()], [2, ['4 none ? after none']]);
    w.next(1);
    same([w.actor.waits, w.said()], [1, ['3 read B after none']]);
    w.next();
    same([w.actor.waits, w.said()], [0, ['2 read A after read']]);
    // Nothing of them is left in the state: it has the same length again.
    same(w.actor.kept.length, empty);
    // An answer that nothing waits for is no message.
    same(w.give(...w.last), []);
    same(w.give(77, { ok: 'x' }), []);
    same(w.ask('read', 'a'), undefined);
    same(w.all(), ['5 read A after read']);
    same(w.actor.restarts, 0);
  },

  'an error of the host reaches the code that waits'() {
    const w = new Waits();
    w.ask('write', 'new', 7);
    same(w.all(), ['1 write written after none']);
    same(w.files.new, 'n7');
    w.vm.files = undefined; // no service in this VM
    w.ask('write', 'x');
    same(w.said(), ['2 write write_text x: permission_denied after write']);
    w.vm.files = () => -1; // it takes no more
    w.ask('write', 'x');
    same(w.said(), ['3 write write_text x: resource_limit after write']);
    same(w.ask('read', 'x'), 'failed');
    same([w.actor.waits, w.actor.restarts], [0, 1]);
  },

  'an object that two functions hold is kept once'() {
    const w = new Waits({ p: 'P' });
    w.ask('tally', 'p', 5);
    same(w.all(), ['1 tally 6P65P5-|65P5- after none']);
    const length = text => {
      const w = new Waits({ p: text });
      w.ask('tally', 'p', 5), w.next();
      return w.actor.kept.length;
    };
    same(length('x'.repeat(1900)) - length('x'.repeat(900)), 1000);
  },

  'try, catch and finally go on where they were'() {
    const w = new Waits({ p: 'q', q: 'Q', s: 'stop', r: 'none' });
    const guarded = path => { w.ask('guarded', path); return w.all().map(text => text.replace(/^\d+ guarded | after .*$/g, '')); };
    same(guarded('p'), ['finally4', 'Q4']);
    same(guarded('s'), ['finally3', 'stopped3']);
    same(guarded('r'), ['finally3', 'read_text none: not_found/o3']);
    same(guarded('x'), ['finally2', 'read_text x: not_found/o2']);
    delete w.files.other;
    w.ask('guarded', 'x');
    w.next();
    const [{ value: [id] }] = w.asked.splice(0);
    same(w.give(id, { err: 'busy' }), 'failed');
    same(w.said(), ['finally2']);
  },

  'an error from a finally after a wait goes on, and a second one is a panic'() {
    const w = new Waits({ p: 'q', s: 'stop' });
    w.ask('late', 'p');
    same(w.all(), ['1 late late after none']);
    for (const path of ['s', 'x']) {
      w.ask('late', path);
      const [{ value: [id] }] = w.asked.splice(0);
      same(w.give(id, path in w.files ? { ok: w.files[path] } : { err: 'not_found' }), 'failed');
      same(w.said(), []);
    }
    w.ask('late', 'p');
    // What a turn did to the state before it waited stays, also when the turn fails later.
    same(w.all(), ['4 late late after late']);
  },

  'errors are kept with their own fields'() {
    const w = new Waits();
    w.ask('failures', 'no');
    same(w.all(), ['1 failures plaino,read_textnootrue,read_text no: not_found,1 after none']);
  },

  'loops go on where they were'() {
    const w = new Waits({ p: 'pp', p0: 'x', p1: 'yy', p2: 'zzz', p3: '!' });
    const loops = limit => { w.ask('loops', 'p', limit); return w; };
    loops(9);
    const read = [];
    while (w.asked.length) { if (read.length === 9) w.files.p = 'end'; read.push(w.next()); }
    same(read, ['p0', 'p2', 'p3', 'p1', 'p3', 'p1', 'p', 'p', 'p', 'p']);
    same(w.said(), ['1 loops 0x2zzz3!:508:3 after none']);
    loops(0);
    same(w.all(), ['2 loops :0:0 after loops']);
  },

  'an await inside another one'() {
    const w = new Waits({ p: 'q', q: 'four' });
    w.ask('nested', 'p', 3);
    same(w.all(), ['1 nested 7 after none']);
  },

  'a restart forgets what waited, and keeps the state'() {
    const w = new Waits({ a: 'A' });
    w.ask('read', 'a');
    w.ask('none', '');
    same(w.ask('fail', ''), 'failed');
    w.said();
    same(w.ask('read', 'a'), undefined);
    same(w.actor.waits, 1);
    w.next();
    same([w.actor.waits, w.said()], [1, []]); // that was the first one's
    w.next();
    same([w.actor.waits, w.said()], [0, ['3 read A after none']]);
  },

  'more that waits than the state has room for fails the turn'() {
    const w = new Waits({ a: 'A' });
    const path = 'x'.repeat(1500);
    let count = 0;
    while (Array.isArray(w.vm.turn(w.reader, w.vm.kinds[w.actor.kind].messages[0].frame([w.log, 'read', path, 0])))) count += 1;
    ok(count > 3 && count < 11, String(count));
    same(w.ask('read', 'a'), undefined);
    same(w.actor.waits, 1);
  },

  'an actor waits for a web server'() {
    const p = new Pages({ 'http://a/': [200, [['X-Tea', '1'], ['B', ''], ['x-tea', 'ü']], 'hé'], 'http://a/no': [404, [], 'gone'], 'http://t/': 'timeout' });
    same(p.get('http://a/#part'), '200 ok http://a/ hé');
    same(p.calls, ['http://a/']);
    same(p.get('http://a/no'), '404 not ok http://a/no gone');
    same(p.get('http://t/'), 'get http://t/: timeout');
    same(p.get('http://b/'), 'get http://b/: not_resolved');
    for (const what of ['headers', 'twice', 'trap']) p.ask(what, 'http://a/');
    p.ask('trap', 'http://t/');
    same(p.all(), ['5 3 2,1,ü 0', '6 hé then get http://a/: body_consumed', '7 got 200', '8 no: get http://t/: timeout']);
    p.vm.files = undefined; // no service in this VM
    p.ask('page', 'http://a/');
    same(p.all(), ['9 get http://a/: permission_denied']);
    p.vm.files = () => -1; // it takes no more
    p.ask('page', 'http://a/');
    same(p.all(), ['10 get http://a/: resource_limit']);
    same(p.actor.restarts, 0);
  },

  'web servers and files answer in any order'() {
    const p = new Pages({ 'http://a/': [200, [], 'A'], 'http://b/': [201, [], 'B'] });
    p.ask('save', 'http://a/'), p.ask('save', 'http://b/'), p.ask('page', 'http://b/');
    same(p.actor.waits, 3);
    same(p.next(1), []), same(p.next(2), []), same(p.next(1), []);
    same(p.all(), ['2 saved 201B', '3 201 ok http://b/ B', '1 saved 200A']);
  },

  'an answer of the wrong service fails the turn'() {
    const p = new Pages({ 'http://a/': [200, [], 'A'] });
    p.ask('page', 'http://a/');
    p.waiting[0][0] = p.file, p.waiting[0][2] = { ok: 'x' };
    same(p.next(), 'failed');
    same(p.actor.restarts, 1);
    same(p.get('http://a/'), '200 ok http://a/ A'); // and nothing waits after it
  },

  'redirects are followed, each as a call of its own'() {
    const to = location => [302, [['Server', 'x'], ['LOCATION', location]], 'moved'];
    const page = [200, [], 'P'];
    const from = 'http://a:8/x/y/z?q=/1';
    const leads = { // RFC 3986, 5.4
      'http://b/': 'http://b/', 'HTTPS://b/?u=a:b': 'HTTPS://b/?u=a:b', '//b/c': 'http://b/c', '/c/./d/../e': 'http://a:8/c/e', 'w': 'http://a:8/x/y/w',
      '../w?k=//v?': 'http://a:8/x/w?k=//v?', '../../../../w': 'http://a:8/w', '..': 'http://a:8/x/', '.': 'http://a:8/x/y/', './': 'http://a:8/x/y/',
      '?r=2': 'http://a:8/x/y/z?r=2', 'w#part': 'http://a:8/x/y/w', '/w?u=http://c/': 'http://a:8/w?u=http://c/',
    };
    for (const [location, url] of Object.entries(leads)) {
      const p = new Pages({ [from]: to(location), [url]: page });
      same([location, p.get(from), p.calls], [location, `200 ok ${url} P`, [from, url]]);
    }
    for (const location of ['ftp://b/', 'mailto:x', 'http:b', 'javascript:1//2']) {
      const p = new Pages({ [from]: to(location) });
      same([p.get(from), p.calls], [`get ${from}: invalid_request`, [from]]);
    }
    // No path in the first address, a status that only looks like one, and no place to go to.
    same(new Pages({ 'http://a?q': to('w'), 'http://a/w': page }).get('http://a?q'), '200 ok http://a/w P');
    same(new Pages({ 'http://a/': [304, [['Location', '/b']], ''] }).get('http://a/'), '304 not ok http://a/ ');
    same(new Pages({ 'http://a/': [301, [], 'where?'] }).get('http://a/'), '301 not ok http://a/ where?');
    // The server that a redirect leads to may be one that is denied.
    same(new Pages({ 'http://a/': to('http://c/'), 'http://c/': 'permission_denied' }).get('http://a/'), 'get http://c/: permission_denied');
    const chain = Object.fromEntries(Array.from({ length: 11 }, (_, n) => [`http://a/${n}`, to(String(n + 1))]));
    const ten = new Pages({ ...chain, 'http://a/10': page }), eleven = new Pages({ ...chain, 'http://a/11': page });
    same([ten.get('http://a/0'), ten.calls.length], ['200 ok http://a/10 P', 11]);
    same([eleven.get('http://a/0'), eleven.calls.length], ['get http://a/11: too_many_redirects (many)', 11]);
  },

  'a module has a kind for each service that it can ask'() {
    const services = name => new Tenant(join(folder, name)).kinds.map(kind => kind.name).filter(name => name.startsWith('atto.'));
    same(services('pages.wasm'), ['atto.std.fs', 'atto.std.http']);
    same(services('waits.wasm'), ['atto.std.fs']);
  },

  'a page can be asked for by a kept call and by a function value'() {
    const p = new Pages({ 'http://a/x': [200, [], 'one'], 'http://a/x2': [404, [], 'two'] });
    p.ask('kept', 'http://a/x');
    same(p.all(), ['1 saved 200one']);
    same(p.calls, ['http://a/x']);
    p.ask('function', 'http://a/x');
    same(p.all(), ['2 200 ok http://a/x one and 404 not ok http://a/x2 two']);
  },

  'the kind of the service takes no turns'() {
    const w = new Waits();
    const service = w.vm.spawn(w.service);
    same(w.vm.turn(service, w.vm.kinds[w.service].messages[0].frame([1, 'a'])), WRONG_MESSAGE);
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
