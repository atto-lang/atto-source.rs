// Text and enums with fields as actor mail (docs/BYTE_MAIL_V1.md), with a host that follows that document.
// usage: node tests/byte_mail.mjs <attoc>
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const attoc = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'atto-byte-mail-'));
const PAGE = 65536, INBOX = 15 * PAGE;

function compile(source) {
  const input = join(root, 'program.atto'), output = join(root, 'program.wasm');
  rmSync(output, { force: true });
  writeFileSync(input, source);
  const result = spawnSync(attoc, [input, '-o', output], { encoding: 'utf8', timeout: 30_000 });
  return result.status === 0 ? { wasm: readFileSync(output) } : { error: result.stderr };
}

const section = (module, name) => {
  const found = WebAssembly.Module.customSections(module, name);
  assert.ok(found.length <= 1, `${name}: at most one`);
  return found.length ? [...new Uint8Array(found[0])] : null;
};

/** One program: main and its actors, each in its own memory. */
function load(source) {
  const { wasm, error } = compile(source);
  assert.ok(wasm, error);
  const module = new WebAssembly.Module(wasm);
  const kinds = section(module, 'atto.mail_bytes.v1')?.slice(1) ?? null;
  const waits = section(module, 'atto.actor_suspends.v1')?.slice(1) ?? [];
  const imports = WebAssembly.Module.imports(module).map((i) => i.name);
  if (kinds) assert.ok(kinds.every((k) => k <= 2) && kinds.some((k) => k > 0), `${kinds}`);
  if (imports.includes('actor_send_bytes')) assert.ok(kinds);
  const lines = [], actors = [];
  let line = '';
  const start = () => {
    const h = {};
    const atto = {
      print_i64: (v) => { line += v; },
      print_f64: (v) => { line += v; },
      print_bool: (v) => { line += v !== 0; },
      print_str: (at, size) => { line += Buffer.from(h.x.memory.buffer, at, size).toString(); },
      print_newline: () => { lines.push(line); line = ''; },
      actor_spawn: (type) => actors.push({ type, x: fresh(type), mail: [] }) - 1,
      actor_send: (to, value) => {
        assert.equal(kinds?.[actors[to].type] ?? 0, 0, 'a number for an actor that reads bytes');
        actors[to].mail.push(value);
      },
      actor_send_bytes: (to, packed) => {
        assert.notEqual(kinds[actors[to].type], 0, 'bytes for an actor that reads a number');
        const word = BigInt.asUintN(64, packed), at = Number(word >> 32n), size = Number(word & 0xffffffffn);
        assert.ok(size <= PAGE && at + size <= h.x.memory.buffer.byteLength, `${at} + ${size}`);
        actors[to].mail.push(Buffer.from(h.x.memory.buffer.slice(at, at + size)));
      },
    };
    h.x = new WebAssembly.Instance(module, { atto: Object.fromEntries(imports.map((i) => [i, atto[i]])) }).exports;
    return h.x;
  };
  const fresh = (type) => { const x = start(); x.actor_init(type); return x; };
  /** Bytes go through the inbox, which is zeroed as soon as the call returns. */
  const deliver = (a, value, turn) => {
    const call = (word) => (waits[a.type] ? a.x.atto_actor_receive : a.x.actor_receive)(a.type, word, BigInt(turn));
    if (typeof value === 'bigint') return call(value);
    const inbox = () => new Uint8Array(a.x.memory.buffer, INBOX, value.length);
    inbox().set(value);
    const result = call(BigInt(INBOX) << 32n | BigInt(value.length));
    inbox().fill(0);
    return result;
  };
  return { module, kinds, imports, lines, actors, start, fresh, deliver };
}

/** Runs main and then all mail of every actor. */
function run(source) {
  const program = load(source);
  const main = program.main = program.start();
  assert.equal(main.main(), 0n);
  for (const a of program.actors) a.mail.forEach((value, turn) => program.deliver(a, value, turn));
  return program;
}
const ran = (name, source, lines) => { const got = run(source); assert.deepEqual(got.lines, lines, name); console.log(`ok ${name}`); return got; };
const refused = (name, source, code) => {
  const { error } = compile(source);
  assert.ok(error, `${name}: must be refused`);
  assert.match(error, new RegExp(`: ${code}: `), name);
  console.log(`ok ${name}`);
};
const traps = (run) => { try { run(); return false; } catch (e) { assert.ok(e instanceof WebAssembly.RuntimeError && /unreachable/.test(e.message), `${e}`); return true; } };

