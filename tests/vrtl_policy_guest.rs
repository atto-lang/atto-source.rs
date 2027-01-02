//! Actual compiled Atto scalar policy tests.
use std::io::Write;
use std::process::{Command, Stdio};
fn run_exact_guest(name: &str, source: &str, body: &str, expected: i64) {
    let guest = format!("{source}\npub fnc main(): int {{\n{body}\n}}\n");
    let wasm = atto_compiler::compile(&guest)
        .unwrap_or_else(|d| panic!("{name}: Atto compiler rejected exact PR source: {d}"));
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"), "{name}: invalid Wasm header");
    assert_eq!(wasm, atto_compiler::compile(&guest).expect("determinism"),
               "{name}: nondeterministic Wasm");
    let runner = r#"
const fs = require('node:fs');
const wasm = fs.readFileSync(0);
if (!WebAssembly.validate(wasm)) throw Error('invalid guest Wasm');
const module = new WebAssembly.Module(wasm);
const allowed = new Set(['print_i64','print_bool','print_str','print_newline','print_f64',
  'actor_spawn','actor_send','state_register','state_enter','state_leave']);
for (const imp of WebAssembly.Module.imports(module))
  if (imp.module !== 'atto' || !allowed.has(imp.name))
    throw Error('unrecognized host import: '+imp.module+'.'+imp.name);
const deny = () => { throw Error('unexpected host effect'); };
const host = Object.fromEntries([...allowed].map(name => [name, deny]));
const inst = new WebAssembly.Instance(module, {atto:host});
const got = inst.exports.main();
if (String(got) !== process.argv[1]) throw Error('guest returned '+got+' expected '+process.argv[1]);
if (inst.exports.panic_code.value !== 0) throw Error('guest panicked');
console.log('REAL_ATTO_GUEST_EXECUTED '+String(got)+' panic=0');
"#;
    let mut child = Command::new("node").args(["-e", runner, &expected.to_string()])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node.js required for guest Wasm execution");
    child.stdin.take().expect("Wasm input")
        .write_all(&wasm).expect("send guest Wasm to Node");
    let output = child.wait_with_output().expect("collect guest execution");
    assert!(output.status.success(), "{name}: real compiled guest failed: {}",
            String::from_utf8_lossy(&output.stderr));
    let out = String::from_utf8(output.stdout).expect("UTF-8 guest evidence");
    assert!(out.contains(&format!("REAL_ATTO_GUEST_EXECUTED {expected} panic=0")),
            "{name}: missing real execution evidence: {out}");
    println!("VHW_GUEST name={name} result={expected} panic=0 bytes={} kind=SOURCE_COMPILED_WASM_GUEST",
             wasm.len());

}

const RESTART: &str = include_str!("vrtl-policy/restart.atto");
const CLOCK: &str = include_str!("vrtl-policy/clock.atto");
#[test]
fn restart_fixture() { run_exact_guest("restart", RESTART, "return restart_budget_fixture();", 42); }
#[test]
fn clock_fixture() { run_exact_guest("clock", CLOCK, "return virtual_clock_fixture();", 42); }
#[test]
fn clock_independent_order_matrix() {
    let mut body = String::new();
    let mut cases = 0;
    for a in 0i64..3 {
        for b in 0..3 {
            for sa in 1..4 {
                for sb in 1..4 {
                    let x = a * 4 + sa;
                    let y = b * 4 + sb;
                    let want = match x.cmp(&y) {
                        std::cmp::Ordering::Less => 1,
                        std::cmp::Ordering::Greater => 2,
                        std::cmp::Ordering::Equal => 0,
                    };
                    body.push_str(&format!("if virtual_clock_order({a},{sa},{b},{sb}) neq {want} then return 1; fi\n"));
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 81);
    body.push_str("return 42;");
    run_exact_guest("clock_matrix", CLOCK, &body, 42);
}
