//! Typed startup values for one actor: `init { ... }`, `self.take_init()` and
//! `spawn A() with { init { ... } }` (atto-spec language/actor-spawn-options-v1.md,
//! "Integer startup profile and recovery").
use std::io::Write;
use std::process::{Command, Stdio};

/// Runs `main`, then delivers the mail in order. A failed receive replaces the
/// actor, which restores the previous committed state after startup, at most `limit` times.
const HOST: &str = r#"
const limit = Number(process.argv[1]);
const module = new WebAssembly.Module(require('node:fs').readFileSync(0));
const actors = [], mail = [], seen = [];
let line = '';
function start(child) {
  let ticket = 0n;
  const atto = {
    print_i64: v => { line += v; },
    print_newline: () => { line += '\n'; },
    actor_spawn_init: (type, ...values) => {
      if (actors.length >= 16) throw Error('actor limit');
      const own = start(true);
      own.actor_init(type, ...values);
      actors.push({type, values, own, turn: 0n, restarts: 0});
      return actors.length - 1;
    },
    actor_send: (to, value) => { mail.push([to, value]); },
    state_register: () => {},
    state_enter: () => ++ticket,
    state_leave: () => {},
  };
  return seen[seen.push(new WebAssembly.Instance(module, {atto}).exports) - 1];
}
let outcome = 'ok';
try {
  start(false).main();
  for (const [to, value] of mail) {
    const a = actors[to];
    const key = "atto_checkpoint_v1_"+a.type;
    const saved = a.own[key].value;
    try { a.own.actor_receive(a.type, value, a.turn++); }
    catch (e) {
      if (a.restarts++ === limit) throw e;
      a.own = start(true);
      a.own.actor_init(a.type, ...a.values);
      a.own[key].value = saved;
      a.turn = 0n;
    }
  }
} catch (e) {
  const codes = seen.map(x => x.panic_code?.value ?? 0).filter(Boolean);
  if (!(e instanceof WebAssembly.RuntimeError) || !codes.length) throw e;
  outcome = 'panic ' + codes.at(-1);
}
console.log(outcome + ' | ' + line);
"#;

const SOURCE: &str = r#"
define actor Worker as
  init { int seed; int step; }
  state { let int total; }
  on_start(): void {
    const data = self.take_init();
    self.handle_state(critical-write |s| -> { s.total = data.seed - data.step; });
    return;
  }
  receive(ActorMail<int> mail): void {
    self.handle_state(critical-write |s| -> { s.total = s.total + mail.value; });
    stdio.print(self.handle_state(critical-read |s| -> s.total));
    return;
  }
end
fnc mark(int x): int { stdio.print(x); return x; }
fnc calculate(int x): int { return x + 2; }
pub fnc main(): int {
  let int step = 2;
  val a = spawn Worker() with { init { step = mark(step); seed = mark(calculate(42)); } };
  set step <- 9;
  a.send(0);
  return 0;
}
"#;

fn change(source: &str, from: &str, to: &str) -> String {
    assert!(source.contains(from), "{from}");
    source.replace(from, to)
}

