//! Execute emitted instructions. Equal results need not have equal encodings.
use std::io::Write;
use std::process::{Command, Stdio};

pub fn check(bytes: &[u8], expected_panic: u8) {
    let mut child = Command::new("node")
        .args([
            "-e",
            r#"
const assert = require('node:assert/strict');
const module_ = new WebAssembly.Module(require('node:fs').readFileSync(0));
assert.deepEqual(WebAssembly.Module.imports(module_), []);
const exports_ = new WebAssembly.Instance(module_).exports;
const code = Number(process.argv[1]);
if (code) assert.throws(() => exports_.main(), WebAssembly.RuntimeError);
else assert.equal(exports_.main(), 42n);
assert.equal(exports_.panic_code.value, code);
"#,
        ])
        .arg(expected_panic.to_string())
        .stdin(Stdio::piped())
        .spawn()
        .expect("Node for quantity guest execution");
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    assert!(child.wait().unwrap().success());
}
