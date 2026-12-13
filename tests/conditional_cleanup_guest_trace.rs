//! Actual Rust browser compiler -> Wasm callable cleanup refinement of Java #2727.
//! This is Wasm execution, not Rust-native/Cranelift AOT qualification.
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const HELPERS: &str = r#"
fnc predicate(bool value): bool {
    stdio.println(1);
    return value;
}
fnc inner(int value): int {
    defer { stdio.println(21); };
    defer { stdio.println(22); };
    stdio.println(value);
    return value;
}
fnc selected(int value): int {
    defer { stdio.println(31); };
    defer { stdio.println(32); };
    return inner(value);
}
"#;

fn forms(p: &str, a: &str, b: &str) -> [(String, bool); 6] {
    [
        (format!("val int v = if {p} then {a} else {b} fi; stdio.println(4); return v + 100;"), true),
        (format!("val int v = {p} ? {a} : {b}; stdio.println(4); return v + 100;"), true),
        (format!("val int v = {p} ? {{ return {a}; }} : {{ return {b}; }}; stdio.println(4); return v + 100;"), true),
        (format!("do if {p} then return {a}; else return {b}; fi"), false),
        (format!("if {p} do return {a}; else return {b}; fi"), false),
        (format!("if {p} {{ return {a}; }} else {{ return {b}; }}"), false),
    ]
}

fn execute(source: &str, expected: i64, expected_trace: &[i64]) {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e:?}"));
    let node = r#"
const fs = require('node:fs');
const assert = require('node:assert/strict');
const expected = BigInt(process.argv[1]);
const trace = JSON.parse(process.argv[2]).flatMap(n => [BigInt(n),'newline']);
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
  assert.deepEqual(events,trace);
  if (instance.exports.panic_code) assert.equal(instance.exports.panic_code.value,0);
})().catch(e => { console.error(e); process.exitCode=1; });
"#;
    let mut child = Command::new("node")
        .arg("-e").arg(node).arg(expected.to_string()).arg(format!("[{}]", expected_trace.iter().map(i64::to_string).collect::<Vec<_>>().join(",")))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().expect("Node required; no skipped guest tests");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{source}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn selected_nested_callable_cleanup_across_six_forms() {
    let mut cases = 0;
    for p in [true, false] {
        let selected = if p { 7 } else { 9 };
        for (body, expression) in forms(&format!("predicate({p})"), "selected(7)", "selected(9)") {
            let source = format!("{HELPERS}pub fnc main(): int {{ defer {{ stdio.println(5); }}; {body} }}");
            let mut trace = vec![1, selected, 22, 21, 32, 31];
            if expression { trace.push(4); }
            trace.push(5);
            execute(&source, selected + if expression { 100 } else { 0 }, &trace);
            cases += 1;
        }
    }
    assert_eq!(cases, 12);
}

#[test]
fn missing_imperative_else_has_no_inactive_registrations() {
    for body in [
        "do if predicate(false) then return selected(7); fi",
        "if predicate(false) do return selected(7); fi",
        "if predicate(false) { return selected(7); }"
    ] {
        let source = format!("{HELPERS}pub fnc main(): int {{ defer {{ stdio.println(5); }}; {body} stdio.println(4); return 42; }}");
        execute(&source, 42, &[1,4,5]);
    }
}

#[test]
fn repeated_selected_calls_retire_each_activation_before_the_next() {
    for p in [true, false] {
        let first = if p { 7 } else { 9 };
        let second = if p { 9 } else { 7 };
        let source = format!(
            "{HELPERS}pub fnc main(): int {{ defer {{ stdio.println(5); }}; \
             val int a = if predicate({p}) then selected(7) else selected(9) fi; \
             stdio.println(4); \
             val int b = if predicate({p}) then selected(9) else selected(7) fi; \
             stdio.println(6); return a * 10 + b; }}"
        );
        execute(
            &source,
            first * 10 + second,
            &[1, first, 22, 21, 32, 31, 4, 1, second, 22, 21, 32, 31, 6, 5],
        );
    }
}
