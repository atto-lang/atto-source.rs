//! Actual native crate regression for the historical static-i64 admission slice.
use oreslang_source_rs::{
    compile_checked_i64, compile_preflight_checked_i64, compile_static_admitted_i64,
};

#[test]
fn proven_overflow_is_rejected_before_emission() {
    let cases = [
        "return 9223372036854775807 + 1;",
        "return -9223372036854775808 - 1;",
        "return 3037000500 * 3037000500;",
        "const x: int = -9223372036854775808; return -x;",
        "const x: int = 9223372036854775807; const unused: int = x + 1; return 42;",
        "return 0 * (9223372036854775807 + 1);",
    ];
    for body in cases {
        let source = format!("pub fnc main(): int {{ {body} }}");
        let error = compile_preflight_checked_i64(&source).unwrap_err();
        assert!(error.starts_with("checked_overflow:"), "{body}: {error}");
        // The existing runtime-trapping API must still emit an object.
        assert!(!compile_checked_i64(&source).unwrap().is_empty());
    }
}

#[test]
fn eager_argument_overflow_is_rejected_even_for_unknown_call_result() {
    let source = "fnc first(int a, int b): int { return a; } pub fnc main(): int { return first(42, 9223372036854775807 + 1); }";
    assert!(compile_preflight_checked_i64(source)
        .unwrap_err()
        .starts_with("checked_overflow:"));
}

#[test]
fn safe_and_dynamic_operands_retain_runtime_checked_emission() {
    for source in [
        "pub fnc main(): int { const x: int = 9223372036854775807; return x - 9223372036854775765; }",
        "pub fnc main(): int { return -9223372036854775808 * 0; }",
        "fnc add(int a,int b): int { return a+b; } pub fnc main(): int { return add(9223372036854775807,1); }",
        "fnc id(int a): int { return a; } pub fnc main(): int { return id(42); }",
    ] {
        let object = compile_preflight_checked_i64(source).unwrap();
        assert!(!object.is_empty());
    }
}

#[test]
fn normal_name_validation_still_precedes_preflight() {
    let error =
        compile_preflight_checked_i64("pub fnc main(): int { return missing + 1; }").unwrap_err();
    assert!(error.starts_with("unknown_name:"), "{error}");
}

#[test]
fn both_api_spellings_share_exact_results() {
    for source in [
        "pub fnc main(): int { return 42; }",
        "pub fnc main(): int { return 9223372036854775807 + 1; }",
        "pub fnc main(): int { return missing; }",
        "fnc id(int a): int { return a; } pub fnc main(): int { return id(42); }",
        "pub fnc main(): int { const x: int = 40; return x + 2; }",
    ] {
        assert_eq!(
            compile_preflight_checked_i64(source),
            compile_static_admitted_i64(source),
            "{source}"
        );
    }
}

#[test]
fn static_preflight_preserves_checked_add_parentheses() {
    for (expr, overflow) in [
        ("(9223372036854775807+1)+(-1)", true),
        ("9223372036854775807+(1+(-1))", false),
        ("((-1)+1)+9223372036854775807", false),
        ("(-1)+(1+9223372036854775807)", true),
        ("(-9223372036854775808+(-1))+1", true),
        ("-9223372036854775808+((-1)+1)", false),
        ("(1+(-1))+(-9223372036854775808)", false),
        ("1+((-1)+(-9223372036854775808))", true),
    ] {
        let source = format!("pub fnc main(): int {{ return {expr}; }}");
        if overflow {
            assert!(
                compile_preflight_checked_i64(&source)
                    .unwrap_err()
                    .starts_with("checked_overflow:"),
                "{source}"
            );
        } else {
            assert!(!compile_preflight_checked_i64(&source).unwrap().is_empty());
        }
        assert!(!compile_checked_i64(&source).unwrap().is_empty());
    }
}
