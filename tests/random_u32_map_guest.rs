//! Exact candidate shared RNG source; no host substitute for the guest.
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
#[ignore = "merged failing (#2057): guest divides by a parameter validated only through a guard call, which the checker cannot prove nonzero; see the literal-divisor fixtures"]
fn random_u32_map_shared_guest() {
    execute_guest(include_str!("fixtures/random-u32-map-guest-v1.atto"));
    println!("RANDOM_U32_MAP_GUEST_PASS cases=14");
}

#[test]
#[ignore = "merged failing (#2057): guest divides by a parameter validated only through a guard call, which the checker cannot prove nonzero; see the literal-divisor fixtures"]
fn philox_word_at_shared_guest() {
    execute_guest(include_str!("fixtures/philox-word-at-v1.atto"));
    println!("PHILOX_WORD_AT_GUEST_PASS cases=26");
}

fn execute_guest(source: &str) {
    let wasm = atto_compiler::compile(source).expect("compile shared RNG guest");
    assert!(wasm.starts_with(b"\0asm\x01\0\0\0"));
    let runner = r#"
const bytes = require('node:fs').readFileSync(0);
if (!WebAssembly.validate(bytes)) throw Error('invalid wasm');
const mod = new WebAssembly.Module(bytes);
const allowed = new Set(['print_i64','print_bool','print_str','print_newline','print_f64',
 'actor_spawn','actor_send','state_register','state_enter','state_leave']);
for (const i of WebAssembly.Module.imports(mod))
 if (i.module !== 'atto' || i.kind !== 'function' || !allowed.has(i.name))
  throw Error('unexpected import '+i.module+'.'+i.name);
const deny = () => { throw Error('unexpected host effect'); };
const inst = new WebAssembly.Instance(mod, {atto:Object.fromEntries([...allowed].map(k=>[k,deny]))});
const {main,panic_code} = inst.exports;
if (typeof main !== 'function' || !(panic_code instanceof WebAssembly.Global) || panic_code.value !== 0)
 throw Error('invalid guest ABI');
const result = main();
if (result !== 42n || panic_code.value !== 0) throw Error('guest failed: '+result);
console.log('ACTUAL_GUEST_EXIT_42');
"#;
    let mut child = Command::new("node").args(["-e", runner])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("launch Node");
    child.stdin.take().expect("wasm stdin").write_all(&wasm).expect("write wasm");
    let out = child.wait_with_output().expect("guest completion");
    assert!(out.status.success(), "guest failure: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "ACTUAL_GUEST_EXIT_42\n");
}
