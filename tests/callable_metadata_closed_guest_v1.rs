//! Opt-in closed scalar metadata source qualification.
use atto_compiler::callable_metadata_syntax_v1::{compile_closed_scalar, compile_closed_scalar_js};

const SCHEMA: &str = "@bind(int scale ?= 2, int bias ?= 1) fnc configured(int x) -> int { return scale*x+bias; }";
fn source(call: &str) -> String { named_source("", call) }
fn named_source(bindings: &str, call: &str) -> String { format!("{SCHEMA} fnc main() -> int {{ {bindings} return {call}; }}") }

#[test]
fn checked_source_emits_and_rejects() {
    let a = compile_closed_scalar(&source("configured::bind(bias=2,scale=4)(10)")).unwrap();
    let b = compile_closed_scalar(&source("configured::(scale=4,bias=2)(10)")).unwrap();
    assert_eq!(&a[..8], b"\0asm\x01\0\0\0");
    assert_eq!(a, b, "pure literal alias/order must produce identical bytes");
    assert_eq!(
        compile_closed_scalar_js(&source("configured::bind(bias=2,scale=4)(10)")).unwrap(),
        compile_closed_scalar_js(&source("configured::(scale=4,bias=2)(10)")).unwrap(),
        "ESM literal aliases and permutations must be deterministic",
    );
    assert!(atto_compiler::compile_js(&source("configured::()(1)")).is_err());
    assert!(atto_compiler::compile(&source("configured::(scale=4,bias=2)(10)")).is_err(), "default compiler must not implicitly enable this experimental profile");
    for call in [
        "configured::(scale=4,scale=2)(10)",
        "configured::(x=4)(10)",
        "configured::(scale=true)(10)",
        "configured::(scale=4)()",
        "configured::(scale=4)(10,20)",
        "configured::(scale=4)(configured::()(10))",
        "configured::(scale=4)(10)+__atto_metadata_wrapper_v1_0(1)",
        "configured::(scale=4)(10)+configured::(x=1)(1)",
        "configured::(scale=4)(stdio.read())",
        "configured::(scale=4)",
    ] {
        assert!(compile_closed_scalar(&source(call)).is_err(), "{call}");
        assert!(compile_closed_scalar_js(&source(call)).is_err(), "ESM: {call}");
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
        assert!(compile_closed_scalar_js(program).is_err(), "ESM: {program}");
    }
}


#[test]
fn named_static_wrappers() {
    let bindings = "const warn = configured::(scale=4,bias=2); const info = configured::bind(scale=2,bias=1);";
    assert!(compile_closed_scalar(&named_source(bindings, "warn(10)+info(10)+warn(1)")).is_ok());
    let a = compile_closed_scalar(&named_source("const a = configured::(scale=4,bias=2);", "a(10)+a(1)")).unwrap();
    let b = compile_closed_scalar(&named_source("const b = configured::bind(bias=2,scale=4);", "b(10)+b(1)")).unwrap();
    assert_eq!(a,b,"alias names and literal ordering must not affect private wrapper bytes");
    for (bindings, call) in [
        ("const a = configured::(); const a = configured::(scale=4);", "a(1)"),
        ("let a = configured::();", "a(1)"),
        ("const a = configured::();", "a"),
        ("const a = configured::();", "a::(scale=3)(1)"),
        ("const a = configured::();", "a(1,2)"),
        ("const a = configured::(); const unused = configured::();", "a(1)"),
        ("const a = configured::(); const x = 0;", "a(1)"),
        ("const a = configured::();", "a(1)+x(1)"),
        ("const a = configured::();", "a(a(1))"),
        ("const scale = configured::();", "scale(1)"),
        ("const __atto_metadata_wrapper_v1_0 = configured::();", "__atto_metadata_wrapper_v1_0(1)"),
        ("const a = configured::();", "1 |> a()"),
        ("const a = configured::(scale=missing);", "a(1)"),
    ] {
        assert!(compile_closed_scalar(&named_source(bindings,call)).is_err(), "{bindings} {call}");
        assert!(compile_closed_scalar_js(&named_source(bindings,call)).is_err(), "ESM: {bindings} {call}");
    }
    assert!(compile_closed_scalar(&named_source("const a = 0;", "configured::()(1)")).is_err());
    let mut bindings = String::new();
    for i in 0..9 {
        use std::fmt::Write as _;
        write!(&mut bindings, "const a{i} = configured::();").unwrap();
    }
    let call = (0..9).map(|i| format!("a{i}(1)")).collect::<Vec<_>>().join("+");
    assert!(compile_closed_scalar(&named_source(&bindings,&call)).is_err());
}

