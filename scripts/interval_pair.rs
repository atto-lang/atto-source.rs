
// Build with the browser compiler rlib as shown in .github/workflows/interval-pair.yml.
#[test]
fn compiled_interval_pair() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let bytes = atto_compiler::wasm::compile_interval_pair_v1().unwrap();
    assert_eq!(bytes, atto_compiler::wasm::compile_interval_pair_v1().unwrap());
    let mut node = Command::new("node").arg("-e").arg(r#"
const assert = require('node:assert/strict');
const moduleBytes = require('node:fs').readFileSync(0);
const m = new WebAssembly.Module(moduleBytes);
assert.deepEqual(WebAssembly.Module.imports(m), []);
const e = new WebAssembly.Instance(m).exports;
assert.equal(e.main(), 1n);
const pair = e.atto_interval_pair_v1;
const domain = [-(1n<<63n), -2n, -1n, 0n, 1n, 2n, (1n<<63n)-1n];
let cases = 0;
for (const a of domain) for (const b of domain)
for (const c of domain) for (const d of domain)
for (const car of [42n, 43n]) {
    const common = (b < d ? b : d) - (a > c ? a : c);
    const expected = a >= b || c >= d ? -1n : car === 42n && common > 0n ? 1n : 0n;
    assert.equal(pair(42n,a,b,car,c,d),expected);
    cases++;
}
assert.equal(cases, 4802);
assert.equal(e.panic_code.value,0);
"#).stdin(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(&bytes).unwrap();
    assert!(node.wait().unwrap().success());
}

#[test]
fn rejects_wrong_key_type_before_emission() {
    let source = include_str!("../src/wasm/interval_pair.atto");
    let bad = source.replace("interval_pair(42,", "interval_pair(false,");
    assert_ne!(source, bad);
    assert!(atto_compiler::compile(&bad).is_err());
    assert!(atto_compiler::compile(source).is_ok());
}
