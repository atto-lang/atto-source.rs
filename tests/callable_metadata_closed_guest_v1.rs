//! Opt-in closed scalar metadata source qualification.
use atto_compiler::callable_metadata_syntax_v1::compile_closed_scalar;

const SCHEMA: &str = "@bind(int scale ?= 2, int bias ?= 1) fnc configured(int x) -> int { return scale*x+bias; }";
fn source(call: &str) -> String { format!("{SCHEMA} fnc main() -> int {{ return {call}; }}") }

#[test]
fn checked_source_emits_and_rejects() {
    let a = compile_closed_scalar(&source("configured::bind(bias=2,scale=4)(10)")).unwrap();
    let b = compile_closed_scalar(&source("configured::(scale=4,bias=2)(10)")).unwrap();
    assert_eq!(&a[..8], b"\0asm\x01\0\0\0");
    assert_eq!(a, b, "pure literal alias/order must produce identical bytes");
    assert!(atto_compiler::compile(&source("configured::(scale=4,bias=2)(10)")).is_err(), "default compiler must not implicitly enable this experimental profile");
    for call in [
        "configured::(scale=4,scale=2)(10)",
        "configured::(x=4)(10)",
        "configured::(scale=true)(10)",
        "configured::(scale=4)()",
        "configured::(scale=4)(10,20)",
        "configured::(scale=4)(10)+configured(1)",
        "configured::(scale=4)(configured::()(10))",
        "configured::(scale=4)(10)+__atto_metadata_wrapper_v1_0(1)",
        "configured::(scale=4)(10)+configured::(x=1)(1)",
        "configured::(scale=4)(stdio.read())",
        "configured::(scale=4)",
        "configured(10)",
    ] {
        assert!(compile_closed_scalar(&source(call)).is_err(), "{call}");
    }
    let at_limit = (0..8).map(|_| "configured::()(1)").collect::<Vec<_>>().join("+");
    assert!(compile_closed_scalar(&source(&at_limit)).is_ok());
    assert!(compile_closed_scalar(&source(&(at_limit + "+configured::()(1)"))).is_err());
    assert!(compile_closed_scalar(&source("configured::(scale=4)(10)+configured::(scale=2)(10)")).is_ok());
    for program in [
        // A binding on a declaration header cannot authorize an unbound call.
        "@bind(int k ?= 1) fnc f::(k=41)(int x) -> int { return x+k; } fnc main() -> int { return f(1); }",
        "@bind(int k ?= 1) fnc f::()(int x) -> int { return x+k; } fnc main() -> int { return f(1); }",
        "@bind(int return ?= 1) fnc f(int x) -> int { return x; } fnc main() -> int { return f::()(1); }",
        "@bind(int x ?= 1) fnc f(int x) -> int { return x; } fnc main() -> int { return f::()(1); }",
        "@bind(int k) fnc f(int x) -> int { return x+k; } fnc main() -> int { return f::()(1); }",
        "@bind(int k ?= 1) fnc f(int x) -> int { val y=x; return y+k; } fnc main() -> int { return f::()(1); }",
        "@bind(int k ?= 1) fnc f(int x) -> int { return other(x)+k; } fnc main() -> int { return f::()(1); }",
        "@bind(string k ?= \"x\") fnc f(int x) -> int { return x; } fnc main() -> int { return f::()(1); }",
        "@bind(int k ?= 1) fnc f(int x) -> int { return x+k; } fnc other() -> int { return 0; } fnc main() -> int { return f::()(1); }",
    ] {
        assert!(compile_closed_scalar(program).is_err(), "{program}");
    }
}

/// Real compiled guest execution, not a host arithmetic substitute.
/// Explicitly invoke with:
/// cargo test --test callable_metadata_closed_guest_v1 -- --ignored --nocapture
/// Missing Node or a failed Wasm validation/instantiation is an error.
#[test]
#[ignore = "requires Node WebAssembly runtime; run explicit guest gate"]
fn execute_real_wasm() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    for (call, want) in [
        ("configured::bind(bias=2,scale=4)(10)", 42i64),
        ("configured::(scale=4,bias=2)(10)", 42),
        ("configured::()(20)", 41),
        ("configured::(bias=-3)(20)", 37),
        ("configured::(scale=0,bias=42)(0)", 42),
        ("configured::(scale=-2,bias=2)(-20)", 42),
        ("configured::(scale=1,bias=0)(-9223372036854775808)", i64::MIN),
        ("configured::(scale=0,bias=-9223372036854775808)(0)", i64::MIN),
        ("configured::(scale=4,bias=2)(10)+configured::bind(scale=2,bias=1)(10)", 63),
        ("configured::(scale=4,bias=2)(10)-configured::bind(scale=2,bias=1)(10)", 21),
        ("configured::(scale=4,bias=2)(10)+1", 43),
        ("configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)", 24),
    ] {
        let bytes = compile_closed_scalar(&source(call)).unwrap();
        let mut child = Command::new("node")
            .args(["-e", include_str!("callable_metadata_wasm_shape_v1.cjs")])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("Node guest runtime");
        child.stdin.take().unwrap().write_all(&bytes).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "guest execution failed: {call}");
        assert_eq!(String::from_utf8(result.stdout).unwrap(), want.to_string(), "{call}");
    }
}
