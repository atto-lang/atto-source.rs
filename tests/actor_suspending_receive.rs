//! An actor's `susp receive` can await.
//!
//! atto-spec chapter 25: every live receive has its own logical stack, a wait
//! keeps it, a serial actor starts no message while one is waiting, and an
//! ordinary actor may. Chapter 27: the frames are in the actor's own heap,
//! and its memory is reclaimed when no receive needs it any more.
//! docs/TASK_ABI_V1.md describes the exports used here.
use std::io::Write;
use std::process::{Command, Stdio};

/// Runs `main` and then the mail of every actor, on a virtual clock.
/// Argument: how often the mail of the first actor is delivered.
const HOST: &str = r#"
const fs = require('node:fs');
const repeat = Number(process.argv[1]);
const bytes = fs.readFileSync(0);
if (!WebAssembly.validate(bytes)) throw Error('invalid guest wasm');
const module = new WebAssembly.Module(bytes);
const section = name => new Uint8Array(WebAssembly.Module.customSections(module, name)[0]);
const suspends = section('atto.actor_suspends.v1').slice(1), serial = section('atto.actor_modes').slice(1);
const text = new TextDecoder(), actors = [];
let out = '';
function start() {
  const h = {};
  const atto = {
    print_i64: v => { out += v; }, print_bool: v => { out += v ? 'true' : 'false'; }, print_f64: v => { out += v; },
    print_str: (p, n) => { out += text.decode(new Uint8Array(h.inst.exports.memory.buffer, p, n)); },
    print_newline: () => { out += '\n'; },
    actor_spawn: type => { const inst = start(); inst.exports.actor_init(type); actors.push({type, inst, mail: []}); return actors.length - 1; },
    actor_send: (ref, value) => { actors[ref].mail.push(value); },
  };
  h.inst = new WebAssembly.Instance(module, {atto: Object.fromEntries(WebAssembly.Module.imports(module).map(i => [i.name, atto[i.name]]))});
  return h.inst;
}
// One scheduler: ready turns in order, then the earliest timer.
const ready = [], timers = [];
let now = 0n, order = 0;
function run(x, handle, done) { ready.push({x, stack: [handle], wake: 0n, done}); }
function drain() {
  while (ready.length || timers.length) {
    if (!ready.length) {
      timers.sort((a, b) => a.at < b.at ? -1 : a.at > b.at ? 1 : a.order - b.order);
      const t = timers.shift(); now = t.at; ready.push(t.task);
    }
    const t = ready.shift(), x = t.x;
    for (;;) {
      const h = t.stack.at(-1), status = x.atto_task_resume(h, t.wake);
      t.wake = 0n;
      if (status === 0) { t.wake = x.atto_task_result(h); x.atto_task_close(h); t.stack.pop(); if (!t.stack.length) { t.done(t.wake); break; } }
      else if (status === 1) t.stack.push(x.atto_task_request(h));
      else if (status === 5) { timers.push({at: now + x.atto_task_request(h), order: order++, task: t}); break; }
      else if (status === 6) { ready.push(t); break; }
      else throw Error('unexpected status ' + status);
    }
  }
}
const main = start().exports;
run(main, main.atto_task_main(), v => { out += `main ${v}\n`; });
drain();
const stale = [];
let outcome = 'ok';
for (const a of actors) {
  const x = a.inst.exports, memory = new Uint8Array(x.memory.buffer);
  a.fresh = memory.slice();
  const mail = a === actors[0] ? Array(repeat).fill(a.mail).flat() : a.mail;
  let next = 0;
  const receive = () => {
    if (next === mail.length) return;
    const i = next++;
    if (!suspends[a.type]) { x.actor_receive(a.type, mail[i], BigInt(i)); return receive(); }
    const handle = x.atto_actor_receive(a.type, mail[i], BigInt(i));
    if (stale.length < 1000) stale.push([x, handle]);
    run(x, handle, () => { if (serial[a.type]) receive(); });
    if (!serial[a.type]) receive();
  };
  try { receive(); drain(); } catch (e) { outcome = `panic ${x.panic_code.value}`; break; }
  let held = 0;
  for (let i = 0; i < memory.length; i++) if (memory[i] !== a.fresh[i]) held++;
  out += `held ${held}\n`;
}
if (outcome === 'ok') for (const [x, handle] of stale) {
  let refused = false;
  try { x.atto_task_close(handle); } catch { refused = true; }
  if (!refused) throw Error('an old handle still works');
}
const lines = out.split('\n');
console.log((lines.length > 60 ? lines.slice(-8) : lines).join('\n') + outcome);
"#;