const TEXT = `define actor Log as
  state { let String last = "none"; }
  receive(ActorMail<String> mail): void {
    val String old = self.handle_state(critical-read |s| -> s.last);
    self.handle_state(critical-write |s| -> { s.last = mail.value; });
    stdio.println(old + " > " + mail.value);
  }
end
`;
const ENUMS = `define enum Level as Low Mid High end
define enum Leaf { None, Text { text: String, level: Level } }
define enum Step { Wait, Go { by: int, sure: bool, ratio: float, a: Leaf, name: String, b: Leaf } }
fnc rank(Level l): int { return match l over on Level.Low -> 1, on Level.Mid -> 2, on Level.High -> 3 end; }
fnc leaf(Leaf l): String { return match l over on Leaf.None -> "-", on Leaf.Text { text, level } -> text end; }
fnc level(Leaf l): int { return match l over on Leaf.None -> 0, on Leaf.Text { text, level } -> rank(level) end; }
fnc words(Step s): String { return match s over on Step.Wait -> "wait", on Step.Go { a, name, b } -> leaf(a) + "|" + name + "|" + leaf(b) end; }
fnc by(Step s): int { return match s over on Step.Wait -> 0, on Step.Go { by, a, b } -> by * 100 + level(a) * 10 + level(b) end; }
fnc sure(Step s): bool { return match s over on Step.Wait -> false, on Step.Go { sure } -> sure end; }
fnc ratio(Step s): float { return match s over on Step.Wait -> 0.0, on Step.Go { ratio } -> ratio end; }
`;
const STEPS = `${ENUMS}define actor Steps as
  state { let Step last = Step.Wait; }
  receive(ActorMail<Step> mail): void {
    val old = self.handle_state(critical-read |s| -> s.last);
    val now = mail.value;
    self.handle_state(critical-write |s| -> { s.last = now; });
    stdio.println(words(old) + " > " + words(mail.value));
    stdio.println(by(now)); stdio.println(sure(now)); stdio.println(ratio(now)); stdio.println(now == old);
  }
end
`;

