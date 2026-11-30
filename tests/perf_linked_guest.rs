//! Real typed cross-file linking of the backend-owned profiling registry.
use atto_compiler::linker::{compile_linked, LinkUnit};
use std::io::Write;
use std::process::{Command, Stdio};

const REGISTRY: &str = include_str!("../stdlib/perf_ids.atto");
const PROBES: [(&str, i64); 7] = [
    ("actor_user_mail_queue", 23),
    ("actor_user_mail_dispatch", 24),
    ("scheduler_turn_queue", 25),
    ("future_waiter_notify", 26),
    ("map_set", 27),
    ("map_get_optional", 28),
    ("map_delete", 29),
];

fn linked(expr: &str) -> Result<Vec<u8>, String> {
    // Explicit export header, same module body as the backend-owned source.
    // This is a two-unit linker test, not bundled stdlib import resolution.
    let library = format!("export pub module PerfIds;\n{REGISTRY}");
    let root = format!(
        "import module PerfIds as P from \"./perf_ids.atto\";\npub fnc main(): int {{ return {expr}; }}\n"
    );
    compile_linked("src/main.atto", &[
        LinkUnit { path: "src/main.atto", package: "app", source: &root },
        LinkUnit { path: "src/perf_ids.atto", package: "app", source: &library },
    ]).map_err(|d| format!("{} {}", d.code, d.message))
}

#[test]
fn original_registry_links_and_wrong_calls_fail() {
    for (name, _) in PROBES {
        let bytes = linked(&format!("P.{name}()")).expect("registry function must link");
        assert!(bytes.starts_with(b"\0asm"));
    }
    assert!(linked("P.actor_user_mail_queue(1)").is_err(), "wrong arity accepted");
    assert!(linked("P.missing_probe()").is_err(), "unknown probe accepted");
}

/// Explicit execution gate: ordinary host-only test runs do not earn guest
/// credit; CI runs the ignored test with --include-ignored and Node installed.
#[test]
#[ignore = "requires Node; run explicitly in real-perf-wasm-guest CI"]
fn execute_linked_registry_wasm() {
    const RUNNER: &str = r#"
const fs = require('node:fs');
const bytes = fs.readFileSync(0);
if (!WebAssembly.validate(bytes)) throw new Error('invalid Wasm');
const module = new WebAssembly.Module(bytes);
const allowed = new Set(['print_i64','print_bool','print_str','print_newline','print_f64','actor_spawn','actor_send']);
const trap = () => { throw new Error('unexpected host call'); };
const imports = {atto:Object.fromEntries([...allowed].map(name => [name,trap]))};
for (const i of WebAssembly.Module.imports(module)) {
    if (i.module !== 'atto' || i.kind !== 'function' || !allowed.has(i.name))
        throw new Error('unexpected import '+i.module+'.'+i.name);
}
const instance = new WebAssembly.Instance(module,imports);
const actual = instance.exports.main();
if (typeof actual !== 'bigint' || actual !== BigInt(process.argv[1]))
    throw new Error('guest value mismatch: '+String(actual));
if (instance.exports.panic_code?.value !== 0)
    throw new Error('missing panic status or guest panic');
console.log('ATTO_LINKED_PERF_ID_EXECUTED',String(actual));
"#;
    for (name, expected) in PROBES {
        let bytes = linked(&format!("P.{name}()")).expect("registry function must link");
        let mut child = Command::new("node")
            .args(["-e", RUNNER, &expected.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("real Node runner required");
        child.stdin.take().unwrap().write_all(&bytes).expect("send guest artifact");
        let result = child.wait_with_output().expect("wait for guest execution");
        assert!(result.status.success(), "{name}: {}", String::from_utf8_lossy(&result.stderr));
        let witness = format!("ATTO_LINKED_PERF_ID_EXECUTED {expected}");
        assert!(String::from_utf8_lossy(&result.stdout).lines().any(|l| l == witness),
            "missing guest execution witness for {name}");
        println!("{witness}");
    }
}
