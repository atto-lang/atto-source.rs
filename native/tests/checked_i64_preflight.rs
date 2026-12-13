//! Actual native crate regression for the historical static-i64 admission slice.
use oreslang_source_rs::{compile_checked_i64, compile_preflight_checked_i64};

#[test]
fn proven_overflow_is_rejected_before_emission() {
    let cases = [
        "return 9223372036854775807 + 1;",
        "return -9223372036854775808 - 1;",
        "return 3037000500 * 3037000500;",
        "const x = -9223372036854775808; return -x;",
        "const x = 9223372036854775807; const unused = x + 1; return 42;",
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
        "pub fnc main(): int { const x = 9223372036854775807; return x - 9223372036854775765; }",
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
    let error = compile_preflight_checked_i64("pub fnc main(): int { return missing + 1; }")
        .unwrap_err();
    assert!(error.starts_with("unknown_name:"), "{error}");
}

#[test]
fn canonical_java_llvm_checked_overflow_fixtures() {
    for (name, source) in [
        (
            "checked-add-overflow.atto",
            include_str!("fixtures/atto_scalar_checked_v1/checked-add-overflow.atto"),
        ),
        (
            "checked-sub-overflow.atto",
            include_str!("fixtures/atto_scalar_checked_v1/checked-sub-overflow.atto"),
        ),
        (
            "checked-mul-overflow.atto",
            include_str!("fixtures/atto_scalar_checked_v1/checked-mul-overflow.atto"),
        ),
        (
            "eager-unused-overflow.atto",
            include_str!("fixtures/atto_scalar_checked_v1/eager-unused-overflow.atto"),
        ),
    ] {
        let error = compile_preflight_checked_i64(source).unwrap_err();
        assert!(error.starts_with("checked_overflow:"), "{name}: {error}");
        assert!(!compile_checked_i64(source).unwrap().is_empty(), "{name}");
    }
    for source in [
        "pub fnc main(): int { return 9223372036854775807 - 1; }",
        "pub fnc main(): int { return 3037000499 * 3037000499; }",
    ] {
        assert!(!compile_preflight_checked_i64(source).unwrap().is_empty());
    }
}
