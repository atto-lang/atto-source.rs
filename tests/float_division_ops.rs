//! `/` is a double, also on two ints; `Integer.div_trunc` is the whole-number division.
//! Compiles source to Wasm; actual guest execution is tested by Node suites.
use atto_compiler::compile;

#[test]
fn truncating_and_double_division_emit_wasm() {
    for source in [
        "pub fnc main(): int { return Integer.div_trunc(5, 2); }",
        "pub fnc main(): int { return Integer.div_trunc(-5, 2); }",
        "pub fnc main(): int { val result: int = Integer.div_trunc(5, 2); return result; }",
        "fnc half(float a, float b): float { return a / b; } pub fnc main(): int { if half(5.0, 2.0) eq 2.5 then return 42; fi return 1; }",
    ] {
        let guest = compile(source).unwrap_or_else(|e| panic!("division: {e}"));
        assert_eq!(&guest[..8], b"\0asm\x01\0\0\0");
    }
    // A divisor that is not proven nonzero is checked while the guest runs.
    let unproven = "fnc quotient(int a, int b): int { return Integer.div_trunc(a, b); } pub fnc main(): int { return quotient(-7, 3); }";
    compile(unproven).expect("checked division");
}

#[test]
fn double_division_cannot_implicitly_narrow() {
    for source in [
        "pub fnc main(): int { return 5 / 2; }",
        "pub fnc main(): int { return 4 / 2; }",
        "pub fnc main(): int { val int n = 4 / 2; return n; }",
        "pub fnc main(): int { let int n = 4; set n /= 2; return n; }",
        "fnc half(int n): int { return n / 2; } pub fnc main(): int { return half(4); }",
        "pub fnc main(): int { return 5.0 / 2.0; }",
        "pub fnc main(): int { val result: int = 5.0 / 2.0; return result; }",
        "pub fnc main(): int { return true / 2; }",
    ] {
        let error = compile(source).expect_err("invalid operand or narrowing must not emit Wasm");
        assert_eq!(error.code, "E_TYPE", "{source}: {error}");
    }
}

#[test]
fn named_integer_operations_emit_wasm_and_reject_invalid_arguments() {
    for source in [
        "pub fnc main(): int { return Integer.rem(-7, 3); }",
        "pub fnc main(): int { return Integer.mod(-7, -3); }",
        "pub fnc main(): int { return Integer.rem(-9223372036854775808, -1); }",
        "pub fnc main(): int { return Integer.mod(-1, -9223372036854775808); }",
    ] {
        let guest = compile(source).unwrap_or_else(|e| panic!("named integer operation: {e}"));
        assert_eq!(&guest[..8], b"\0asm\x01\0\0\0");
    }
    for source in [
        "pub fnc main(): int { return Integer.rem(true, 3); }",
        "pub fnc main(): int { return Integer.mod(7); }",
        "pub fnc main(): int { return Integer.rem(7, 3, 1); }",
        "pub fnc main(): int { return Integer.unknown(7, 3); }",
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}

/// Mixed ordering is exact: an i64 is never rounded to f64 first.
#[test]
fn mixed_integer_float_ordering_is_admitted() {
    for op in ["<", "<=", ">", ">="] {
        for (a, b) in [("9007199254740993", "9007199254740992.0"),
                       ("9007199254740992.0", "9007199254740993")] {
            let source = format!("pub fnc main(): int {{ if {a} {op} {b} then return 42; fi return 1; }}");
            let guest = compile(&source).unwrap_or_else(|e| panic!("{source}: {e}"));
            assert_eq!(&guest[..8], b"\0asm\x01\0\0\0");
        }
    }
}