// Balanced syntax isolates the invocation-count limit from the depth limit.
fn balanced_alias_calls(n: usize) -> String {
    assert!(n > 0);
    if n == 1 { return "a(1)".to_owned(); }
    format!("({}+{})", balanced_alias_calls(n / 2), balanced_alias_calls(n - n / 2))
}

#[test]
fn repeated_static_alias_call_budget() {
    let bindings = "const a = configured::();";
    for n in [1, 8, 16, 31, 32] {
        let program = named_source(bindings, &balanced_alias_calls(n));
        assert!(compile_closed_scalar(&program).is_ok(), "admission at {n} calls");
    }
    for n in [33, 64] {
        let program = named_source(bindings, &balanced_alias_calls(n));
        assert!(compile_closed_scalar(&program).is_err(), "reject {n} calls");
    }
}

/// Real compiled guest execution, not a host arithmetic substitute.
/// Explicitly invoke with:
/// cargo test --test callable_metadata_closed_guest_v1 -- --ignored --nocapture
/// Missing Node or a failed Wasm validation/instantiation is an error.
#[test]
#[ignore = "requires Node WebAssembly runtime; run explicit guest gate"]
fn execute_real_wasm_and_esm() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let immediate = [
        ("configured::bind(bias=2,scale=4)(10)", 42i64),
        ("configured::(scale=4,bias=2)(10)", 42),
        ("configured::()(20)", 41),
        ("configured(20)", 41),
        ("configured::(scale=4,bias=2)(10)+configured(10)", 63),
        ("configured::(bias=-3)(20)", 37),
        ("configured::(scale=0,bias=42)(0)", 42),
        ("configured::(scale=-2,bias=2)(-20)", 42),
        ("configured::(scale=1,bias=0)(-9223372036854775808)", i64::MIN),
        ("configured::(scale=0,bias=-9223372036854775808)(0)", i64::MIN),
        ("configured::(scale=4,bias=2)(10)+configured::bind(scale=2,bias=1)(10)", 63),
        ("configured::(scale=4,bias=2)(10)-configured::bind(scale=2,bias=1)(10)", 21),
        ("configured::(scale=4,bias=2)(10)+1", 43),
        ("configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)+configured::()(1)", 24),
    ];
    let named = [
        ("const warn = configured::(scale=4,bias=2); const info = configured::bind(scale=2,bias=1);", "warn(10)+info(10)+warn(1)", 69),
        ("const a = configured::();", "a(10)+a(20)+a(30)", 123),
        ("const a = configured::(scale=4,bias=2);", "configured(10)+a(10)", 63),
        ("const a = configured::(scale=1,bias=0); const b = configured::(scale=0,bias=42);", "a(-9223372036854775808)+b(0)", i64::MIN+42),
        ("const a = configured::(scale=3);", "a(10)+configured::()(1)+a(2)", 41),
    ];
    let cases = immediate.into_iter().map(|(call,want)| (source(call),want))
        .chain(named.into_iter().map(|(bindings,call,want)| (named_source(bindings,call),want)))
        .chain([31usize, 32].into_iter().map(|n| (
            named_source("const a = configured::();", &balanced_alias_calls(n)),
            3 * n as i64,
        )));
    fn execute(gate: &str, artifact: &[u8], program: &str) -> String {
        let mut child = Command::new("node")
            .args(["-e", gate])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("Node guest runtime");
        child.stdin.take().unwrap().write_all(artifact).unwrap();
        let result = child.wait_with_output().unwrap();
        assert!(result.status.success(), "guest execution failed: {program}");
        String::from_utf8(result.stdout).unwrap()
    }
    fn compare(program: &str, expected: &str) {
        let wasm = compile_closed_scalar(program).unwrap();
        let esm = compile_closed_scalar_js(program).unwrap();
        let a = execute(include_str!("callable_metadata_wasm_shape_v1.cjs"), &wasm, program);
        let b = execute(include_str!("callable_metadata_esm_gate_v1.cjs"), esm.as_bytes(), program);
        assert_eq!(a, expected, "Wasm: {program}");
        assert_eq!(b, expected, "ESM: {program}");
        assert_eq!(a, b, "target parity: {program}");
    }
    for (call, want) in cases {
        compare(&call, &want.to_string());
    }

    // Execute the full 16-slot schema against a weighted independent oracle.
    let schema = (0..16).map(|i| format!("int m{i} ?= {}",i-8)).collect::<Vec<_>>().join(",");
    let body = (0..16).map(|i| format!("m{i}*{}",i+1)).collect::<Vec<_>>().join("+");
    let base = format!("@bind({schema}) fnc f(int x) -> int {{ return x+({body}); }}");
    let default_sum = (0..16).map(|i| (i-8)*(i+1)).sum::<i64>();
    for call in ["f(42)", "f::()(42)"] {
        compare(&format!("{base} fnc main() -> int {{ return {call}; }}"), &(42+default_sum).to_string());
    }
    for j in 0..16i64 {
        let value = 100+j;
        let expected = 42+default_sum+(value-(j-8))*(j+1);
        let call = format!("f::(m{j}={value})(42)");
        compare(&format!("{base} fnc main() -> int {{ return {call}; }}"), &expected.to_string());
    }
    let values: Vec<i64> = (0..16).map(|j| 101-3*j).collect();
    let expected = 42+values.iter().enumerate().map(|(j,v)| *v*(j as i64+1)).sum::<i64>();
    for order in [(0..16).collect::<Vec<usize>>(),(0..16).rev().collect(),vec![15,0,14,1,13,2,12,3,11,4,10,5,9,6,8,7]] {
        let items = order.iter().map(|&j|format!("m{j}={}",values[j])).collect::<Vec<_>>().join(",");
        compare(&format!("{base} fnc main() -> int {{ return f::bind({items})(42); }}"), &expected.to_string());
    }
    // Intermediate overflow must trap even if subsequent addition cancels it.
    let extremes = [
        (i64::MAX, 2, -i64::MAX), (i64::MIN, -1, -1),
        (i64::MAX, 1, 0), (i64::MIN, 1, 0),
        (i64::MAX, 1, 1), (i64::MIN, 1, -1),
        (i64::MIN, 0, i64::MAX), (i64::MAX, 0, i64::MIN),
        (i64::MAX/2, 2, 1), (i64::MIN/2, 2, 0),
        (i64::MAX/2+1, 2, -1), (i64::MIN/2-1, 2, 1),
        (-7, -11, -35), (17, -3, 51),
    ];
    for (x,scale,bias) in extremes {
        let expected = x.checked_mul(scale).and_then(|v|v.checked_add(bias))
            .map(|v|v.to_string()).unwrap_or_else(||"trap:1".to_owned());
        compare(&source(&format!("configured::(bias={bias},scale={scale})({x})")), &expected);
    }

    // Metadata must never be counted as ordinary arguments, including
    // zero and maximum arity. Noncommutative bodies detect reordered args.
    let zero = "@bind(int bias) fnc f() -> int { return bias; } fnc main() -> int { return f::(bias=42)(); }";
    compare("@bind(int bias ?= 42) fnc f() -> int { return bias; } fnc main() -> int { return f(); }", "42");
    compare(zero, "42");
    let two = "@bind(int scale ?= 2, int bias) fnc f(int x, int y) -> int { return scale*x-y+bias; } fnc main() -> int { return f::(bias=5)(19,1); }";
    compare(two, "42");
    let two_alias = "@bind(int scale ?= 2, int bias) fnc f(int x, int y) -> int { return scale*x-y+bias; } fnc main() -> int { const a = f::(bias=5); return a(19,1)+a(4,3); }";
    compare(two_alias, "52");
    let params = (0..16).map(|i| format!("int p{i}")).collect::<Vec<_>>().join(",");
    let weighted = (0..16).map(|i| format!("p{i}*{}",i+1)).collect::<Vec<_>>().join("+");
    let args = (0..16).map(|i| i.to_string()).collect::<Vec<_>>().join(",");
    let max = format!("@bind(int offset ?= 2) fnc f({params}) -> int {{ return {weighted}+offset; }} fnc main() -> int {{ return f::()({args}); }}");
    let want = (0..16).map(|i| i*(i+1)).sum::<i64>()+2;
    compare(&max, &want.to_string());
    let arg_trap = "@bind(int bias ?= 0) fnc f(int x, int y) -> int { return bias; } fnc main() -> int { return f::()(1,9223372036854775807+1); }";
    compare(arg_trap, "trap:1");
    for bad in [
        "@bind(int bias) fnc f() -> int { return bias; } fnc main() -> int { return f::()(); }",
        "@bind(int bias) fnc f() -> int { return bias; } fnc main() -> int { return f(); }",
        "@bind(int bias ?= 42) fnc f() -> int { return bias; } fnc main() -> int { return 42; }",
        "@bind(int bias ?= 1) fnc f(int x) -> int { return x+bias; } fnc main() -> int { return 1 |> f(); }",
        "@bind(int bias ?= 2) fnc f() -> int { return bias; } fnc main() -> int { return f::()(42); }",
        "@bind(int bias ?= 2) fnc f(int x, int y) -> int { return x-y+bias; } fnc main() -> int { return f::()(42); }",
        "@bind(int bias ?= 2) fnc f(int x, int y) -> int { return x-y+bias; } fnc main() -> int { return f::()(42,1,2); }",
        "@bind(int bias ?= 2) fnc f(int x, int bias) -> int { return x-bias; } fnc main() -> int { return f::()(42,1); }",
    ] {
        assert!(compile_closed_scalar(bad).is_err(), "Wasm admitted {bad}");
        assert!(compile_closed_scalar_js(bad).is_err(), "ESM admitted {bad}");
    }
    for program in [
        source("configured::(scale=2,bias=0)(9223372036854775807)"),
        source("configured::(scale=1,bias=1)(9223372036854775807)"),
        source("configured::(scale=-1,bias=0)(-9223372036854775808)"),
        source("configured::(scale=1,bias=0)(9223372036854775807)+configured::(scale=0,bias=1)(0)"),
        named_source("const a = configured::(scale=1,bias=0);", "a(-9223372036854775808)-a(1)"),
    ] {
        compare(&program, "trap:1");
    }
}