try {
  const text = ran('text', `${TEXT}pub fnc main(): int {
    val a = spawn Log(); val b = spawn Log();
    val String s = "é你😀" + "!";
    a.send(s); a.send(""); b.send(s); a.send("literal"); a.send(s + s);
    return 0;
  }`, ['none > é你😀!', 'é你😀! > ', ' > literal', 'literal > é你😀!é你😀!', 'none > é你😀!']);
  assert.deepEqual(text.kinds, [1]);
  assert.ok(!text.imports.includes('actor_send'));
  assert.equal(text.actors[0].x.memory.buffer.byteLength, 16 * PAGE);

  const number = ran('a number needs nothing new', `define actor N as
  receive(ActorMail<int> mail): void { stdio.println(mail.value); return; }
end
pub fnc main(): int { val a = spawn N(); a.send(7); return 0; }`, ['7']);
  assert.equal(number.kinds, null);
  assert.ok(!number.imports.includes('actor_send_bytes'));

  const made = `val one = Leaf.Text { text: "one" + "!", level: Level.High };
    val go = Step.Go { by: 0 - 4, sure: true, ratio: 2.5, a: one, name: "né", b: one };`;
  const steps = ran('an enum with fields', `${STEPS}pub fnc main(): int {
    val a = spawn Steps();
    ${made}
    a.send(go); a.send(go); a.send(Step.Wait); a.send(Step.Go { by: 1, sure: false, ratio: 0.5, a: Leaf.None, name: "", b: one });
    stdio.println(words(go));
    return 0;
  }`, ['one!|né|one!', 'wait > one!|né|one!', '-367', 'true', '2.5', 'false', 'one!|né|one! > one!|né|one!', '-367', 'true', '2.5', 'true',
    'one!|né|one! > wait', '0', 'false', '0', 'false', 'wait > -||one!', '103', 'false', '0.5', 'false']);
  assert.deepEqual(steps.kinds, [2]);
  // count, one Leaf of 3 words and its text, one Step of 7 words and its name: the Leaf is there once.
  assert.equal(steps.actors[0].mail[0].length, 8 + 24 + 8 + 56 + 8);
  assert.deepEqual(steps.actors[0].mail[0], steps.actors[0].mail[1], 'sending changes nothing');

  ran('an actor of each kind in one program', `${TEXT}${STEPS.replace(/stdio\.println\(by\(now\)\).*\n/, '\n')}define actor N as
  receive(ActorMail<Level> mail): void { stdio.println(rank(mail.value)); return; }
end
pub fnc main(): int { val n = spawn N(); val s = spawn Steps(); val t = spawn Log(); t.send("t"); s.send(Step.Wait); n.send(Level.Mid); return 0; }`,
  ['2', 'wait > wait', 'none > t']);

  ran('a generic enum', `define enum Poll<T> { Pending, Ready { value: T } }
fnc value(Poll<String> p): String { return match p over on Poll.Pending -> "pending", on Poll.Ready { value } -> value end; }
define actor A as
  receive(ActorMail<Poll<String>> mail): void { stdio.println(value(mail.value)); return; }
end
pub fnc main(): int { val a = spawn A(); a.send(Poll.Ready { value: "x" + "y" }); a.send(Poll.Pending); return 0; }`, ['xy', 'pending']);

  // 15 levels that hold the one below twice: 2^15 leaves, but 15 records.
  let deep = 'define enum L0 { None, Some { n: int } }\nfnc sum0(L0 v): int { return match v over on L0.None -> 0, on L0.Some { n } -> n end; }\n', build = 'val v0 = L0.Some { n: 5 };';
  for (let i = 1; i <= 14; i++) {
    deep += `define enum L${i} { None, Two { a: L${i - 1}, b: L${i - 1} } }\nfnc sum${i}(L${i} v): int { return match v over on L${i}.None -> 0, on L${i}.Two { a, b } -> sum${i - 1}(a) + 1 end; }\n`;
    build += ` val v${i} = L${i}.Two { a: v${i - 1}, b: v${i - 1} };`;
  }
  const shared = ran('a part that is used twice is sent once', `${deep}define actor D as
  receive(ActorMail<L14> mail): void { stdio.println(sum14(mail.value)); return; }
end
pub fnc main(): int { val d = spawn D(); ${build} d.send(v14); return 0; }`, ['19']);
  assert.equal(shared.actors[0].mail[0].length, 8 + 16 + 14 * 24);

  // Nothing stays behind, in main or in the actor.
  const many = run(`${STEPS}pub fnc main(): int {
    val a = spawn Steps();
    ${made}
    for (let int i = 0; i < 9000; set i <- i + 1) { a.send(go); }
    return 0;
  }`);
  assert.equal(many.lines.length, 45_000);
  console.log('ok 9,000 messages of 104 bytes');

  const long = (times, more) => `${TEXT.replace('old + " > " + mail.value', 'mail.value == old')}pub fnc main(): int {
    val a = spawn Log(); let String s = "0123456789abcdef";
    for (let int i = 0; i < ${times}; set i <- i + 1) { set s <- s + s; }
    a.send(s${more}); return 0;
  }`;
  assert.equal(run(long(12, '')).actors[0].mail[0].length, PAGE);
  const big = `define enum Big { None, Two { a: String, b: String } }
define actor A as
  receive(ActorMail<Big> mail): void { stdio.println(1); return; }
end
pub fnc main(): int {
    val a = spawn A(); let String s = "0123456789abcdef";
    for (let int i = 0; i < 11; set i <- i + 1) { set s <- s + s; }
    a.send(Big.Two { a: s, b: "0123456789abcdef" }); a.send(Big.Two { a: s, b: s }); return 0;
  }`;
  for (const [source, sent] of [[long(12, ' + "x"'), 0], [big, 1]]) {
    const program = load(source), main = program.start();
    assert.ok(traps(() => main.main()));
    assert.equal(main.panic_code.value, 3);
    assert.equal(program.actors[0].mail.length, sent);
  }
  console.log('ok a message of 64 KiB, and none that is longer');

  // Two messages wait at the same time; the second one starts before the first goes on.
  const waiting = (payload, show, sends, kind) => `${ENUMS}define ${kind} W as
  state { let int turns = 0; }
  susp receive(ActorMail<${payload}> mail): void {
    await sleeper(1);
    self.handle_state(critical-write |s| -> { s.turns = s.turns + 1; });
    await sleeper(1);
    stdio.println(${show});
  }
end
pub susp fnc main(): int { val a = spawn W(); val one = Leaf.Text { text: "one" + "!", level: Level.High }; ${sends} return 0; }`;
  for (const [payload, show, sends, lines] of [
    ['String', 'mail.value', 'a.send("first" + "!"); a.send("2" + "nd");', ['2nd', 'first!']],
    ['Leaf', 'leaf(mail.value)', 'a.send(one); a.send(Leaf.None);', ['-', 'one!']],
  ]) {
    const program = load(waiting(payload, show, sends, 'actor'));
    const main = program.start();
    const step = (x, handle) => { const status = x.atto_task_resume(handle, 0n); if (status !== 0) return false; x.atto_task_close(handle); return true; };
    const root = main.atto_task_main();
    while (!step(main, root));
    const [a] = program.actors;
    for (let round = 0; round < 500; round++) {
      program.lines.length = 0;
      const handles = a.mail.map((value, turn) => program.deliver(a, value, 2 * round + turn));
      assert.ok(!step(a.x, handles[0]));
      while (!step(a.x, handles[1]));
      while (!step(a.x, handles[0]));
      assert.deepEqual(program.lines, lines);
    }
    console.log(`ok two messages that wait: ${payload}`);
  }

  // A host that breaks the rules cannot make a value that does not exist.
  {
    const a = text.actors[0];
    const utf8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
    const good = (bytes) => { try { utf8.decode(bytes); return true; } catch { return false; } };
    const edge = [0x00, 0x7f, 0x80, 0x8f, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xc1, 0xc2, 0xdf, 0xe0, 0xe1, 0xec, 0xed, 0xee, 0xef, 0xf0, 0xf1, 0xf3, 0xf4, 0xf5, 0xff];
    // A refused text changes nothing in the instance, so one instance can take them all.
    let x = text.fresh(0), turn = 0, bad = 0;
    const check = (bytes) => {
      const value = Buffer.from(bytes), failed = traps(() => text.deliver({ ...a, x }, value, turn++));
      assert.equal(failed, !good(value), value.toString('hex'));
      if (failed) { bad++; new Uint8Array(x.memory.buffer, INBOX, value.length).fill(0); }
    };
    for (const p of edge) { check([p]); for (const q of edge) { check([p, q]); check([0x41, p, q]); } }
    for (const p of edge.filter((b) => b >= 0xe0)) for (const q of edge) for (const r of edge) { check([p, q, r]); check([p, q, r, 0x80]); check([p, q, 0x80, r]); }
    assert.ok(bad > 1000);
    console.log(`ok ${turn} byte sequences, ${bad} of them refused`);
    const word = (at, size) => BigInt(at) << 32n | BigInt(size);
    for (const forged of [0n, word(INBOX - 1, 1), word(INBOX + 1, 1), word(8, 4), word(INBOX, PAGE + 1), word(INBOX, 0xffffffff), -1n]) {
      for (const p of [text, steps]) assert.ok(traps(() => p.fresh(0).actor_receive(0, forged, 0n)), `${forged}`);
    }
  }
  {
    const valid = steps.actors[0].mail[0];
    const words = valid.length / 8;
    let refusals = 0, accepted = 0;
    const attempt = (bytes) => {
      steps.lines.length = 0;
      const x = steps.fresh(0);
      if (traps(() => steps.deliver({ type: 0, x }, bytes, 0))) { refusals++; return false; }
      accepted++; return true;
    };
    assert.ok(attempt(valid));
    for (let size = 0; size < valid.length; size++) assert.ok(!attempt(valid.subarray(0, size)), `${size} bytes`);
    assert.ok(!attempt(Buffer.concat([valid, Buffer.alloc(8)])));
    for (let at = 0; at < words; at++) for (const half of [0, 4]) for (const value of [0, 1, 2, 3, 4, 7, 8, 24, 32, INBOX, 65536, 65537, 0x7fffffff, 0x80000000, 0xfffffff8, 0xffffffff]) {
      const bytes = Buffer.from(valid);
      bytes.writeUInt32LE(value, at * 8 + half);
      attempt(bytes);
    }
    assert.ok(refusals > 300 && accepted > 50, `${refusals} ${accepted}`);
    console.log(`ok damaged records: ${refusals} refused, ${accepted} still valid`);
  }

  const spawned = 'pub fnc main(): int { val a = spawn Steps(); val s = Step.Wait; ';
  ran('a value can be used after it was sent', `${STEPS}${spawned}a.send(s); a.send(s); stdio.println(words(s)); return 0; }`,
    ['wait', 'wait > wait', '0', 'false', '0', 'true', 'wait > wait', '0', 'false', '0', 'true']);
  refused('another enum with the same variants', `define enum Other { Wait, Go { by: int } }\n${STEPS}pub fnc main(): int { val a = spawn Steps(); a.send(Other.Wait); return 0; }`, 'E_TYPE');
  refused('text for an enum', `${STEPS}${spawned}a.send("x"); return 0; }`, 'E_TYPE');
  refused('a number for text', `${TEXT}pub fnc main(): int { val a = spawn Log(); a.send(1); return 0; }`, 'E_TYPE');
  refused('an enum that can hold an object', `define class Crate as
  pub let int n = 1;
end
define enum Held { None, One { crate: Crate } }
define actor A as
  receive(ActorMail<Held> mail): void { stdio.println(1); return; }
end
pub fnc main(): int { return 0; }`, 'E_[A-Z_]+');
} finally {
  rmSync(root, { recursive: true, force: true });
}
