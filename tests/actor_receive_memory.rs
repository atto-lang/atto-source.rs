//! An actor's private heap is reclaimed after every receive.
//!
//! atto-spec chapter 27: memory a turn no longer needs is reclaimed at a
//! deterministic point and scrubbed before it is reused. In this profile actor
//! fields and mail are `int` or `bool`, so nothing a receive allocates can
//! outlive it. Without the reclaim an actor that joins Strings fails with
//! panic 3 (heap exhausted) after a few thousand messages.
use std::io::Write;
use std::process::{Command, Stdio};

/// Runs `main`, then `turns` receives on the first spawned actor with the mail
/// values 0, 1, 2, ... A failing turn prints `panic <code> at <turn>`.
/// `held` is the number of nonzero bytes after the literals: what the last
/// receive left behind in the actor's memory.
const HOST: &str = r#"
const fs = require('node:fs');
const turns = Number(process.argv[1]);
const bytes = fs.readFileSync(0);
if (!WebAssembly.validate(bytes)) throw Error('invalid guest wasm');
const module = new WebAssembly.Module(bytes);
const actors = [];
let line = '', last = '', printed = 0;
const text = new TextDecoder();
function start() {
  const h = {}, seen = new Set();
  let ticket = 0n;
  const atto = {
    print_i64: v => { line += v; },
    print_bool: v => { line += v ? 'true' : 'false'; },
    print_f64: v => { line += v; },
    print_str: (p, n) => { line += text.decode(new Uint8Array(h.inst.exports.memory.buffer, p, n)); },
    print_newline: () => { last = line; line = ''; printed++; },
    actor_spawn: type => { const inst = start(); inst.exports.actor_init(type); actors.push({type, inst}); return actors.length - 1; },
    actor_send: () => {},
    // The rule of tests/browser/state-runtime.mjs: an address is registered once.
    state_register: p => { if (seen.has(p)) throw Error('state pointer reused'); seen.add(p); },
    state_enter: () => ++ticket,
    state_leave: () => {},
  };
  const need = WebAssembly.Module.imports(module).map(i => [i.name, atto[i.name]]);
  h.inst = new WebAssembly.Instance(module, {atto: Object.fromEntries(need)});
  return h.inst;
}
const main = start();
const result = main.exports.main?.();
if (!actors.length) { const inst = start(); inst.exports.actor_init(0); actors.push({type: 0, inst}); }
const {type, inst} = actors[0];
const memory = new Uint8Array(inst.exports.memory.buffer);
const fresh = memory.slice();
let outcome = 'ok';
for (let i = 0; i < turns; i++) {
  try { inst.exports.actor_receive(type, BigInt(i), BigInt(i)); }
  catch (e) { outcome = `panic ${inst.exports.panic_code.value} at ${i}`; break; }
}
let held = 0;
for (let i = 0; i < memory.length; i++) if (memory[i] !== fresh[i]) held++;
console.log(`${outcome} | main ${result} | printed ${printed} | last ${last} | held ${held}`);
"#;

