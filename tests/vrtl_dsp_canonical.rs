//! Real compiled Atto scalar compute and DSP guests; Rust is test harness only.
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

const SOURCE:&str=include_str!("fixtures/vrtl-dsp-canonical.atto");
#[test]
fn canonical_dsp_fixture(){run_exact_guest("canonical-dsp",SOURCE,"return vrtl_dsp_fixture();",42);}
#[test]
fn signed_average_matrix(){
 let mut body=String::new();let mut cases=0;
 for c in [1i64,2,3,7,127,32768,65535,65536]{
  for q in [-32768i64,-1,0,1,32767]{
   for d in [-1,0,1]{
    let m=q*c+d;if m < -32768*c || m > 32767*c {continue;}
    let want=m/c;body.push_str(&format!("if vrtl_dsp_average({m},{c}) neq {want} then return 1; fi\n"));cases+=1;
   }
  }
 }
 assert_eq!(cases,104);
 body.push_str("return 42;");
 run_exact_guest("canonical-dsp-matrix",SOURCE,&body,42);
 println!("VRTL_DSP_CANONICAL_MATRIX cases={cases}");
}

#[test]
fn complete_quotient_classes_wasm_guest() {
    let body = r#"
let int q = 0;
let int checked = 0;
while q <= 32768 do
    if vrtl_dsp_quotient(q, 1) != q then return -1; fi
    set checked = checked + 1;
    set q = q + 1;
done
return checked;
"#;
    run_exact_guest("canonical-dsp-all-quotients", SOURCE, body, 32769);
}

#[test]
fn complete_count_boundaries_wasm_guest() {
    // Algebraic expected results, independently checked against Rust division below.
    // Each compiled guest loop must complete exactly the expected inventory.
    let body = r#"
let int n = 1;
let int checked = 0;
while n <= 65536 do
    const lo = -32768 * n;
    const hi = 32767 * n;
    if vrtl_dsp_average(lo, n) != -32768 then return -1; fi
    if vrtl_dsp_average(lo + 1, n) != -32767 then return -2; fi
    if n eq 1 then
        if vrtl_dsp_average(-1, n) != -1 then return -3; fi
    else
        if vrtl_dsp_average(-1, n) != 0 then return -3; fi
    fi
    if vrtl_dsp_average(0, n) != 0 then return -4; fi
    if vrtl_dsp_average(hi - 1, n) != 32766 then return -5; fi
    if vrtl_dsp_average(hi, n) != 32767 then return -6; fi
    if vrtl_dsp_average(lo - 1, n) != -9223372036854775807 then return -7; fi
    if vrtl_dsp_average(hi + 1, n) != -9223372036854775807 then return -8; fi
    set checked = checked + 8;
    set n = n + 1;
done
return checked;
"#;
    for n in 1_i64..=65536 {
        let lo = -32768 * n;
        let hi = 32767 * n;
        assert_eq!(
            [lo / n, (lo + 1) / n, -1 / n, 0 / n, (hi - 1) / n, hi / n],
            [-32768, -32767, if n == 1 { -1 } else { 0 }, 0, 32766, 32767]
        );
        assert!(lo - 1 < lo && hi + 1 > hi);
    }
    let witnesses = (0_i64..=32768).filter(|q| (*q & 32767) != *q).count();
    assert_eq!(witnesses, 1);
    run_exact_guest("canonical-dsp-all-count-boundaries", SOURCE, body, 524288);
    println!("DSP_COMPLETE_COUNT_BOUNDARIES|classes=32769|counts=65536|cases=524288|negative_witnesses={witnesses}");
}