fn run(source: &str, restarts: u32) -> String {
    let wasm = atto_compiler::compile(source).unwrap_or_else(|e| panic!("does not compile: {e}\n{source}"));
    let mut node = Command::new("node")
        .args(["-e", HOST, &restarts.to_string()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("node is required for guest tests");
    node.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = node.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[test]
fn startup_values_are_evaluated_once_in_source_order() {
    // 2 and 44 are printed by `mark`; 42 is the started state.
    assert_eq!(run(SOURCE, 0), "ok | 24442");
    let computed = change(SOURCE, "data.seed - data.step", "(data.seed - data.step) * 2 + 1");
    assert_eq!(run(&computed, 0), "ok | 24485");
}

#[test]
fn each_actor_keeps_the_values_from_its_own_spawn() {
    let two = change(SOURCE, "a.send(0);",
        "val b = spawn Worker() with { init { seed = 58; step = step; } }; a.send(0); b.send(0);");
    assert_eq!(run(&two, 0), "ok | 2444249");
}

#[test]
fn a_replacement_restores_the_last_commit_after_startup() {
    // 42 + 4 is 46. Each overflow restores the last committed total.
    let faults = |n: usize| change(SOURCE, "a.send(0);",
        &format!("a.send(4); {}", "a.send(9223372036854775807); a.send(2); ".repeat(n)));
    assert_eq!(run(&faults(16), 16), format!("ok | 24446{}", (1..=16).map(|i|(46+2*i).to_string()).collect::<String>()));
    assert_eq!(run(&faults(1), 0), "panic 1 | 24446");
    assert_eq!(run(&faults(17), 16), format!("panic 1 | 24446{}", (1..=16).map(|i|(46+2*i).to_string()).collect::<String>()));
}

#[test]
fn a_failed_startup_never_receives_mail() {
    let bad = change(SOURCE, "data.seed - data.step", "data.seed + 9223372036854775807");
    assert_eq!(run(&bad, 16), "panic 1 | 244");
}

#[test]
fn up_to_256_fields_are_accepted() {
    let with = |n: usize| {
        let fields = (0..n).map(|i| format!("int f{i};")).collect::<Vec<_>>().join(" ");
        let values = (0..n).map(|i| format!("f{i} = {i};")).collect::<Vec<_>>().join(" ");
        let s = change(SOURCE, "int seed; int step;", &fields);
        let s = change(&s, "step = mark(step); seed = mark(calculate(42));", &values);
        change(&s, "data.seed - data.step", &format!("data.f0 + data.f{}", n - 1))
    };
    assert_eq!(run(&with(32), 0), "ok | 31");
    assert_eq!(run(&with(256), 0), "ok | 255");
    assert_eq!(atto_compiler::compile(&with(257)).unwrap_err().code, "E_INIT_LIMIT");
}

#[test]
fn invalid_startups_are_refused() {
    let write = "self.handle_state(critical-write |s| -> { s.total = data.seed - data.step; });";
    for (from, to, code) in [
        ("step = mark(step);", "", "E_INIT_MISSING"),
        ("step = mark(step);", "extra = 1;", "E_INIT_UNKNOWN"),
        ("step = mark(step);", "seed = 1;", "E_SPAWN_OPTION_DUPLICATE"),
        ("step = mark(step);", "step = true;", "E_TYPE"),
        ("step = mark(step);", "step = [1, 2];", "E_INIT_TYPE"),
        (" with { init { step = mark(step); seed = mark(calculate(42)); } }", "", "E_INIT_MISSING"),
        ("int step; }", "int seed; }", "E_INIT_DUPLICATE"),
        ("int step; }", "bool step; }", "E_INIT_TYPE"),
        ("const data", "let data", "E_INIT_TAKE"),
        ("take_init()", "take_init(1)", "E_INIT_TAKE"),
        ("data.step", "data.bad", "E_INIT_UNKNOWN"),
        (write, "const again = self.take_init();", "E_INIT_SCHEMA"),
        ("stdio.print(self", "const later = self.take_init(); stdio.print(self", "E_INIT_TAKE"),
        (write, "self.total = data.seed - data.step;", "E_SEALED"),
        ("self.handle_state(critical-read |s| -> s.total)", "self.total", "E_SEALED"),
    ] {
        let source = change(SOURCE, from, to);
        match atto_compiler::compile(&source) {
            Ok(_) => panic!("accepted: {from} -> {to}"),
            Err(e) => assert_eq!(e.code, code, "{from} -> {to}: {e}"),
        }
    }
}

#[test]
fn a_startup_value_may_use_a_checked_division() {
    let divided = change(SOURCE, "calculate(42)", "Integer.div_trunc(calculate(82), step)");
    // 84 divided by 2 is 42, and the started state is 42 - 2.
    assert_eq!(run(&divided, 0), "ok | 24240");
    // A zero divisor is an ordinary error in the caller.
    let by_zero = change(&divided, "let int step = 2;", "let int step = 0;");
    assert!(run(&by_zero, 0).starts_with("panic "), "{}", run(&by_zero, 0));
}

#[test]
fn independent_schemas_bind_their_own_slots() {
    let other=SOURCE.split("fnc mark").next().unwrap()
        .replace("Worker","Other").replace("int seed; int step;","int start;")
        .replace("data.seed - data.step","data.start");
    let s=format!("{other}{}",change(SOURCE,"a.send(0);",
        "val b = spawn Other() with { init { start = 7; } }; a.send(0); b.send(0);"));
    assert_eq!(run(&s,0),"ok | 244427");
}

#[test]
fn nested_startup_uses_typed_child_site() {
    let child=SOURCE.split("fnc mark").next().unwrap().replace("Worker","Child");
    let parent=change(SOURCE,"stdio.print(self.handle_state(critical-read |s| -> s.total));",
        "val b = spawn Child() with { init { step = 2; seed = mail.value; } }; b.send(0);");
    let s=format!("{child}{parent}");
    assert_eq!(run(&s,0),"ok | 244-2");
}
