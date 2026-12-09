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


// Preserve the complete policy module, including all original function bodies.
// The explicit file export is the only added declaration; no core package
// resolver or ambient host capability is substituted.
fn linked_policy(body: &str) -> Result<Vec<u8>, String> {
    let original = include_str!("../core/perf_policy.atto");
    let library = format!("export pub module core;\n{original}");
    let root = format!(
        "import module core as P from \"./perf_policy.atto\";\npub fnc main(): int {{ {body} }}\n"
    );
    compile_linked("src/main.atto", &[
        LinkUnit { path: "src/main.atto", package: "app", source: &root },
        LinkUnit { path: "src/perf_policy.atto", package: "app", source: &library },
    ]).map_err(|d| format!("{} {}", d.code, d.message))
}

#[test]
#[ignore = "requires Node; run explicitly in real-perf-wasm-guest CI"]
fn execute_linked_policy_wasm_boundaries() {
    // Rust arithmetic supplies an independent oracle. Every accepted case
    // executes a guest compiled from the original policy module.
    let mut cases = Vec::new();
    for key in [-1i64, 0, 1, 42, 43, 65535, 65536, i64::MAX - 1, i64::MAX] {
        for n in [0i64, 1, 2, 7, 65536, 65537] {
            let want = key >= 0 && (1..=65536).contains(&n) && key % n == 0;
            let body = format!(
                "if P.perf_should_sample({key}, {n}); do return 1; fi return 0;"
            );
            cases.push((body, i64::from(want)));
        }
    }
    for enabled in [false, true] {
        for occupied in [-1i64, 0, 1, 65535, 65536] {
            for cap in [0i64, 1, 65536, 65537] {
                let want = enabled && (1..=65536).contains(&cap)
                    && occupied >= 0 && occupied < cap;
                let body = format!(
                    "if P.perf_can_record({enabled}, {occupied}, {cap}); do return 1; fi return 0;"
                );
                cases.push((body, i64::from(want)));
            }
        }
    }
    for dropped in [-1i64, 0, 1, 2147483646, 2147483647, i64::MAX] {
        let want = if dropped < 0 { 0 } else {
            dropped.saturating_add(1).min(2147483647)
        };
        cases.push((format!("return P.perf_next_dropped({dropped});"), want));
    }
    for (start, end) in [(0i64, 5i64), (1, 0), (1, 1), (1, i64::MAX), (40, 42)] {
        let want = if start <= 0 || end < start { 0 } else { end - start };
        cases.push((format!("return P.perf_duration_ns({start}, {end});"), want));
    }
    assert_eq!(cases.len(), 105);
    const RUNNER: &str = r#"
const fs = require('node:fs');
const bytes = fs.readFileSync(0);
if (!WebAssembly.validate(bytes)) throw new Error('invalid Wasm');
const mod = new WebAssembly.Module(bytes);
// Pure policy needs no external calls. Trap even legacy allowed imports.
const allowed = new Set(['print_i64','print_bool','print_str','print_newline','print_f64','actor_spawn','actor_send']);
const trap = () => { throw new Error('unexpected host call'); };
for (const i of WebAssembly.Module.imports(mod))
    if (i.module !== 'atto' || i.kind !== 'function' || !allowed.has(i.name))
        throw new Error('unexpected import');
const instance = new WebAssembly.Instance(mod, {atto:Object.fromEntries([...allowed].map(n=>[n,trap]))});
if (instance.exports.main() !== BigInt(process.argv[1])) throw new Error('wrong guest result');
if (instance.exports.panic_code?.value !== 0) throw new Error('guest panic');
console.log('ATTO_LINKED_PERF_POLICY_EXECUTED');
"#;
    for (body, expected) in cases {
        let bytes = linked_policy(&body).unwrap_or_else(|e| panic!("{body}: {e}"));
        let mut child = Command::new("node")
            .args(["-e", RUNNER, &expected.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("real Node runner required");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{body}: {}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ATTO_LINKED_PERF_POLICY_EXECUTED");
    }
    assert!(linked_policy("return P.perf_next_dropped();").is_err());
    assert!(linked_policy("return P.unknown_policy(1);").is_err());
    println!("ATTO_LINKED_PERF_POLICY_CASES=105");
}
