// Actors that use an enum of their file (atto-spec decisions/2026-12-31-plain-data-enums-in-actors.md).
// usage: node tests/actor_enums.mjs <attoc>
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const attoc = resolve(process.argv[2]);
const root = mkdtempSync(join(tmpdir(), 'atto-actor-enums-'));

const LEVEL = `define enum Level as Low Mid High end
define enum Step { Wait, Go { by: int, to: Level } }
fnc rank(Level l): int { return match l over on Level.Low -> 1, on Level.Mid -> 2, on Level.High -> 3 end; }
fnc next(Level l): Level { return l == Level.Low ? Level.Mid : Level.High; }
fnc steps(Step s): int { return match s over on Step.Wait -> 0, on Step.Go { by, to } -> by end; }
`;
const actor = (payload, body, rest = '') => `${LEVEL}define actor Meter as
  receive(ActorMail<${payload}> mail): void { ${body} return; }
  ${rest}
end
`;

function compile(source) {
  const input = join(root, 'program.atto'), output = join(root, 'program.wasm');
  rmSync(output, { force: true });
  writeFileSync(input, source);
  const result = spawnSync(attoc, [input, '-o', output], { encoding: 'utf8', timeout: 30_000 });
  return result.status === 0 ? { wasm: readFileSync(output) } : { error: result.stderr };
}

/** Runs main, then the mail of every actor in order. Returns the printed lines and the mail. */
function run(source) {
  const { wasm, error } = compile(source);
  assert.ok(wasm, error);
  const module = new WebAssembly.Module(wasm);
  const lines = [], actors = [], mail = [];
  let memory, line = '';
  const atto = {
    print_i64: (v) => { line += v; },
    print_bool: (v) => { line += v !== 0; },
    print_str: (at, size) => { line += Buffer.from(memory.buffer, at, size).toString(); },
    print_newline: () => { lines.push(line); line = ''; },
    actor_spawn: (type) => actors.push(type) - 1,
    actor_send: (to, value) => { mail.push([to, value]); },
  };
  const instance = () => new WebAssembly.Instance(module, { atto }).exports;
  const main = instance();
  memory = main.memory;
  assert.equal(main.main(), 0n);
  const own = actors.map((type) => { const actor = instance(); actor.actor_init(type); return actor; });
  mail.forEach(([to, value], turn) => { memory = own[to].memory; own[to].actor_receive(actors[to], value, BigInt(turn)); });
  return { lines, mail: mail.map(([, value]) => value), own };
}

const ran = (name, source, lines) => { const got = run(source); assert.deepEqual(got.lines, lines, name); console.log(`ok ${name}`); return got; };
const refused = (name, source, code) => {
  const { error } = compile(source);
  assert.ok(error, `${name}: must be refused`);
  assert.match(error, new RegExp(`: ${code.source?.slice(1) ?? code}[A-Z_]*: `), name);
  console.log(`ok ${name}`);
};

