// Build with the browser compiler rlib as shown in .github/workflows/interval-pair.yml.
#[test]
fn compiled_interval_pair() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let bytes = atto_compiler::wasm::compile_interval_pair_v1().unwrap();
    assert_eq!(bytes, atto_compiler::wasm::compile_interval_pair_v1().unwrap());
    let mut node = Command::new("node")
        .arg("-e")
        .arg(
            r#"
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
"#,
        )
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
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

const RULE: &str = "invariant no_double_booking over rentals {
    exclude (car_id with equality, period with overlap);
}";

#[test]
fn typed_projection_and_rejection() {
    use atto_compiler::parser::exclusion_v1::FieldKind::*;
    use atto_compiler::wasm::compile_exclusion_v1 as compile;
    let fields = [("period", HalfOpenIntRange), ("id", Int), ("car_id", Int)];
    for (bad, expected) in [
        (RULE.replace("rentals", "other"), "E_INVARIANT_SCOPE"),
        (RULE.replace("car_id", "missing"), "E_INVARIANT_FIELD"),
        (RULE.replace("period", "id"), "E_INVARIANT_RELATION"),
        (RULE.replace("overlap", "equality overlap"), "E_INVARIANT_RELATION"),
        (RULE.replace("equality", "intersects"), "E_INVARIANT_RELATION"),
        (RULE.replace("period with overlap", "id with equality"), "E_INVARIANT_DUPLICATE"),
    ] {
        let err = compile(&bad, "rentals", &fields).unwrap_err();
        assert_eq!(err.code, expected);
        assert!(err.pos.line > 0);
    }
    for bad in [
        format!("{RULE} mutate();"),
        RULE.replace(";", ""),
        RULE.replace("period", "period()"),
        RULE.replace("no_double_booking", "return"),
    ] {
        assert!(compile(&bad, "rentals", &fields).is_err());
    }
    assert!(compile(RULE, "rentals", &[fields[0], fields[2], fields[2]]).is_err());
    let swapped = "invariant no_double_booking over rentals { /* test */ exclude(period with overlap, car_id with equality); }";
    let (plan, bytes) = compile(RULE, "rentals", &fields).unwrap();
    assert_eq!(plan.projection(), (2, 0));
    assert_eq!(plan.name(), "no_double_booking");
    assert_eq!(plan.collection(), "rentals");
    assert_eq!(compile(swapped, "rentals", &fields).unwrap(), (plan, bytes));
    assert_eq!(
        compile(&RULE.replace("car_id", "id"), "rentals", &fields).unwrap().0.projection(),
        (1, 0)
    );
}

#[test]
fn guest_backed_owner() {
    use atto_compiler::parser::exclusion_v1::FieldKind::*;
    use std::io::Write;
    use std::process::{Command, Stdio};
    let fields = [("period", HalfOpenIntRange), ("id", Int), ("car_id", Int)];
    let (plan, bytes) = atto_compiler::wasm::compile_exclusion_v1(RULE, "rentals", &fields).unwrap();
    let (key, range) = plan.projection();
    let mut node = Command::new("node")
        .arg("-e")
        .arg(include_str!("interval_owner.cjs"))
        .arg(key.to_string())
        .arg(range.to_string())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    node.stdin.take().unwrap().write_all(&bytes).unwrap();
    assert!(node.wait().unwrap().success());
}
