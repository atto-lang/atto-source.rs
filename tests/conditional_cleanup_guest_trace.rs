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
        for ((body, expression), choice) in forms(&format!("predicate({p})"), "selected(7)", "selected(9)").into_iter().zip([
            "if gate then 7 else 9 fi", "gate ? 7 : 9", "gate ? { return 7; } : { return 9; }", "", "", ""
        ]) {
            let source = format!("{HELPERS}pub fnc main(): int {{ defer {{ stdio.println(5); }}; {body} }}");
            let source = if expression {
                // Keep the exact trace by evaluating the effectful predicate once
                // before the pure selection and calling selected once afterwards.
                assert_eq!(compile(&source).expect_err("impure value chain").code, "E_IF_EFFECT");
                format!("{HELPERS}pub fnc main(): int {{ defer {{ stdio.println(5); }}; val bool gate = predicate({p}); val int choice = {choice}; val int v = selected(choice); stdio.println(4); return v + 100; }}")
            } else { source };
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
             val bool first_gate = predicate({p}); val int a = selected(if first_gate then 7 else 9 fi); \
             stdio.println(4); \
             val bool last_gate = predicate({p}); val int b = selected(if last_gate then 9 else 7 fi); \
             stdio.println(6); return a * 10 + b; }}"
        );
        execute(
            &source,
            first * 10 + second,
            &[1, first, 22, 21, 32, 31, 4, 1, second, 22, 21, 32, 31, 6, 5],
        );
    }
}

#[test]
fn ownership_effects_are_checked_before_scalar_erasure() {
    for expression in [
        "if true then take! x else 0 fi",
        "if false then take! x else 0 fi",
        "if true then 0 elif take! flag then 1 else 2 fi",
        "if false then 0 else const int y = take! x; y fi",
        "if true then 42 else drop! x; 0 fi",
        "if true then 42 else if false then take! x else 0 fi fi",
        "true ? 42 : take! x",
    ] {
        let source = format!("pub fnc main(): int {{ val int x = 42; val bool flag = true; return {expression}; }}");
        let err = compile(&source).expect_err(expression);
        assert_eq!(err.code, "E_IF_EFFECT", "{source}: {err}");
    }
    let source = "pure fnc hidden(int x): int { return take! x; } pub fnc main(): int { return if false then hidden(1) else 42 fi; }";
    assert_eq!(compile(source).expect_err(source).code, "E_PURE");
}

#[test]
fn pure_copy_preserves_owner_and_callable_cleanup() {
    execute("pub fnc main(): int { val int x = 21; defer { stdio.println(5); }; val int y = if false then 1 elif true then const int v = copy! x; v else 0 fi; return x + y; }", 42, &[5]);
    execute("pub fnc main(): int { val int x = 42; if true do return take! x; else do return 0; fi }", 42, &[]);
}

#[test]
fn user_methods_cannot_inherit_generated_query_purity() {
    let prefix = r#"
define class Counter as
    mut int n = 41;
    fnc observed(): int { stdio.println(self.n); return self.n + 1; }
    pub len(): int { return self.observed(); }
end
pub fnc main(): int { val c = new Counter();
"#;
    for expr in [
        "if true then 42 else c.len() fi",
        "if true then 42 elif c.len() eq 0 then 1 else 2 fi",
        "if false then c.len(); 7 else 42 fi",
        "true ? 42 : c.len()",
        "if false then const other = c; 1 else 42 fi",
    ] {
        let src = format!("{prefix} return {expr}; }}");
        assert_eq!(compile(&src).expect_err(expr).code, "E_IF_EFFECT", "{src}");
    }
    execute(&format!("{prefix} if true do return c.len(); else do return 0; fi }}"), 42, &[41]);
}

#[test]
fn lazy_boolean_calls_keep_their_enclosing_effect_contract() {
    let helper = "fnc mark(int n):bool { stdio.println(n); return true; }";
    for (expr, events) in [
        ("false && mark(1) || mark(2)", &[2][..]),
        ("true || mark(1) && mark(2)", &[][..]),
        ("mark(1) and mark(2) or mark(3)", &[1, 2][..]),
    ] {
        execute(&format!("{helper} pub fnc main():int {{ if {expr} then return 42; fi return 0; }}"), 42, events);
    }
    for body in ["if true || mark(1) then 42 else 0 fi", "false && mark(1) ? 0 : 42"] {
        let src = format!("{helper} pub fnc main():int {{ return {body}; }}");
        assert_eq!(compile(&src).unwrap_err().code, "E_IF_EFFECT");
    }
    let src = format!("{helper} pure fnc f():bool {{ return true || mark(1); }} pub fnc main():int {{ return 42; }}");
    assert_eq!(compile(&src).unwrap_err().code, "E_PURE");
}
