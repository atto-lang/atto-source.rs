//! Exercise the epoch gate in actual compiler-emitted WebAssembly.
use atto_compiler::{compile, compile_checked_task_wakes};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn checked_exports_require_opt_in_and_a_suspending_main() {
    let source = "pub susp fnc main(): int { await sleeper(1ms); return 42; }";
    let default = compile(source).unwrap();
    let checked = compile_checked_task_wakes(source).unwrap();
    for name in ["atto_task_wake_epoch", "atto_task_resume_checked", "atto.task.checked_wake.v1"] {
        assert!(!default.windows(name.len()).any(|bytes| bytes == name.as_bytes()));
        assert!(checked.windows(name.len()).any(|bytes| bytes == name.as_bytes()));
    }
    assert_eq!(compile_checked_task_wakes("pub fnc main(): int { return 42; }").unwrap_err().code,
        "E_TASK_WAKE_PROFILE");
}

#[test]
fn stale_wakes_cannot_consume_a_later_wait_or_a_recycled_frame() {
    let wasm = compile_checked_task_wakes(
        "pub susp fnc main(): int { await sleeper(1ms); await sleeper(2ms); return 42; }",
    )
    .expect("compile suspended task");
    let script = r#"
const assert = require('node:assert/strict');
const bytes = require('node:fs').readFileSync(0);
const x = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports;
const ptr = h => Number(BigInt.asUintN(32, h));
const start = () => x.atto_task_main();
const resume = (h, epoch) => x.atto_task_resume_checked(h, 0n, epoch);
function rejects(callback) {
  const before = new Uint8Array(x.memory.buffer).slice();
  assert.throws(callback, WebAssembly.RuntimeError);
  assert.equal(x.panic_code.value, 7);
  assert.deepEqual(new Uint8Array(x.memory.buffer), before);
}

const task = start();
assert.equal(x.atto_task_wake_epoch(task), 0);
rejects(() => resume(task, 1));
assert.equal(resume(task, 0), 5);
assert.equal(x.atto_task_request(task), 1n);
const firstWake = x.atto_task_wake_epoch(task);
assert.equal(firstWake, 1);
assert.equal(x.atto_task_resume, undefined);
assert.equal(resume(task, firstWake), 5);
assert.equal(x.atto_task_request(task), 2n);
const secondWake = x.atto_task_wake_epoch(task);
assert.equal(secondWake, 2);
rejects(() => resume(task, firstWake));
assert.equal(x.atto_task_request(task), 2n);
assert.equal(resume(task, secondWake), 0);
assert.equal(x.atto_task_result(task), 42n);
rejects(() => resume(task, secondWake));
x.atto_task_close(task);

const next = start();
assert.equal(ptr(next), ptr(task));
assert.notEqual(next, task);
assert.equal(x.atto_task_wake_epoch(next), 0);
assert.equal(resume(next, 0), 5);
rejects(() => resume(task, firstWake));
const retiredWait = x.atto_task_wake_epoch(next);
x.atto_task_close(next);
rejects(() => resume(next, retiredWait));

// Force the boundary without running over two billion scheduler turns.
const capped = start();
assert.equal(resume(capped, 0), 5);
new DataView(x.memory.buffer).setInt32(ptr(capped) + 36, 0x7ffffffe, true);
assert.equal(resume(capped, 0x7ffffffe), 5);
const exhausted = x.atto_task_wake_epoch(capped);
assert.equal(exhausted, 0x7fffffff);
rejects(() => resume(capped, exhausted));
x.atto_task_close(capped);
assert.equal(x.atto_task_wake_epoch(start()), 0);
"#;
    let mut child = Command::new("node")
        .args(["-e", script])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("Node is required for emitted Wasm execution");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn checked_wakes_do_not_fall_back_to_plain_scalar_output() {
    let source = "pub fnc main(): int { return 42; }";
    assert!(compile(source).is_ok());
    assert_eq!(compile_checked_task_wakes(source).unwrap_err().code, "E_TASK_WAKE_PROFILE");
}


#[test]
fn checked_wakes_reject_invalid_source_envelopes_before_lexing() {
    let good = "pub susp fnc main(): int { await sleeper(1ms); return 42; }";
    for source in [
        format!("\u{feff}{good}"),
        format!("{good}\0"),
        " ".repeat(atto_compiler::SOURCE_CAP + 1),
    ] {
        assert_eq!(compile_checked_task_wakes(&source).unwrap_err().code,
            "E_TASK_WAKE_PROFILE");
    }
    assert!(compile_checked_task_wakes(good).is_ok());
}