#[test]
fn direct_defaults_are_explicitly_opt_in_and_bounded() {
    let direct = source("configured(10)");
    assert!(compile_closed_scalar(&direct).is_ok());
    assert!(compile_closed_scalar_js(&direct).is_ok());
    assert!(atto_compiler::compile(&direct).is_err());
    assert!(atto_compiler::compile_js(&direct).is_err());
    let calls = (0..8).map(|_| "configured(1)").collect::<Vec<_>>().join("+");
    assert!(compile_closed_scalar(&source(&calls)).is_ok());
    assert!(compile_closed_scalar(&source(&(calls + "+configured(1)"))).is_err());
    assert!(compile_closed_scalar(&source("configured(1)+configured::()(2)")).is_ok());
}

#[test]
fn checked_metadata_allocation_census_matches_explicit_scalar_context() {
    use atto_compiler::callable_metadata_syntax_v1::compile_closed_scalar_with_census;
    let configured = source("configured::(scale=4,bias=2)(10)");
    let explicit = "fnc configured(int scale, int bias, int x) -> int { return scale*x+bias; } fnc main() -> int { return configured(4,2,10); }";
    let (bytes, census) = compile_closed_scalar_with_census(&configured).unwrap();
    let (_, baseline) = atto_compiler::compile_with_allocation_census(explicit).unwrap();
    assert_eq!(bytes, compile_closed_scalar(&configured).unwrap());
    assert_eq!(census, baseline);
    assert_eq!(census.bytes, 0);
    assert!(!census.heap_enabled && census.allocations.is_empty());
    for program in [source("configured(10)"), named_source("const a = configured::(scale=4,bias=2);", "a(10)+a(1)")] {
        let (wasm, receipt) = compile_closed_scalar_with_census(&program).unwrap();
        assert_eq!(wasm, compile_closed_scalar(&program).unwrap());
        assert_eq!(receipt, baseline);
    }
}

#[test]
fn checked_wrapper_metadata_slots_preserve_all_sixteen_values() {
    let schema=(0..16).map(|i|format!("int m{i} ?= {}",i-8)).collect::<Vec<_>>().join(",");
    let body=(0..16).map(|i|format!("m{i}*{}",i+1)).collect::<Vec<_>>().join("+");
    let base=format!("@bind({schema}) fnc f(int x) -> int {{ return x+({body}); }}");
    for call in ["f(42)","f::()(42)","f::(m15=-99,m0=88)(42)"] {
        let source=format!("{base} fnc main() -> int {{ return {call}; }}");
        assert!(compile_closed_scalar(&source).is_ok(), "{call}");
        assert!(compile_closed_scalar_js(&source).is_ok(), "{call}");
    }
}
