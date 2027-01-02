//! Execute the closed owned-Future ABI with an independent outcome oracle.
//! Like the other browser guest tests this requires Node.
use atto_compiler::compile_owned_unwind_v1;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn exceptional_paths_discharge_each_required_receipt_once() {
    // Deliberately permute formal and lexical order. The two deferred
    // receipts must run in reverse registration order, even after a panic.
    let source = "pub suspends fnc run(rebind Future<int> first, rebind Future<int> rescue, rebind Future<int> body, rebind Future<int> last): int { defer await first; defer await last; recover |err, cursor| -> { return await rescue; }; return await body; }";
    let wasm = compile_owned_unwind_v1(source).unwrap();
    let mut child = Command::new("node")
        .args([
            "-e",
            r#"
const assert = require('node:assert/strict');
const mod = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(mod), []);
let paths = 0;
for (const body of [0,1,2]) for (const last of [0,1,2]) for (const first of [0,1,2]) {
    const recovery = body === 1 && !last && !first;
    for (const rescue of recovery ? [0,1,2] : [0]) {
        const x = new WebAssembly.Instance(mod).exports;
        const call = (op, ...args) => x['unwind_' + op + '_v1'](7, 9, ...args);
        assert.equal(call('start'), 1);
        const stages = [[3, body], [4, last], [1, first]];
        if (recovery) stages.push([2, rescue]);
        for (const [i, [slot, status]] of stages.entries()) {
            const value = BigInt(100 + slot);
            assert.equal(call('pending'), slot);
            assert.equal(call('complete', slot % 4 + 1, status, value), -1);
            assert.equal(call('complete', slot, status, value), 0);
            assert.equal(call('complete', slot, status, value), -1);
            assert.equal(call('resume'), i + 1 === stages.length ? 2 : 1);
            assert.equal(call('resume'), -1);
        }
        const panic = [body,last,first,rescue].includes(2);
        const outcome = panic ? 5 : last || first || rescue ? 4 : recovery ? 2 : 1;
        assert.equal(call('outcome'), outcome);
        if (outcome <= 2) assert.equal(call('result'), recovery ? 102n : 103n);
        else assert.throws(() => call('result'), WebAssembly.RuntimeError);
        assert.equal(call('pending'), -1);
        assert.equal(call('retire'), 0);
        assert.equal(call('start'), -1);
        paths++;
    }
}
assert.equal(paths, 29);
"#,
        ])
        .stdin(Stdio::piped())
        .spawn()
        .expect("Node required for Wasm guest execution");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    assert!(child.wait().unwrap().success());
}
