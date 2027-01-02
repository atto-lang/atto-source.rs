//! `xor`, `^^` and `Xor()` are one eager Boolean operator; `^^` on two ints stays
//! bitwise XOR (language owner decision, atto-spec #1086).
use atto_compiler::{compile, compile_js};
use std::io::Write;
use std::process::{Command, Stdio};

fn run(source: &str) -> i64 {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    let script = "const b=require('fs').readFileSync(0);\
        const i={atto:new Proxy({},{get:()=>()=>{}})};\
        process.stdout.write(String(new WebAssembly.Instance(new WebAssembly.Module(b),i).exports.main()))";
    let mut child = Command::new("node").arg("-e").arg(script)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("Node required");
    child.stdin.take().unwrap().write_all(&wasm).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{source}");
    String::from_utf8(out.stdout).unwrap().parse().unwrap()
}

fn main_of(expression: &str) -> String {
    format!("pub fnc main(): int {{ val bool r = {expression}; return r ? 1 : 0; }}")
}

#[test]
fn every_spelling_has_the_same_truth_table_and_bytes() {
    let source = |body: &str| format!(
        "fnc x(bool a, bool b): bool {{ return {body}; }} pub fnc main(): int {{ \
         let n = 0; if x(false,false) then n += 1; fi if x(false,true) then n += 2; fi \
         if x(true,false) then n += 4; fi if x(true,true) then n += 8; fi return n; }}");
    let call = compile(&source("Xor(a, b)")).unwrap();
    for body in ["a xor b", "a ^^ b"] {
        assert_eq!(run(&source(body)), 6, "{body}");
        assert_eq!(compile(&source(body)).unwrap(), call, "{body}");
        assert!(compile_js(&source(body)).is_ok(), "{body}");
    }
}

#[test]
fn integer_xor_is_unchanged() {
    assert_eq!(run("pub fnc main(): int { return 12 ^^ 10; }"), 6);
    assert_eq!(run("pub fnc main(): int { let int n = 12; n ^^= 10; return n; }"), 6);
}

#[test]
fn precedence_is_or_then_and_then_xor_then_equality() {
    for (short, grouped, value) in [
        ("true or true xor true", "true or (true xor true)", 1),
        ("false && true ^^ true", "false && (true ^^ true)", 0),
        ("false and true xor true", "false and (true xor true)", 0),
        ("true ^^ false && false", "(true ^^ false) && false", 0),
        ("true xor 1 eq 1", "true xor (1 eq 1)", 0),
        ("true ^^ 1 < 2", "true ^^ (1 < 2)", 0),
        ("true xor true xor true", "(true xor true) xor true", 1),
        ("true ^^ true xor true", "(true ^^ true) xor true", 1),
        ("!true xor true", "(!true) xor true", 1),
    ] {
        assert_eq!(run(&main_of(short)), value, "{short}");
        assert_eq!(compile(&main_of(short)).unwrap(), compile(&main_of(grouped)).unwrap(), "{short}");
    }
}

#[test]
fn both_operands_run_once_left_to_right() {
    for op in ["xor", "^^"] {
        // The right operand is reached whatever the left value is.
        for left in ["true", "false"] {
            let trap = format!("fnc bad(int n): bool {{ return 9223372036854775807 + n eq 0; }} \
                pub fnc main(): int {{ val bool r = {left} {op} bad(1); return 0; }}");
            let eager = trap.replace(&format!("{left} {op} bad(1)"), &format!("Xor({left}, bad(1))"));
            assert_eq!(compile(&trap).unwrap(), compile(&eager).unwrap());
        }
    }
}

#[test]
fn conditions_lambdas_and_generators_accept_both_spellings() {
    for op in ["xor", "^^"] {
        assert_eq!(run(&format!("pub fnc main(): int {{ if true {op} false then return 42; fi return 0; }}")), 42);
        assert_eq!(run(&format!("pub fnc main(): int {{ let bool go = true; let n = 0; while go {op} false {{ set go <- false; n += 1; }} return n; }}")), 1);
        assert_eq!(run(&format!("pub fnc main(): int {{ const f = |bool a, bool b|: bool -> a {op} b; return f(true, false) ? 42 : 0; }}")), 42);
    }
}

#[test]
fn operand_types_are_strict() {
    for expression in ["12 xor 10", "1 xor true", "true xor 0", "true ^^ 10", "12 ^^ false",
        "1.0 ^^ 2.0", "true ^^ \"x\"", "\"a\" xor \"b\"", "true && 1 xor 1"] {
        let d = compile(&main_of(expression)).expect_err(expression);
        assert_eq!(d.code, "E_TYPE", "{expression}: {d}");
    }
    assert!(compile("pub fnc main(): int { let bool b = true; b ^^= false; return 0; }").is_err());
    for malformed in ["true xor", "xor true", "true ^ false", "true ^ ^ false", "true XOR false"] {
        assert!(compile(&main_of(malformed)).is_err(), "{malformed}");
    }
}

#[test]
fn operator_words_are_not_variables_but_may_be_methods() {
    for word in ["and", "or", "xor"] {
        for source in [
            format!("pub fnc main(): int {{ val {word} = 1; return 0; }}"),
            format!("pub fnc main(): int {{ let int {word} = 1; return 0; }}"),
            format!("fnc f(int {word}): int {{ return 0; }} pub fnc main(): int {{ return f(1); }}"),
            format!("pub fnc main(): int {{ const f = |{word}| -> 1; return f(1); }}"),
        ] {
            assert_eq!(compile(&source).expect_err(&source).code, "E_RESERVED", "{source}");
        }
        assert_eq!(run(&format!("define class Holder as pub {word}(int n): int {{ return n; }} end \
            pub fnc main(): int {{ val b = new Holder(); return b.{word}(42); }}")), 42, "{word}");
    }
}