try {
  const mailed = ran('an enum as mail', `${actor('Level', 'stdio.println(rank(mail.value)); stdio.println(mail.value == Level.Mid);')}
pub fnc main(): int { val m = spawn Meter(); m.send(Level.High); m.send(Level.Mid); val l = Level.Low; m.send(l); m.send(l); return 0; }`,
  ['3', 'false', '2', 'true', '1', 'false', '1', 'false']);
  assert.deepEqual(mailed.mail, [2n, 1n, 0n, 0n], 'mail is the number of the variant');
  // A host cannot make a variant that does not exist.
  for (const forged of [3n, -1n, 1n << 32n]) assert.throws(() => mailed.own[0].actor_receive(0, forged, 9n), WebAssembly.RuntimeError, `${forged}`);

  ran('an enum with fields in the code', `${actor('int', `
    let Step s = Step.Wait;
    if mail.value > 1 then set s <- Step.Go { by: mail.value, to: next(Level.Mid) }; fi
    stdio.println(self.size(s));`, `fnc size(Step s): int { return match s over on Step.Wait -> 0, on Step.Go { by, to } -> by * rank(to) end; }`)}
pub fnc main(): int { val m = spawn Meter(); m.send(1); m.send(5); return 0; }`, ['0', '15']);

  for (const kind of ['actor', 'serial actor']) ran(`an enum as state of ${/^[aeiou]/.test(kind) ? 'an' : 'a'} ${kind}`, `${LEVEL}define ${kind} Meter as
  state { let Level level = Level.Low; let int count = 0; val Level limit = Level.High; }
  receive(ActorMail<Level> mail): void using state.read, state.write {
    val before = self.handle_state(critical-read |s| -> s.level);
    val sent = mail.value;
    self.handle_state(critical-write |s| -> { s.level = sent; s.count += 1; });
    val now = self.handle_state(critical-read |s| -> s.level);
    stdio.println(rank(before) * 10 + rank(now));
    stdio.println(now == self.handle_state(critical-read |s| -> s.limit));
  }
end
pub fnc main(): int { val a = spawn Meter(); val b = spawn Meter(); a.send(Level.High); a.send(Level.Mid); b.send(Level.Mid); return 0; }`,
  ['13', 'true', '32', 'false', '12', 'false']);

  for (const kind of ['actor', 'serial actor']) ran(`an enum with fields as state of ${/^[aeiou]/.test(kind) ? 'an' : 'a'} ${kind}`, `define enum Note { Empty, Text { text: String, step: Step } }
${LEVEL}fnc show(Note n): String { return match n over on Note.Empty -> "empty", on Note.Text { text, step } -> text end; }
fnc size(Note n): int { return match n over on Note.Empty -> 0, on Note.Text { text, step } -> steps(step) end; }
define ${kind} Meter as
  state { let Note note = Note.Empty; val Note first = Note.Text { text: "first", step: Step.Go { by: 7, to: Level.Low } }; let String word = "w"; }
  receive(ActorMail<int> mail): void using state.read, state.write {
    val before = self.handle_state(critical-read |s| -> s.note);
    val String word = self.handle_state(critical-read |s| -> s.word) + "x";
    val made = Note.Text { text: word + "!", step: Step.Go { by: mail.value, to: Level.High } };
    self.handle_state(critical-write |s| -> { s.note = made; s.word = word; });
    val now = self.handle_state(critical-read |s| -> s.note);
    stdio.println(show(before) + " " + show(now));
    stdio.println(size(before) * 100 + size(now));
    stdio.println(now == made);
    stdio.println(size(self.handle_state(critical-read |s| -> s.first)));
  }
end
pub fnc main(): int { val a = spawn Meter(); val b = spawn Meter(); a.send(1); a.send(2); b.send(3); a.send(4); return 0; }`,
  ['empty wx!', '1', 'true', '7', 'wx! wxx!', '102', 'true', '7', 'empty wx!', '3', 'true', '7', 'wxx! wxxx!', '204', 'true', '7']);

  ran('a variant written in a critical block', `${actor('int', `
    val n = mail.value;
    self.handle_state(critical-write |s| -> { s.level = Level.High; s.step = Step.Go { by: n * 2, to: Level.Mid }; });
    stdio.println(rank(self.handle_state(critical-read |s| -> s.level)) + steps(self.handle_state(critical-read |s| -> s.step)));
    self.handle_state(critical-write |s| -> { s.step = Step.Wait; s.level = Level.Low; });
    stdio.println(steps(self.handle_state(critical-read |s| -> s.step)));`, 'state { let Level level = Level.Low; let Step step = Step.Wait; }')}
pub fnc main(): int { val m = spawn Meter(); m.send(1); m.send(5); return 0; }`, ['5', '0', '13', '0']);

  // The memory of each turn is given back, also that of the records.
  const turns = 20_000;
  const many = run(`${actor('int', `
    let int n = 0;
    for (let int i = 0; i < 50; i++) { val s = Step.Go { by: i, to: Level.Low }; n += steps(s); }
    if mail.value == 1 then stdio.println(n); fi`)}
pub fnc main(): int { val m = spawn Meter(); m.send(1); return 0; }`);
  for (let turn = 1; turn < turns; turn += 1) many.own[0].actor_receive(0, 0n, BigInt(turn));
  assert.deepEqual(many.lines, ['1225']);
  console.log(`ok ${turns} turns with records`);

  const spawned = 'pub fnc main(): int { val m = spawn Meter(); m.send(1); return 0; }';
  const owning = 'define class Crate as\n  pub let int n = 1;\nend\ndefine enum Held { None, One { box: Crate } }\n';
  refused('an enum that can hold an object', `${owning}${actor('int', 'val h = Held.None; stdio.println(1);')}${spawned}`, 'E_ISOLATION');
  refused('a parameter of an enum that can hold an object', `${owning}${actor('int', 'stdio.println(1);', 'fnc f(Held h): int { return 1; }')}${spawned}`, 'E_ISOLATION');
  refused('a class is still refused', `${owning}${actor('int', 'val b = new Crate(); stdio.println(b.n);')}${spawned}`, 'E_ISOLATION');
  refused('another enum with the same variants as mail', `define enum Other as Low Mid High end\n${actor('Level', 'stdio.println(rank(mail.value));')}
pub fnc main(): int { val m = spawn Meter(); m.send(Other.Low); return 0; }`, 'E_TYPE');
  refused('an int as mail for an enum', `${actor('Level', 'stdio.println(rank(mail.value));')}${spawned}`, 'E_TYPE');
  refused('an enum that can hold an object as state', `${owning}${actor('int', 'stdio.println(1);', 'state { let Held held = Held.None; }')}${spawned}`, 'E_UNSUPPORTED_TYPE');
  refused('another enum with fields as the value of state', `define enum Other { Wait, Go { by: int } }\n${actor('int', 'stdio.println(1);', 'state { let Step step = Other.Wait; }')}${spawned}`, 'E_TYPE');
  refused('a call in a critical block', `${actor('int', 'self.handle_state(critical-write |s| -> { s.step = Step.Go { by: rank(Level.Low), to: Level.Low }; });', 'state { let Step step = Step.Wait; }')}${spawned}`, 'E_STATE_BORROW');
  refused('a field of a local in a critical block', `${actor('int', 'val xs = [1, 2]; self.handle_state(critical-write |s| -> { s.n = xs.length; });', 'state { let int n = 0; }')}${spawned}`, 'E_STATE_BORROW');
  refused('a change of a field inside state', `${actor('int', 'self.handle_state(critical-write |s| -> { s.step.by = 2; });', 'state { let Step step = Step.Wait; }')}${spawned}`, /^E_/);
  for (const op of ['borrow!', 'take!']) refused(`${op} of an enum in state`, `${actor('int', `val x = self.handle_state(critical-read |s| -> ${op} s.step); stdio.println(steps(x));`, 'state { let Step step = Step.Wait; }')}${spawned}`, /^E_/);
  refused('another enum as the value of state', `define enum Other as Low Mid High end\n${actor('int', 'stdio.println(1);', 'state { let Level level = Other.Low; }')}${spawned}`, 'E_TYPE');
  refused('an enum with fields as mail', `${actor('Step', 'stdio.println(1);')}pub fnc main(): int { return 0; }`, 'E_UNSUPPORTED_TYPE');
} finally {
  rmSync(root, { recursive: true, force: true });
}