fn run(source: &str, repeat: u32) -> String {
    let wasm = atto_compiler::compile(source).unwrap_or_else(|e| panic!("does not compile: {e}"));
    let mut node = Command::new("node").args(["-e", HOST, &repeat.to_string()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("node is required for guest tests");
    node.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = node.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// Waits longer for the first message than for the second.
fn waits(kind: &str) -> String {
    format!(r#"
define {kind} Waits as
  state {{ let int total = 0; let String log = ""; }}
  susp receive(ActorMail<int> mail): void {{
    val String name = mail.value == 1 ? "one" : "two";
    val String label = name + "!";
    stdio.println("start " + label);
    val int pause = mail.value == 1 ? 30 : 10;
    await sleeper(pause);
    val String old = self.handle_state(critical-read |s| -> s.log);
    val String next = old + label;
    self.handle_state(critical-write |s| -> {{ s.total = s.total + mail.value; s.log = next; }});
    stdio.print("end " + label + " " + self.handle_state(critical-read |s| -> s.log) + " ");
    stdio.print(self.handle_state(critical-read |s| -> s.total));
    stdio.print(" ");
    stdio.println(mail.sequence);
    return;
  }}
end
pub susp fnc main(): int {{ val a = spawn Waits(); a.send(1); a.send(2); return 7; }}
"#)
}

#[test]
fn a_serial_actor_finishes_a_waiting_message_first() {
    assert_eq!(run(&waits("serial actor"), 1),
        "main 7\nstart one!\nend one! one! 1 0\nstart two!\nend two! one!two! 3 1\nheld 8\nok");
}

#[test]
fn an_ordinary_actor_runs_waiting_messages_side_by_side() {
    // Each message keeps its own locals: "one!" is still there after "two!" ended.
    assert_eq!(run(&waits("actor"), 1),
        "main 7\nstart one!\nstart two!\nend two! two! 2 1\nend one! two!one! 3 0\nheld 8\nok");
}

const MANY: &str = r#"
susp fnc twice(int x): int {
  await sleeper(1);
  return x * 2;
}
define serial actor Many as
  state { let int total = 0; let String last = ""; }
  susp receive(ActorMail<int> mail): void {
    val String word = "message with text that fills the heap " + (mail.value == 5 ? "five" : "six");
    val int a = await twice(mail.value);
    val int b = await twice(a);
    for (let int i = 0; i < 3; set i <- i + 1) { await sleeper(1); }
    self.handle_state(critical-write |s| -> { s.total = s.total + b; s.last = word; });
    stdio.print(self.handle_state(critical-read |s| -> s.last));
    stdio.print(" ");
    stdio.println(self.handle_state(critical-read |s| -> s.total));
  }
end
pub susp fnc main(): int { val a = spawn Many(); a.send(5); a.send(6); return 0; }
"#;

#[test]
fn memory_and_frames_come_back_after_every_message() {
    // 40,000 messages with two child frames each; each message allocates about
    // 500 bytes, so the 1 MiB memory would last for about 2,000.
    let out = run(MANY, 20_000);
    let tail: Vec<_> = out.lines().rev().take(3).collect();
    assert_eq!(tail, ["ok", "held 41", "message with text that fills the heap six 880000"], "{out}");
}

#[test]
fn an_enum_with_fields_in_state_outlives_waiting_messages() {
    let source = r#"
define enum Note { Empty, Text { text: String, n: int } }
fnc text(Note n): String { return match n over on Note.Empty -> "empty", on Note.Text { text, n } -> text end; }
fnc number(Note n): int { return match n over on Note.Empty -> 0, on Note.Text { text, n } -> n end; }
define KIND Many as
  state { let Note note = Note.Empty; let String word = ""; }
  susp receive(ActorMail<int> mail): void {
    val String word = "message with text that fills the heap " + (mail.value == 5 ? "five" : "six");
    await sleeper(1);
    val int old = number(self.handle_state(critical-read |s| -> s.note));
    val made = Note.Text { text: word, n: old + mail.value };
    self.handle_state(critical-write |s| -> { s.note = made; s.word = word; });
    await sleeper(1);
    stdio.print(text(self.handle_state(critical-read |s| -> s.note)) + " " + self.handle_state(critical-read |s| -> s.word) + " ");
    stdio.println(number(self.handle_state(critical-read |s| -> s.note)));
  }
end
pub susp fnc main(): int { val a = spawn Many(); a.send(5); a.send(6); return 0; }
"#;
    let text = "message with text that fills the heap six";
    // An ordinary actor starts every message at once, and each needs a frame.
    for (kind, repeat) in [("serial actor", 10_000), ("actor", 20)] {
        let out = run(&source.replace("KIND", kind), repeat);
        let tail: Vec<_> = out.lines().rev().take(3).collect();
        assert_eq!((tail[0], tail[2]), ("ok", format!("{text} {text} {}", 11 * repeat).as_str()), "{out}");
        assert!(tail[1].strip_prefix("held ").unwrap().parse::<u32>().unwrap() < 120, "{out}");
    }
}

#[test]
fn a_message_that_needs_too_much_memory_fails_the_actor() {
    let source = MANY.replace("await sleeper(1); }", "await sleeper(1); set big <- big + big; }")
        .replace("    val int a =", "    let String big = word;\n    for (let int i = 0; i < 13; set i <- i + 1) { set big <- big + big; }\n    val int a =");
    assert!(run(&source, 1).ends_with("panic 3"));
}

#[test]
fn a_bool_message_and_a_plain_receive_share_a_module() {
    let source = r#"
define serial actor Flag as
  state { let bool seen = false; }
  susp receive(ActorMail<bool> mail): void {
    await sleeper(1);
    self.handle_state(critical-write |s| -> { s.seen = mail.value; });
    stdio.println(self.handle_state(critical-read |s| -> s.seen));
  }
end
define actor Plain as
  state { let String text = ""; }
  receive(ActorMail<int> mail): void {
    val String next = self.handle_state(critical-read |s| -> s.text) + "x";
    self.handle_state(critical-write |s| -> { s.text = next; });
    stdio.println(next);
  }
end
pub susp fnc main(): int {
  val f = spawn Flag(); val p = spawn Plain();
  f.send(true); p.send(1); p.send(2); f.send(false);
  return 0;
}
"#;
    assert_eq!(run(source, 1), "main 0\ntrue\nfalse\nheld 0\nx\nxx\nheld 2\nok");
}

#[test]
fn only_a_susp_receive_awaits_and_only_outside_critical_scopes() {
    let code = |source: &str| atto_compiler::compile(source).unwrap_err().code;
    let serial = waits("serial actor");
    for (from, to, expected) in [
        ("susp receive", "receive", "E_UNSUPPORTED"),
        ("pub susp fnc main", "pub fnc main", "E_SUSPEND"),
        ("s.log = next;", "s.log = next; await sleeper(1);", "E_STATE_BORROW"),
        ("await sleeper(pause);", "do task { stdio.println(1); };", "E_UNSUPPORTED"),
        ("await sleeper(pause);", "val t = task { return 1; }; val r = await t;", "E_UNSUPPORTED"),
    ] {
        assert!(serial.contains(from), "{from}");
        assert_eq!(code(&serial.replace(from, to)), expected, "{to}");
    }
}

#[test]
fn a_trap_around_an_await_in_a_receive_is_refused() {
    let error = atto_compiler::compile(r#"
susp fnc bad(int n): int { if n > 0 { throw new Error("x"); } return 1; }
define actor A as
  state { let int total = 0; }
  susp receive(ActorMail<int> mail): void {
    val r = trap! await bad(1);
    if r.is_err() { stdio.println("caught"); }
  }
end
pub fnc main(): int { val a = spawn A(); return 0; }
"#).unwrap_err();
    assert_eq!(error.code, "E_UNSUPPORTED", "{error}");
    assert!(error.message.contains("trap cannot catch"), "{error}");
}

/// Its task could outlive the message, whose memory is reclaimed.
#[test]
fn a_receive_cannot_call_a_function_that_starts_a_task() {
    for (statement, code) in [
        ("val n = await start(1);", "E_UNSUPPORTED"),
        ("val n = await ready(); fire(n);", "E_UNSUPPORTED"),
        ("val n = await ready(); if n > 0 { outer(n); }", "E_UNSUPPORTED"),
        // Without an await the receive runs in one turn.
        ("fire(1);", "E_SUSPEND"),
    ] {
        let source = format!(r#"
fnc start(int n): Future<int> {{ return task {{ return n; }}; }}
fnc fire(int n): void {{ do task {{ stdio.println(n); }}; }}
fnc outer(int n): void {{ fire(n); }}
susp fnc ready(): int {{ return 1; }}
define actor A as
  state {{ let int total = 0; }}
  susp receive(ActorMail<int> mail): void {{ {statement} }}
end
pub susp fnc main(): int {{ val a = spawn A(); return 0; }}
"#);
        let error = atto_compiler::compile(&source).expect_err(statement);
        assert_eq!(error.code, code, "{statement}: {error}");
        assert!(error.message.contains("starts a task"), "{statement}: {error}");
    }
}
