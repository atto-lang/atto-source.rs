//! Real parser/checker/wasm emitter; not an HTML or static binding claim.
use atto_compiler::compile;
#[test]
fn local_explicit_forms_equal_existing_lambda_bytes() {
    let baseline = compile("pub fnc main(): int { const f = |int x|: int -> x + 1; return f(41); }").unwrap();
    for source in [
        "pub fnc main(): int { const f = fnc(int x): int -> x + 1; return f(41); }",
        "pub fnc main(): int { fnc f = (int x): int -> x + 1; return f(41); }",
        "pub fnc main(): int { fnc f = |int x|: int -> x + 1; return f(41); }",
    ] {
        assert_eq!(compile(source).unwrap(), baseline, "{source}");
    }
}
#[test]
fn explicit_fnc_negative_controls() {
    for (source, code) in [
        ("pub fnc main(): int { fnc f = (int x, int x): int -> x; return f(41); }", "E_DUPLICATE"),
        ("pub fnc main(): int { const f = fnc(int x, int x): int -> x; return f(41); }", "E_DUPLICATE"),
        ("pub fnc main(): int { fnc f = (String x): int -> 42; return f(41); }", "E_UNSUPPORTED"),
        ("pub fnc main(): int { const f = fnc(int x): String -> x; return f(41); }", "E_UNSUPPORTED"),
    ] {
        assert_eq!(compile(source).unwrap_err().code, code, "{source}");
    }
    for source in [
        "pub fnc main(): int { const f = (int x): int -> x; return f(41); }",
        "pub fnc main(): int { fnc f = (int x) -> x; return f(41); }",
        "pub fnc main(): int { fnc f = (int x): int -> x return f(41); }",
        "pub fnc main(): int { fnc f = (int x): bool -> x; return f(41); }",
        "pub fnc main(): int { fnc f = (int x): int -> x; set f <- 5; return f(41); }",
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}
