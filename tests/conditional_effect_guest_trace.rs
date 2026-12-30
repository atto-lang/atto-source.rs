//! Actual Rust browser compiler -> Wasm guest refinement of conformance #921.
//! This is Wasm execution, not Rust-native/Cranelift AOT qualification.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const HELPERS: &str = r#"
fnc predicate(bool value): bool {
    stdio.println(1);
    return value;
}
fnc selected(int value): int {
    stdio.println(value);
    return value;
}
"#;

fn forms(p: &str, a: &str, b: &str) -> [(String, bool); 6] {
    [
        (format!("val int v = if {p} then {a} else {b} fi; return v + 100;"), true),
        (format!("val int v = {p} ? {a} : {b}; return v + 100;"), true),
        (format!("val int v = {p} ? {{ return {a}; }} : {{ return {b}; }}; return v + 100;"), true),
        (format!("do if {p} then return {a}; else return {b}; fi"), false),
        (format!("if {p} do return {a}; else return {b}; fi"), false),
        (format!("if {p} {{ return {a}; }} else {{ return {b}; }}"), false),
    ]
}

fn execute(source: &str, expected: i64, selected: i64) {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
    let node = r#"
const fs = require('node:fs');
const assert = require('node:assert/strict');
const expected = BigInt(process.argv[1]);
const selected = BigInt(process.argv[2]);
(async () => {
  const bytes = fs.readFileSync(0);
  assert.ok(WebAssembly.validate(bytes));
  const module = new WebAssembly.Module(bytes);
  const events = [];
  const allowed = new Set(['print_i64','print_newline']);
  for (const i of WebAssembly.Module.imports(module)) {
    assert.equal(i.module, 'atto');
    assert.equal(i.kind, 'function');
    assert.ok(allowed.has(i.name), 'unexpected host import: '+i.name);
  }
  const instance = new WebAssembly.Instance(module, {atto:{
    print_i64: n => events.push(n),
    print_newline: () => events.push('newline')
  }});
  assert.equal(instance.exports.main(), expected);
  assert.deepEqual(events,[1n,'newline',selected,'newline']);
  if (instance.exports.panic_code) assert.equal(instance.exports.panic_code.value,0);
})().catch(e => { console.error(e); process.exitCode=1; });
"#;
    let mut child = Command::new("node")
        .arg("-e").arg(node).arg(expected.to_string()).arg(selected.to_string())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required; no skipped guest tests");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{source}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn six_forms_observe_predicate_once_lazy_branch_and_return_scope() {
    let mut cases = 0;
    for p in [true, false] {
        let selected = if p { 7 } else { 9 };
        for ((body, expression), choice) in forms(&format!("predicate({p})"), "selected(7)", "selected(9)").into_iter().zip([
            "if gate then 7 else 9 fi", "gate ? 7 : 9", "gate ? { return 7; } : { return 9; }", "", "", ""
        ]) {
            let source = format!("{HELPERS}pub fnc main(): int {{ {body} }}");
            let source = if expression {
                // Keep the exact trace by evaluating the effectful predicate once
                // before the pure selection and calling selected once afterwards.
                assert_eq!(compile(&source).expect_err("impure value chain").code, "E_IF_EFFECT");
                format!("{HELPERS}pub fnc main(): int {{ val bool gate = predicate({p}); val int choice = {choice}; val int v = selected(choice); return v + 100; }}")
            } else { source };
            execute(&source, selected + if expression { 100 } else { 0 }, selected);
            cases += 1;
        }
    }
    assert_eq!(cases, 12);
}

#[test]
fn inactive_arms_require_static_type_admission() {
    let mut cases = 0;
    for (predicate, left, right) in [("true", "7", "false"), ("false", "false", "7")] {
        for (body, _) in forms(predicate, left, right) {
            let source = format!("pub fnc main(): int {{ {body} }}");
            let error = compile(&source).expect_err(&format!("must reject {source}"));
            assert_eq!(error.code, "E_TYPE", "{source}: {error:?}");
            cases += 1;
        }
    }
    assert_eq!(cases, 12);
}
