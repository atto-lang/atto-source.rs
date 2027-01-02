//! Exact Atto DSP fixture; Rust computes only independent expected values.
use std::io::Write;
use std::process::{Command, Stdio};
const CANONICAL: &str = include_str!("vrtl-dsp/moving_average_const_set.atto");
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

fn division_matrix(profile: &str, source: &str) {
    const INVALID: i64 = -9223372036854775807;
    let mut cases = 0;
    for n in [1i64,2,3,7,31,255,256,1023,32768,65535,65536] {
        let lo = -32768*n;
        let hi = 32767*n;
        let values = [lo,lo+1,-n-1,-n,-1,0,1,n-1,n,n+1,hi-1,hi,lo-1,hi+1];
        let mut body = String::new();
        for (i,s) in values.into_iter().enumerate() {
            let expected = if s < lo || s > hi { INVALID } else { s/n };
            body.push_str(&format!("if !(vrtl_dsp_average({s}, {n}) eq {expected}) then return {}; fi\n",i+1));
            cases+=1;
        }
        body.push_str("return 42;");
        run_exact_guest(&format!("{profile}_dsp_count_{n}"),source,&body,42);
    }
    let mut body=String::new();
    for (i,n) in [-1i64,0,65537,i64::MAX].into_iter().enumerate() {
        body.push_str(&format!("if !(vrtl_dsp_average(0, {n}) eq {INVALID}) then return {}; fi\n",i+1));
        cases+=1;
    }
    body.push_str("return 42;");
    run_exact_guest(&format!("{profile}_dsp_invalid_count"),source,&body,42);
    assert_eq!(cases,158);
    println!("VRTL_DSP_WASM profile={profile} differential={cases} failures=0");
}

#[test]
fn exact_canonical_dsp_fixture() {
    run_exact_guest("canonical_const_set_dsp_fixture", CANONICAL, "return vrtl_dsp_fixture();", 42);
}
#[test]
fn canonical_dsp_division_matrix() {
    division_matrix("canonical_const_set", CANONICAL);
}

#[test]
fn explicit_local_set_uses_existing_checked_assignment() {
    let source = "fnc choose(int x): int { let int q = 1; set q <- q + 1; if x > 0 then set q <- q * 21; else set q <- q + 38; fi return q; }";
    run_exact_guest("set_branch_positive", source, "return choose(1);", 42);
    run_exact_guest("set_branch_negative", source, "return choose(0);", 40);
    for (source, diagnostic) in [
        ("pub fnc main(): int { const int q = 1; set q <- 42; return q; }", "E_IMMUTABLE"),
        ("pub fnc main(): int { set absent <- 42; return 42; }", "E_UNBOUND"),
        ("pub fnc main(): int { let int q = 1; set q <- true; return q; }", "E_TYPE"),
    ] {
        let err = atto_compiler::compile(source).expect_err("invalid set must reject");
        assert!(err.to_string().contains(diagnostic), "{source}: {err}");
    }
}

// Preserve the historical exact fixture as provenance, not as an admission
// requirement for retired binding syntax. Real guest tests above execute the
// canonical source unchanged. This regression detects unintended algorithm
// changes during the explicit binding migration.
#[test]
fn historical_fixture_migrates_exactly_to_canonical_source() {
    let historical = include_str!("vrtl-dsp/moving_average.atto");
    assert_eq!(historical.matches("val remaining").count(), 1);
    assert_eq!(historical.matches("then q =").count(), 16);
    assert_eq!(
        historical.replace("val remaining", "const remaining").replace("then q =", "then set q <-"),
        CANONICAL,
        "historical and canonical DSP algorithms must differ only in binding spelling"
    );
}
