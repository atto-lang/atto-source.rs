//! Exact Atto lifecycle fixture; Rust computes only independent expected values.
use std::io::Write;
use std::process::{Command, Stdio};
const SOURCE: &str = include_str!("vrtl-lifecycle/lifecycle.atto");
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

#[test]
fn lifecycle_fixture_guest() {
    run_exact_guest("lifecycle_fixture", SOURCE, "return lifecycle_fixture();", 42);
}
#[test]
fn lifecycle_reference_matrix_guest() {
    // Rows/columns indexed by -1, 0, 1, 2, 3, 4 respectively.
    // Independent table from the sequential runtime contract.
    let table = [
        [0,0,0,0,0,0],
        [0,0,0,0,0,0],
        [0,0,2,0,3,0],
        [0,0,0,3,3,0],
        [0,0,0,0,0,0],
        [0,0,0,0,0,0],
    ];
    let mut body = String::new();
    for (i,row) in table.iter().enumerate() {
        for (j,want) in row.iter().enumerate() {
            let state = i as i32 - 1;
            let event = j as i32 - 1;
            let code = 1 + i*6+j;
            body.push_str(&format!("if !(lifecycle_transition({state}, {event}) eq {want}) then return {code}; fi\n"));
        }
    }
    body.push_str("return 42;");
    run_exact_guest("lifecycle_reference_matrix_36", SOURCE, &body, 42);
}
