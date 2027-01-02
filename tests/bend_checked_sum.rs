use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

// Exact source blobs from conformance #1855. Their comments describe the
// registry's original status. This test executes the Rust/Wasm pilot.
const SUM: &str = include_str!("fixtures/bend-implicit-parallel-v1/par-reduce-checked-sum.atto");
const OVERFLOW: &str = include_str!("fixtures/bend-implicit-parallel-v1/par-reduce-overflow.atto");

fn check_guest(source: &str, expected: &str) {
    let bytes = compile(source).expect("compile the checked-sum fixture");
    let script = r#"
const assert = require('node:assert/strict');
const module = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(module), []);
const guest = new WebAssembly.Instance(module).exports;
if (process.argv[1] === 'overflow') {
  assert.throws(() => guest.main(), WebAssembly.RuntimeError);
  assert.equal(guest.panic_code.value, 1);
} else {
  assert.equal(guest.main(), BigInt(process.argv[1]));
  assert.equal(guest.panic_code.value, 0);
}
"#;
    let mut child = Command::new("node")
        .args(["-e", script, expected])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Node is required for compiled Wasm execution");
    child.stdin.take().unwrap().write_all(&bytes).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn shared_cases_compile_and_execute() {
    check_guest(SUM, "42");
    check_guest(OVERFLOW, "overflow");
    check_guest(&SUM.replace("[10, 20, 12]", "[]"), "0");
}

#[test]
fn uncertain_grouping_keeps_left_to_right_checked_behavior() {
    // A balanced tree could conceal the original overflow.
    check_guest(&SUM.replace("[10, 20, 12]", "[9223372036854775807, 1, -1]"), "overflow");
    // A balanced tree could introduce overflow into a successful program.
    check_guest(&SUM.replace("[10, 20, 12]", "[-9223372036854775808, 9223372036854775807, 1]"), "0");
    // The proof can still admit mixed signs when every partial sum is in range.
    check_guest(&SUM.replace("[10, 20, 12]", "[-10, 23, 21, 8]"), "42");
}

#[test]
fn unsupported_callers_and_callbacks_fail_closed() {
    let excess = format!("[{}]", vec!["1"; 65].join(", "));
    for source in [
        SUM.replace("[10, 20, 12]", &excess),
        SUM.replace("[10, 20, 12]", "[1, get_value()]"),
        SUM.replace("checked_add(a, b)", "checked_sub(a, b)"),
        SUM.replace("checked_add(a, b)", "checked_add(a, a)"),
        SUM.replace("reduce 0", "reduce 1"),
        SUM.replace("  return total", "  stdio.println(7); return total"),
    ] {
        assert_eq!(compile(&source).unwrap_err().code, "E_PAR_REDUCE_PROFILE");
    }
    assert_eq!(
        compile(&SUM.replace("[10, 20, 12]", "[9223372036854775808]")).unwrap_err().code,
        "E_INTEGER_RANGE"
    );
}
