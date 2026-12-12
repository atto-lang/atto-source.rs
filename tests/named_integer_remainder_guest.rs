//! Canonical named i64 remainder/modulus parity (issue #1022).
//! The reference computes only expected outcomes. Every observation must come
//! from the actual compiler-produced Wasm; no guest source substitutions.
use std::io::Write;
use std::process::{Command, Stdio};

const MANIFEST: &str = "960db893723d79d91d1814a43d77714c4285def1da0cf8271c02d233ec5b2d4b";
const EXPECTED: &str = "e0005d15b6533df2353445992528dbbb77267b7b1625c3b5c762e7ef7c513ae1";

fn hash(s: &str) -> String { atto_compiler::sha256::hex_digest(s.as_bytes()) }

fn guest(expr: &str, a: i64, b: i64) -> String {
    format!("fnc checked(int x, int y): int {{ return {expr}; }}\npub fnc main(): int {{ return checked({a}, {b}); }}\n")
}
fn expected(a: i64, b: i64, modulo: bool) -> String {
    if b == 0 { return "ZERO".into(); }
    // Widen before abs/div/rem, including the signed minimum divisor.
    let (a, b) = (i128::from(a), i128::from(b));
    let r = if modulo { a.rem_euclid(b) } else { a % b };
    format!("VALUE:{r}")
}

fn actual(source: &str) -> Result<String, String> {
    let wasm = atto_compiler::compile(source).map_err(|e| e.to_string())?;
    if !wasm.starts_with(b"\0asm\x01\0\0\0") { return Err("invalid Wasm header".into()); }
    if wasm != atto_compiler::compile(source).map_err(|e| e.to_string())? {
        return Err("nondeterministic compiler output".into());
    }
    let runner = r#"
const fs = require('node:fs');
const bytes = fs.readFileSync(0);
if (!WebAssembly.validate(bytes)) throw Error('invalid Wasm');
const module_ = new WebAssembly.Module(bytes);
const allowed = new Set(['print_i64','print_bool','print_str','print_newline','print_f64',
 'actor_spawn','actor_send','state_register','state_enter','state_leave']);
for (const i of WebAssembly.Module.imports(module_))
 if (i.module !== 'atto' || i.kind !== 'function' || !allowed.has(i.name))
  throw Error('unexpected import '+i.module+'.'+i.name);
const deny = () => { throw Error('unexpected host effect'); };
const inst = new WebAssembly.Instance(module_, {atto:Object.fromEntries([...allowed].map(k=>[k,deny]))});
const {main,panic_code} = inst.exports;
if (typeof main !== 'function' || !(panic_code instanceof WebAssembly.Global) || panic_code.value !== 0)
 throw Error('bad guest ABI');
let result;
try { result=main(); }
catch(e) {
 if (!(e instanceof WebAssembly.RuntimeError)) throw e;
 if (panic_code.value === 1) { console.log('OVERFLOW'); process.exit(0); }
 if (panic_code.value === 2) { console.log('ZERO'); process.exit(0); }
 throw Error('unclassified Wasm trap '+panic_code.value);
}
if (typeof result !== 'bigint' || panic_code.value !== 0) throw Error('bad full-width result');
console.log('VALUE:'+result);
"#;
    let mut child = Command::new("node").args(["-e", runner])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().map_err(|e| e.to_string())?;
    child.stdin.take().ok_or("missing Wasm input")?.write_all(&wasm).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).into_owned()); }
    let text = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    text.strip_suffix('\n').map(str::to_owned).ok_or("missing outcome newline".into())
}

#[test]
fn exact_shared_named_remainder_corpus() {
    let points = [i64::MIN, i64::MIN+1, -2, -1, 0, 1, 2, i64::MAX-1, i64::MAX];
    let mut cases = Vec::new();
    for a in points { for b in points {
        cases.push((guest("Integer.rem(x, y)", a, b), expected(a,b,false)));
        cases.push((guest("Integer.mod(x, y)", a, b), expected(a,b,true)));
    }}
    for (expr,a,b,outcome) in [
        ("Integer.rem(x + 1, y)", i64::MAX, 0, "OVERFLOW"),
        ("Integer.rem(x, y) + 1", i64::MAX, 0, "ZERO"),
        ("Integer.mod(x + 1, y)", i64::MAX, 0, "OVERFLOW"),
        ("Integer.mod(x, y) + 1", i64::MAX, 0, "ZERO"),
        ("Integer.rem(Integer.mod(x, y), y)", -7, 3, "VALUE:2"),
        ("(Integer.mod(x, y) eq 2) ? 17 : 2", -7, 3, "VALUE:17"),
    ] { cases.push((guest(expr,a,b),outcome.into())); }
    assert_eq!(cases.len(),168);
    let mut manifest = String::new();
    let mut expected_rows = String::new();
    for (i,(source,outcome)) in cases.iter().enumerate() {
        manifest.push_str(&format!("{}  case-{i:03}.atto\n",hash(source)));
        expected_rows.push_str(&format!("case-{i:03}\t{outcome}\n"));
    }
    manifest.push_str(&format!("{}  expected.tsv\n",hash(&expected_rows)));
    assert_eq!(hash(&manifest),MANIFEST,"shared guest bytes changed");
    assert_eq!(hash(&expected_rows),EXPECTED,"independent oracle disagrees");
    let mut actual_rows = String::new();
    let mut failures = Vec::new();
    for (i,(source,want)) in cases.iter().enumerate() {
        match actual(source) {
            Ok(got) if &got == want => actual_rows.push_str(&format!("case-{i:03}\t{got}\n")),
            Ok(got) => failures.push(format!("case-{i:03}: expected {want}, got {got}")),
            Err(e) => failures.push(format!("case-{i:03}: {e}")),
        }
    }
    assert!(failures.is_empty(),"{} failures:\n{}",failures.len(),failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
    assert_eq!(actual_rows,expected_rows);
    assert_eq!(hash(&actual_rows),EXPECTED);
    println!("NAMED_INTEGER_SHARED_CORPUS_PASS cases=168");
}

#[test]
fn invalid_named_integer_calls_do_not_compile() {
    for body in [
        "return Integer.rem(1);",
        "return Integer.mod(1, 2, 3);",
        "return Integer.rem(true, 2);",
        "return Integer.mod(1, false);",
        "return Integer.unknown(1, 2);",
        "const Integer = 7; return Integer.rem(1, 2);",
        "return 7 % 3;",
    ] {
        let source=format!("pub fnc main(): int {{ {body} }}");
        assert!(atto_compiler::compile(&source).is_err(),"invalid source admitted: {body}");
    }
}
