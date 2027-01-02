//! An actor may call the plain functions of its own file
//! (atto-spec decisions/2027-01-01-actors-call-functions-of-their-file.md).
//! What a function does stays under the limits of the actor that calls it.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

/// Runs `main`, then the mail of every actor in turn. A failed turn prints
/// its panic code and stops that actor only.
const HOST: &str = r#"
const bytes = require('node:fs').readFileSync(0);
if (!WebAssembly.validate(bytes)) throw Error('invalid guest wasm');
const module = new WebAssembly.Module(bytes);
const text = new TextDecoder(), actors = [];
let out = '';
function start() {
  let inst;
  const atto = {
    print_i64: v => { out += v; }, print_bool: v => { out += !!v; }, print_newline: () => { out += ' '; },
    print_str: (p, n) => { out += text.decode(new Uint8Array(inst.exports.memory.buffer, p, n)); },
    actor_spawn: type => { const a = start(); a.exports.actor_init(type); actors.push({type, a, mail: []}); return actors.length - 1; },
    actor_send: (ref, value) => { actors[ref].mail.push(value); },
  };
  inst = new WebAssembly.Instance(module, {atto: Object.fromEntries(
    WebAssembly.Module.imports(module).map(i => [i.name, atto[i.name]]))});
  return inst;
}
start().exports.main();
for (const {type, a, mail} of actors) for (let i = 0; i < mail.length; i++) {
  try { a.exports.actor_receive(type, mail[i], BigInt(i)); }
  catch (e) { out += `failed(${a.exports.panic_code.value}) `; break; }
}
process.stdout.write(out.trim());
"#;

