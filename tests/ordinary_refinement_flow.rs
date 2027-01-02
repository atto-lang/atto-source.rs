use atto_compiler::{compile, compile_verified_strict, compile_with_imports};
use std::path::Path;

fn program(body: &str, contract: &str, arg: i64) -> String {
    format!(
        "type Small = int where self >= 1 and self <= 8;
        fnc guarded(int x, Small limit) -> int {contract} {{ {body} }}
        pub fnc main() -> int {{ return guarded({arg}, 3); }}"
    )
}

fn file(s: &str) -> Result<Vec<u8>, atto_compiler::diag::Diagnostic> {
    compile_with_imports(s, Path::new("flow.atto"), |_| panic!("unexpected import"))
}

#[test]
fn ordinary_and_file_targets_match_strict_control_flow() {
    for body in [
        "if 0 < x { return Integer.div_trunc(42, x); } return 0;",
        "if limit < x { return Integer.div_trunc(42, x); } return 0;",
        "let int d = x; while d < limit { set d <- d + 1; } return Integer.div_trunc(42, d);",
    ] {
        let s = program(body, "", 0);
        let strict = compile_verified_strict(&s).unwrap();
        assert_eq!(compile(&s).unwrap(), strict);
        assert_eq!(file(&s).unwrap(), strict);
    }
}

#[test]
fn every_reachable_return_must_satisfy_ensures() {
    let good = program("if x > 0 { return x; } return 1;", "ensures result > 0", 4);
    assert_eq!(
        compile(&good).unwrap(),
        compile_verified_strict(&good).unwrap()
    );
    assert_eq!(file(&good).unwrap(), compile(&good).unwrap());
    for (body, clause) in [
        ("if x > 0 { return x; } return 0;", "ensures result > 0"),
        (
            "let int y = x; if x > 0 { set y <- 42; } return y;",
            "ensures result <= x",
        ),
        (
            "let int y = 1; while y > 0 { set y <- 0; break; } return y;",
            "ensures result > 0",
        ),
    ] {
        let s = program(body, clause, 4);
        for check in [compile, compile_verified_strict, file] {
            assert_eq!(check(&s).unwrap_err().code, "E_REFINEMENT_POSTCONDITION");
        }
    }
}

#[test]
fn no_fallback_or_fact_leak_after_mutation_or_break() {
    for body in [
        "if x > limit { val n = x; } return Integer.div_trunc(42, x);",
        "let int d = x; if d > limit { set d <- 0; return Integer.div_trunc(42, d); } return 0;",
        "let int d = x; while d < limit { break; } return Integer.div_trunc(42, d);",
    ] {
        let s = program(body, "", 0);
        assert_eq!(compile(&s).unwrap_err().code, "E_VERIFY_UNPROVEN");
        assert_eq!(file(&s).unwrap_err().code, "E_VERIFY_UNPROVEN");
    }
    let s = program("if x > 1 { return x; } return 1;", "requires x > 0", 0);
    assert_eq!(compile(&s).unwrap_err().code, "E_REFINEMENT_PRECONDITION");
}

#[test]
fn flow_mode_is_local_to_the_callable() {
    let s = "type Small = int where self > 0;
        fnc checked(int x) -> int { if x > 0 { return x; } return 1; }
        fnc runtime(int x) -> int { return Integer.div_trunc(42, x); }
        pub fnc main() -> int { return runtime(checked(1)); }";
    assert_eq!(file(s).unwrap(), compile(s).unwrap());
    assert_eq!(
        compile_verified_strict(s).unwrap_err().code,
        "E_VERIFY_UNPROVEN"
    );
    let bad = s.replace(
        "-> int { return Integer.div_trunc(42, x);",
        "-> int ensures result > 0 { return 0;",
    );
    assert_eq!(
        compile(&bad).unwrap_err().code,
        "E_REFINEMENT_POSTCONDITION"
    );
}

#[test]
fn parameter_proofs_use_the_return_edge_without_narrowing_the_signature() {
    let source = "type Small = int where self > 0;
        @ensures(result <= x)
        fnc cap(int x) -> int ::
            if x >= 0 { return 0; }
            return x;
        end
        pub fnc main() -> int { return cap(1); }";
    for input in [source.to_owned(), source.replace("cap(1)", "cap(-1)")] {
        let ordinary = compile(&input).unwrap();
        assert_eq!(ordinary, compile_verified_strict(&input).unwrap());
        assert_eq!(ordinary, file(&input).unwrap());
    }
    // The signature alone does not give a lower bound for the sum.
    let sum = source.replace("cap(1)", "cap(1) + cap(-1)");
    assert_eq!(
        compile_verified_strict(&sum).unwrap_err().code,
        "E_VERIFY_UNPROVEN"
    );
    let bad = source.replace("return x;", "return 0;");
    for check in [compile, compile_verified_strict, file] {
        assert_eq!(check(&bad).unwrap_err().code, "E_REFINEMENT_POSTCONDITION");
    }
}
