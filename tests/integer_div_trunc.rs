//! `Integer.div_trunc(a, b)`: truncating i64 division. A zero divisor and the
//! minimum int divided by -1 are ordinary errors (atto-spec
//! decisions/2026-12-31-int-division.md).
use atto_compiler::compile;
use std::io::Write;
use std::process::{Command, Stdio};

const GUARD: &str = "if y <= 0 do return -1; fi";

fn code(source: &str) -> String {
    match compile(source) {
        Ok(_) => "COMPILED".into(),
        Err(e) => e.to_string(),
    }
}

/// Runs `main` in Node and returns its result and the panic code.
fn run(source: &str) -> String {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    let script = "const m=new WebAssembly.Module(require('fs').readFileSync(0));if(WebAssembly.Module.imports(m).length)throw Error('imports');const e=new WebAssembly.Instance(m,{}).exports;let r;try{r=String(e.main())}catch(x){if(!(x instanceof WebAssembly.RuntimeError))throw x;r='trap'}console.log(r+' '+e.panic_code.value)";
    let mut child = Command::new("node")
        .args(["-e", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{source}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn lit(n: i64) -> String {
    n.to_string()
}

#[test]
fn values_match_an_i128_reference() {
    let left = [i64::MIN, i64::MIN + 1, -1_000_000_007, -7, -6, -1, 0, 1, 6, 7, 1_000_000_007, i64::MAX - 1, i64::MAX];
    let positive = [1, 2, 3, 7, 8, 4_294_967_296, i64::MAX];
    let mut body = String::new();
    let mut id = 100;
    let mut check = |call: String, want: i128| {
        id += 1;
        body += &format!("  if {call} != {} do return {id}; fi\n", lit(i64::try_from(want).expect("fits")));
    };
    for a in left {
        for b in positive {
            // Rust's integer division truncates toward zero, as the spec requires.
            let want = i128::from(a) / i128::from(b);
            check(format!("divide({}, {})", lit(a), lit(b)), want);
            check(format!("Integer.div_trunc({}, {})", lit(a), lit(b)), want);
        }
    }
    for (a, b) in [(7, -2), (-7, -2), (i64::MIN, i64::MIN), (i64::MAX, i64::MIN), (42, -1), (i64::MAX, -1)] {
        check(format!("Integer.div_trunc({}, {})", lit(a), lit(b)), i128::from(a) / i128::from(b));
    }
    check("Integer.div_trunc(Integer.div_trunc(100, 7), 3)".into(), 4);
    check("Integer.div_trunc(40 + 45, 1 + 1) * 2 + Integer.rem(85, 2)".into(), 85);
    let source = format!(
        "fnc divide(int x, int y): int {{\n  {GUARD}\n  return Integer.div_trunc(x, y);\n}}\npub fnc main(): int {{\n{body}  return 42;\n}}\n"
    );
    assert_eq!(run(&source), "42 0", "the number names the failing check");
}

#[test]
fn the_operator_is_not_truncating_division() {
    for (named, infix) in [
        ("Integer.div_trunc(x, y)", "x / y"),
        ("Integer.div_trunc(x + 1, y)", "(x + 1) / y"),
        ("Integer.div_trunc(x, 8)", "x / 8"),
    ] {
        let source = |e: &str| {
            format!("fnc divide(int x, int y): int {{ {GUARD} return {e}; }} pub fnc main(): int {{ return divide(84, 2); }}")
        };
        compile(&source(named)).expect(named);
        assert_eq!(compile(&source(infix)).expect_err(infix).code, "E_TYPE", "{infix}");
    }
}

/// Each program prints its result, or "trap", and the panic code.
#[test]
fn an_unproven_divisor_is_checked_while_running() {
    const MIN: &str = "-9223372036854775808";
    for (call, want) in [
        ("divide(84, 2)", "42 0"),
        ("divide(-7, 2)", "-3 0"),
        ("divide(7, -2)", "-3 0"),
        ("divide(MIN, MIN)", "1 0"),
        ("divide(9223372036854775807, -1)", "-9223372036854775807 0"),
        ("divide(7, 0)", "trap 2"),
        ("divide(0, 0)", "trap 2"),
        ("divide(MIN, -1)", "trap 1"),
        ("Integer.div_trunc(7, 0)", "trap 2"),
        ("Integer.div_trunc(MIN, -1)", "trap 1"),
        // The left operand fails first, and both operands come before the check.
        ("Integer.div_trunc(divide(MIN, -1), divide(1, 0))", "trap 1"),
        ("Integer.div_trunc(divide(1, 1), divide(1, 0))", "trap 2"),
        ("divide(7, 2) * 100 + Integer.rem(7, 2) * 10 + Integer.mod(-7, 2)", "311 0"),
    ] {
        let source = format!(
            "fnc divide(int x, int y): int {{ return Integer.div_trunc(x, y); }} pub fnc main(): int {{ return {call}; }}"
        );
        assert_eq!(run(&source.replace("MIN", MIN)), want, "{call}");
    }
}

#[test]
fn a_failed_division_is_an_ordinary_error() {
    for (body, want) in [
        ("try { return divide(7, 0); } catch (Error e) { return 9; }", "9 0"),
        ("try { return divide(-9223372036854775808, -1); } catch (Error e) { return 9; }", "9 0"),
        ("try { return divide(7, 2); } catch (Error e) { return 9; }", "3 0"),
        ("try { return Integer.div_trunc(7, 0); } catch (Error e) { return 9; }", "9 0"),
        // An unused quotient still fails.
        ("try { const q = divide(7, 0); return 1; } catch (Error e) { return 9; }", "9 0"),
    ] {
        let source = format!(
            "fnc divide(int x, int y): int {{ return Integer.div_trunc(x, y); }} pub fnc main(): int {{ {body} }}"
        );
        assert_eq!(run(&source), want, "{body}");
    }
}

/// A proven divisor keeps the plain instruction and needs no helper.
#[test]
fn a_proven_divisor_needs_no_helper() {
    let helper = |body: &str| {
        let wasm = compile(&format!("fnc divide(int x, int y): int {{ {body} }} pub fnc main(): int {{ return divide(84, 2); }}")).expect(body);
        wasm.windows(12).any(|name| name == b"atto.int_div")
    };
    assert!(!helper("return Integer.div_trunc(x, 8);"));
    assert!(!helper("if y <= 0 do return -1; fi return Integer.div_trunc(x, y);"));
    assert!(helper("return Integer.div_trunc(x, y);"));
}

#[test]
fn operands_arity_and_shadowing_fail_closed() {
    for (source, want) in [
        ("pub fnc main(): int { return Integer.div_trunc(true, 1); }", "Integer.div_trunc requires exact int operands"),
        ("pub fnc main(): int { return Integer.div_trunc(1, 2.0); }", "Integer.div_trunc requires exact int operands"),
        ("pub fnc main(): int { return Integer.div_trunc(1); }", "E_ARITY"),
        ("pub fnc main(): int { return Integer.div_trunc(1, 2, 3); }", "E_ARITY"),
        ("pub fnc main(): int { const Integer = 7; return Integer.div_trunc(1, 2); }", "E_INTEGER_SHADOW"),
        ("fnc Integer(): int { return 1; } pub fnc main(): int { return Integer.div_trunc(1, 2); }", "E_INTEGER_SHADOW"),
    ] {
        let got = code(source);
        assert!(got.contains(want), "{source}: {got}");
    }
    assert_ne!(code("pub fnc main(): int { return Integer.div_floor(7, 2); }"), "COMPILED");
}

/// This profile has no floating point, so it refuses `/` on two ints.
#[test]
fn overflow_recovery_profile_uses_the_named_operation() {
    let source = |e: &str| {
        format!("fnc q(int a, int b): int {{ try {{ return {e}; }} catch (e) {{ if e is type DivisionByZeroError {{ return -9; }} else {{ throw e; }} fi }} finally {{ }} }} pub fnc main(): int {{ return q(7, 2); }}")
    };
    compile(&source("Integer.div_trunc(a, b)")).expect("named division");
    assert_eq!(compile(&source("a / b")).unwrap_err().code, "E_INT_DIVISION");
    assert!(compile(&source("Integer.rem(a, b)")).is_err());
}

#[test]
fn struct_constructors_type_both_divisions() {
    let source = |e: &str| {
        format!("define struct Half {{int value;}} with {{constructor(int n){{self.value={e};}}}} pub fnc main():int{{const Half h=Half::make(84);return h.value;}}")
    };
    compile(&source("n")).expect("the program without a division");
    compile(&source("Integer.div_trunc(n, 2)")).expect("named division");
    assert!(compile(&source("n / 2")).is_err(), "a double does not fit the int field");
}

/// Restricted expression checks that admitted `/` admit the named operation.
#[test]
fn nested_set_and_named_stages_admit_the_named_operation() {
    for source in [
        "pub fnc main(): int { let int n = 84; val int m = (set n <- Integer.div_trunc(n, 2)) + 0; return m; }",
        "pub fnc main(): int { return 84 |> fnc half(int n): int { return Integer.div_trunc(n, 2); }; }",
    ] {
        if let Err(e) = compile(source) { panic!("{source}: {e}"); }
    }
}