fn run(source: &str) -> String {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{e}\n{source}"));
    let mut node = Command::new("node").args(["-e", HOST])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("Node.js is required");
    node.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = node.wait_with_output().unwrap();
    assert!(out.status.success(), "{source}\n{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn program(kind: &str, functions: &str, body: &str, main: &str) -> String {
    format!("{functions}
define {kind} Counter as
  state {{ let int total = 0; let String note = \"-\"; }}
  receive(ActorMail<int> mail): void using state.read, state.write {{ val int n = mail.value; {body} }}
end
pub fnc main(): int {{ {main} return 0; }}
")
}

const SEND: &str = "val c = spawn Counter(); c.send(42); c.send(7);";

#[test]
fn the_example_of_the_decision_runs() {
    let half = "fnc half(int n): int { return Integer.div_trunc(n, 2); }";
    let body = "val int h = half(n); self.handle_state(critical-write |s| -> { s.total += h; });
        stdio.println(self.handle_state(critical-read |s| -> s.total));";
    for kind in ["actor", "serial actor"] {
        assert_eq!(run(&program(kind, half, body, SEND)), "21 24", "{kind}");
    }
}

#[test]
fn functions_may_call_functions_work_with_text_and_handle_their_errors() {
    for (functions, body, expected) in [
        ("fnc one(int n): int { return n + 1; } fnc two(int n): int { return one(one(n)); }",
            "stdio.println(two(n));", "44 9"),
        // The result is allocated in the turn and has to survive it as state.
        ("fnc mark(String s): String { return s + \"!\"; }",
            "val String next = mark(self.handle_state(critical-read |s| -> s.note));
             self.handle_state(critical-write |s| -> { s.note = next; });
             stdio.println(self.handle_state(critical-read |s| -> s.note));", "-! -!!"),
        ("fnc log(int n): void { stdio.println(n); }", "log(n); log(0);", "42 0 7 0"),
        // An error that the function handles itself never reaches the actor.
        ("fnc safe(int n): int { try { if n > 9 then throw! new Error(\"x\"); fi return n; } catch (e) { return 0; } }",
            "stdio.println(safe(n));", "0 7"),
        ("fnc bad(int n): int { if n > 9 then throw! new Error(\"x\"); fi return n; }
          fnc safe(int n): int { val r = trap! bad(n); return r.is_err() ? 0 : n; }",
            "stdio.println(safe(n));", "0 7"),
        // It may use objects: they lie in the memory of the turn.
        ("define class Holder as pub let int n = 1; pub get(): int { return self.n; } end
          fnc safe(int n): int { val h = new Holder(); return n + h.get(); }",
            "stdio.println(safe(n));", "43 8"),
        // A later turn can fail and catch again.
        ("fnc deep(int n): int { try { raise_if(n); return 1; } catch (e) { return 2; } }
          fnc raise_if(int n): void { if n > 9 then throw! new Error(\"deep\"); fi }",
            "stdio.println(deep(n)); stdio.println(deep(1)); stdio.println(deep(n));", "2 1 2 1 1 1"),
        ("fnc add(int n): int { return 9223372036854775797 + n; }
          fnc safe(int n): int { try { return add(n); } catch (e) { return 0; } }",
            "stdio.println(safe(n));", "0 9223372036854775804"),
    ] {
        assert_eq!(run(&program("actor", functions, body, SEND)), expected, "{functions}");
    }
}

#[test]
fn a_panic_in_the_function_fails_only_the_actor_that_called_it() {
    let square = "fnc square(int n): int { return n * n; }";
    let main = "val a = spawn Counter(); val b = spawn Counter();
        a.send(3); a.send(4611686018427387904); a.send(4); b.send(5);";
    for extra in ["", "defer { stdio.println(\"main\"); };", "try { stdio.println(square(2)); } catch (e) { }"] {
        let out = run(&program("actor", square, "stdio.println(square(n));", &format!("{extra} {main}")));
        assert!(out.ends_with("9 failed(1) 25"), "{extra}: {out}");
    }
}

#[test]
fn what_an_actor_may_not_do_stays_refused_through_a_function() {
    for (functions, why) in [
        ("fnc inner(int n): int { if n > 9 then throw! new Error(\"x\"); fi return n; }", "error"),
        ("fnc inner(int n): int { raise! new Error(\"x\"); }", "error"),
        ("fnc inner(int n): int { defer { stdio.println(0); }; return n; }", "cleanup"),
        ("fnc inner(int n): int { try { return n; } finally { stdio.println(0); } }", "cleanup"),
        ("fnc inner(int n): int { val c = spawn Counter(); return n; }", "starts an actor"),
    ] {
        let outer = format!("{functions}\nfnc middle(int n): int {{ return inner(n); }}\nfnc outer(int n): int {{ return middle(n); }}");
        for call in ["inner", "outer"] {
            // The same calls are fine in main.
            let ordinary = program("actor", &outer, "stdio.println(n);", &format!("stdio.println({call}(1));"));
            compile(&ordinary).unwrap_or_else(|e| panic!("{e}\n{ordinary}"));
            let source = program("actor", &outer, &format!("stdio.println({call}(n));"), SEND);
            let error = compile(&source).unwrap_err();
            assert_eq!(error.code, "E_ISOLATION", "{source}");
            let text = error.to_string();
            assert!(text.contains(&format!("cannot call '{call}'")) && text.contains(why), "{text}");
        }
    }
    // A turn has a fixed stack, so no code in an actor may be recursive.
    let down = "fnc down(int n): int { if n == 0 then return 0; fi return 1 + down(n - 1); }";
    let error = compile(&program("actor", down, "stdio.println(down(n));", SEND)).unwrap_err();
    assert_eq!(error.code, "E_ACTOR_STACK_RECURSION", "{error}");
    let error = compile(&program("actor", "", "stdio.println(main());", SEND)).unwrap_err();
    assert!(error.code == "E_ISOLATION" && error.to_string().contains("main"), "{error}");
}

/// Each actor is held to what its own code reaches.
#[test]
fn another_caller_does_not_matter() {
    let source = "fnc risky(int n): int { if n > 9 then throw! new Error(\"x\"); fi return n; }
fnc plain(int n): int { return n; }
define actor Good as receive(ActorMail<int> mail): void { stdio.println(plain(mail.value)); } end
pub fnc main(): int { try { stdio.println(risky(99)); } catch (e) { stdio.println(1); } val g = spawn Good(); g.send(2); return 0; }";
    assert_eq!(run(source), "1 2");
}