fn run(source: &str, turns: u32) -> String {
    let wasm = atto_compiler::compile(source).unwrap_or_else(|e| panic!("does not compile: {e}"));
    let mut node = Command::new("node")
        .args(["-e", HOST, &turns.to_string()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("node is required for guest tests");
    node.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = node.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

const JOIN: &str = r#"
define actor Log as
  state { let int count = 0; }
  receive(ActorMail<int> mail): void {
    val String kind = mail.value < 500 ? "low" : "high";
    self.handle_state(critical-write |s| -> { s.count = s.count + 1; });
    stdio.println("a message that carries a " + kind + " number");
  }
end
pub fnc main(): int { val a = spawn Log(); a.send(1); return 0; }
"#;

#[test]
fn strings_joined_in_a_receive_are_reclaimed_after_it() {
    // Joins about 7 MB in total through a 1 MiB memory.
    assert_eq!(run(JOIN, 100_000),
        "ok | main 0 | printed 100000 | last a message that carries a high number | held 0");
}

#[test]
fn a_receive_that_reads_its_string_after_many_turns_sees_its_own_text() {
    // Growing text: the size differs per turn, so a wrong mark or a missed
    // byte would show as another turn's text.
    let source = r#"
define actor Grow as
  receive(ActorMail<int> mail): void {
    let String s = "x";
    for (let int i = 0; i < 40; set i <- i + 1) { set s <- s + "ab"; }
    stdio.println(s);
  }
end
pub fnc main(): int { val a = spawn Grow(); a.send(1); return 0; }
"#;
    assert_eq!(run(source, 5_000),
        format!("ok | main 0 | printed 5000 | last x{} | held 0", "ab".repeat(40)));
}

#[test]
fn one_receive_still_fails_when_it_needs_more_than_the_memory() {
    // Reclaiming between turns must not hide exhaustion inside one turn.
    let source = r#"
define actor Big as
  receive(ActorMail<int> mail): void {
    let String s = "0123456789abcdef";
    for (let int i = 0; i < 20; set i <- i + 1) { set s <- s + s; }
    stdio.println("unreachable");
  }
end
pub fnc main(): int { val a = spawn Big(); a.send(1); return 0; }
"#;
    let out = run(source, 1);
    assert!(out.starts_with("panic 3 at 0 | main 0 | printed 0 "), "{out}");
}

/// An actor that joins Strings, beside other features of the same module.
fn beside(rest: &str) -> String {
    let actor = JOIN.split("pub fnc main").next().unwrap();
    run(&format!("{rest}\n{actor}\n{}", if rest.contains(" main()") { "" } else {
        "pub fnc main(): int { val a = spawn Log(); a.send(1); return 0; }"
    }), 50_000)
}

const JOINED: &str = "printed 50000 | last a message that carries a high number | held 0";

#[test]
fn an_actor_is_reclaimed_beside_a_generator() {
    let out = beside(r#"
fnc *gen values(): Generator<int> { yield 20; yield 22; }
pub fnc main(): int {
  val a = spawn Log(); a.send(1);
  let sum = 0;
  for value in values() do
    sum += value;
  done
  return sum;
}"#);
    assert_eq!(out, format!("ok | main 42 | {JOINED}"));
}

#[test]
fn an_actor_is_reclaimed_beside_a_suspending_main() {
    // The host drives a task main through another ABI; here only the actor runs.
    let out = beside(r#"
susp fnc work(int n): int { await sleeper(1ms); return n; }
pub susp fnc main(): int { val a = spawn Log(); a.send(1); val x = await work(2); return x; }"#);
    assert_eq!(out, format!("ok | main undefined | {JOINED}"));
}

const COUNTER: &str = r#"
define state container Counter as
  state { let int count: 0; }
  pub increment(int amount): void {
    handle_state(critical |s| -> { s.count = s.count + amount; });
  }
end"#;

#[test]
fn an_actor_is_reclaimed_beside_a_state_container() {
    assert_eq!(beside(COUNTER), format!("ok | main 0 | {JOINED}"));
}

#[test]
fn an_actor_cannot_create_a_state_container() {
    // The host refuses a container address that comes back without being
    // retired. If actors may create containers one day, the reclaim has to
    // retire them first (reclaims_after_receive in src/wasm.rs).
    let error = atto_compiler::compile(&format!(r#"{COUNTER}
define actor Log as
  receive(ActorMail<int> mail): void {{ val counter = new Counter(); counter.increment(2); }}
end
pub fnc main(): int {{ val a = spawn Log(); a.send(1); return 0; }}"#)).unwrap_err();
    assert!(error.to_string().contains("E_ISOLATION"), "{error}");
}

const TEXT_STATE: &str = r#"
define actor Keep as
  state { let String first = "start"; let int turns = 0; let String second = ""; let float ratio = 0.5; let String third = "é"; }
  receive(ActorMail<int> mail): void {
    val int step = Integer.mod(mail.value, 7);
    val String a = self.handle_state(critical-read |s| -> s.first);
    val String b = self.handle_state(critical-read |s| -> s.second);
    val String c = self.handle_state(critical-read |s| -> s.third);
    val String waste = a + b + c + "!";
    if step == 0 { val String n = b + "ab"; self.handle_state(critical-write |s| -> { s.first = n; }); }
    if step == 1 { self.handle_state(critical-write |s| -> { s.second = a; s.third = a; }); }
    if step == 2 { val String n = c + "你"; self.handle_state(critical-write |s| -> { s.third = n; }); }
    if step == 3 { self.handle_state(critical-write |s| -> { s.first = c; s.third = b; }); }
    if step == 4 { val String n = a + b; self.handle_state(critical-write |s| -> { s.second = n; }); }
    if step == 5 { self.handle_state(critical-write |s| -> { s.first = ""; }); }
    if step == 6 && Integer.mod(mail.value, 4) == 0 { self.handle_state(critical-write |s| -> { s.second = "s"; s.third = ""; }); }
    self.handle_state(critical-write |s| -> { s.turns = s.turns + 1; s.ratio = s.ratio + 0.25; });
    stdio.print(self.handle_state(critical-read |s| -> s.first)); stdio.print("|");
    stdio.print(self.handle_state(critical-read |s| -> s.second)); stdio.print("|");
    stdio.print(self.handle_state(critical-read |s| -> s.third)); stdio.print("|");
    stdio.print(self.handle_state(critical-read |s| -> s.turns)); stdio.print("|");
    stdio.println(self.handle_state(critical-read |s| -> s.ratio));
  }
end
pub fnc main(): int { val a = spawn Keep(); a.send(1); return 0; }
"#;

/// The same steps on Rust Strings, and the bytes the fields need when fields
/// that were assigned the same text share it.
fn text_model(turns: u32) -> (String, usize) {
    use std::rc::Rc;
    let text = |s: &str| -> Rc<str> { s.into() };
    let literal = text("");
    let (mut a, mut b, mut c) = (text("start"), literal.clone(), text("é"));
    let mut made: Vec<Rc<str>> = Vec::new();
    let mut joined = |s: String| { let t: Rc<str> = s.into(); made.push(t.clone()); t };
    for mail in 0..turns {
        match mail % 7 {
            0 => a = joined(format!("{b}ab")),
            1 => { b = a.clone(); c = a.clone(); }
            2 => c = joined(format!("{c}你")),
            3 => { let old = b.clone(); a = c.clone(); c = old; }
            4 => b = joined(format!("{a}{b}")),
            5 => a = literal.clone(),
            _ if mail % 4 == 0 => { b = text("s"); c = literal.clone(); }
            _ => {}
        }
    }
    let mut kept: Vec<Rc<str>> = Vec::new();
    for field in [&a, &b, &c] {
        if made.iter().any(|m| Rc::ptr_eq(m, field)) && !kept.iter().any(|k| Rc::ptr_eq(k, field)) {
            kept.push(field.clone());
        }
    }
    let held = kept.iter().map(|k| k.len()).sum();
    (format!("{a}|{b}|{c}|{turns}|{}", 0.5 + 0.25 * f64::from(turns)), held)
}

#[test]
fn string_fields_keep_their_text_and_nothing_else_stays() {
    // `held` counts exactly the bytes of the texts in the fields.
    for turns in (1..60).chain([1000, 1001, 1002, 1003, 20_000]) {
        let (last, held) = text_model(turns);
        assert_eq!(run(TEXT_STATE, turns),
            format!("ok | main 0 | printed {turns} | last {last} | held {held}"), "{turns} turns");
    }
}

#[test]
fn a_replaced_text_gives_its_memory_back() {
    // 2,000 texts of 64 KiB through a 1 MiB memory.
    let source = r#"
define actor Last as
  state { let String text = ""; }
  receive(ActorMail<int> mail): void {
    let String s = Integer.mod(mail.value, 2) == 0 ? "even....even....even....even...." : "odd.....odd.....odd.....odd.....";
    for (let int i = 0; i < 11; set i <- i + 1) { set s <- s + s; }
    val String made = s;
    self.handle_state(critical-write |s| -> { s.text = made; });
    val String now = self.handle_state(critical-read |s| -> s.text);
    stdio.println(now.starts_with("odd.....odd"));
  }
end
pub fnc main(): int { val a = spawn Last(); a.send(1); return 0; }
"#;
    assert_eq!(run(source, 2_000), "ok | main 0 | printed 2000 | last true | held 65536");
}

#[test]
fn state_text_that_no_longer_fits_fails_the_receive() {
    let source = r#"
define actor Grow as
  state { let String text = "0123456789abcdef"; }
  receive(ActorMail<int> mail): void {
    val String old = self.handle_state(critical-read |s| -> s.text);
    val String made = old + old;
    self.handle_state(critical-write |s| -> { s.text = made; });
    stdio.println(made.starts_with(old));
  }
end
pub fnc main(): int { val a = spawn Grow(); a.send(1); return 0; }
"#;
    // 16 << 15 is 512 KiB. Doubling it needs 1.5 MiB at once.
    let out = run(source, 100);
    assert!(out.starts_with("panic 3 at 15 | main 0 | printed 15 | last true"), "{out}");
}

const RECORD_STATE: &str = r#"
define enum Leaf { None, Text { text: String, n: int } }
define enum Pair { Empty, Two { a: Leaf, ratio: float, b: Leaf } }
fnc leaf(Leaf l): String { return match l over on Leaf.None -> "-", on Leaf.Text { text, n } -> text end; }
fnc number(Leaf l): int { return match l over on Leaf.None -> 0, on Leaf.Text { text, n } -> n end; }
fnc left(Pair p): Leaf { return match p over on Pair.Empty -> Leaf.None, on Pair.Two { a, ratio, b } -> a end; }
fnc right(Pair p): Leaf { return match p over on Pair.Empty -> Leaf.None, on Pair.Two { a, ratio, b } -> b end; }
fnc ratio(Pair p): float { return match p over on Pair.Empty -> 0.25, on Pair.Two { a, ratio, b } -> ratio end; }
define actor Keep as
  state {
    let Pair pair = Pair.Empty;
    let Leaf last = Leaf.Text { text: "first", n: 1 };
    let String word = "w";
  }
  receive(ActorMail<int> mail): void {
    val int n = mail.value;
    val int step = Integer.mod(n, 5);
    val Leaf last = self.handle_state(critical-read |s| -> s.last);
    val Pair pair = self.handle_state(critical-read |s| -> s.pair);
    if step == 0 {
      val one = Leaf.Text { text: (n > 99 ? "big" : "small") + "!", n: n };
      val both = Pair.Two { a: one, ratio: 0.5, b: one };
      self.handle_state(critical-write |s| -> { s.last = one; s.pair = both; });
    }
    if step == 1 {
      val String word = leaf(left(pair)) + "?";
      self.handle_state(critical-write |s| -> { s.word = word; });
    }
    if step == 2 {
      val turned = Pair.Two { a: Leaf.None, ratio: 1.5, b: last };
      val other = Leaf.Text { text: self.handle_state(critical-read |s| -> s.word), n: 0 - n };
      self.handle_state(critical-write |s| -> { s.pair = turned; s.last = other; });
    }
    if step == 4 { self.handle_state(critical-write |s| -> { s.pair = Pair.Empty; }); }
    val Leaf now = self.handle_state(critical-read |s| -> s.last);
    val Pair kept = self.handle_state(critical-read |s| -> s.pair);
    stdio.print(leaf(left(kept)) + "|" + leaf(right(kept)) + "|" + leaf(now) + "|" + self.handle_state(critical-read |s| -> s.word) + "|");
    stdio.print(number(left(kept))); stdio.print("|");
    stdio.print(number(right(kept))); stdio.print("|");
    stdio.print(number(now)); stdio.print("|");
    stdio.println(ratio(kept));
  }
end
pub fnc main(): int { val a = spawn Keep(); a.send(1); return 0; }
"#;

/// The same steps in Rust.
fn record_model(turns: i64) -> String {
    type Leaf = (String, i64);
    let none = || ("-".to_string(), 0);
    let empty = || (none(), none(), 0.25);
    let (mut pair, mut last, mut word): ((Leaf, Leaf, f64), Leaf, String) = (empty(), ("first".into(), 1), "w".into());
    for n in 0..turns {
        match n % 5 {
            0 => { last = ((if n > 99 { "big!" } else { "small!" }).into(), n); pair = (last.clone(), last.clone(), 0.5); }
            1 => word = pair.0.0.clone() + "?",
            2 => { pair = (none(), last, 1.5); last = (word.clone(), -n); }
            4 => pair = empty(),
            _ => {}
        }
    }
    let (a, b, ratio) = pair;
    format!("{}|{}|{}|{word}|{}|{}|{}|{ratio}", a.0, b.0, last.0, a.1, b.1, last.1)
}

#[test]
fn enums_with_fields_stay_in_state_and_nothing_else_does() {
    for turns in (1..25).chain([1000, 1001, 1002, 1003, 1004, 20_000]) {
        let out = run(RECORD_STATE, turns);
        let (kept, held) = out.split_once(" | held ").unwrap();
        assert_eq!(kept, format!("ok | main 0 | printed {turns} | last {}", record_model(i64::from(turns))), "{turns} turns");
        assert!(held.parse::<u32>().unwrap() < 100, "{out}");
    }
}

/// Every level holds the one below it twice. Copied once per use, the lowest
/// would take 16,384 copies.
#[test]
fn a_part_that_two_values_share_is_kept_once() {
    let mut source = String::from("define enum L0 { None, Some { n: int } }\nfnc sum0(L0 v): int { return match v over on L0.None -> 0, on L0.Some { n } -> n end; }\n");
    let mut build = String::from("val v0 = L0.Some { n: mail.value };\n");
    for i in 1..=14 {
        let below = i - 1;
        source += &format!("define enum L{i} {{ None, Two {{ a: L{below}, b: L{below} }} }}\n\
            fnc sum{i}(L{i} v): int {{ return match v over on L{i}.None -> 0, on L{i}.Two {{ a, b }} -> sum{below}(a) end; }}\n");
        build += &format!("    val v{i} = L{i}.Two {{ a: v{below}, b: v{below} }};\n");
    }
    source += &format!(r#"
define actor Deep as
  state {{ let L14 top = L14.None; let L14 same = L14.None; let L3 part = L3.None; }}
  receive(ActorMail<int> mail): void {{
    val int old = sum14(self.handle_state(critical-read |s| -> s.top));
    {build}
    self.handle_state(critical-write |s| -> {{ s.top = v14; s.same = v14; s.part = v3; }});
    stdio.print(old); stdio.print(" ");
    stdio.print(sum14(self.handle_state(critical-read |s| -> s.same))); stdio.print(" ");
    stdio.println(sum3(self.handle_state(critical-read |s| -> s.part)));
  }}
end
pub fnc main(): int {{ val a = spawn Deep(); a.send(1); return 0; }}
"#);
    let out = run(&source, 5_000);
    let (kept, held) = out.split_once(" | held ").unwrap();
    assert_eq!(kept, "ok | main 0 | printed 5000 | last 4998 4999 4999");
    assert!(held.parse::<u32>().unwrap() < 15 * 24, "{out}");
}
