//! A write in a loop ends what the range checker knew before the loop,
//! also when it is written `set x <- value`.
use atto_compiler::compile_verified_strict;

#[test]
fn a_loop_keeps_no_fact_about_a_variable_it_writes() {
    let program = |bound: &str, step: &str| {
        format!(
            "type Count = int where self >= 0 and self <= {bound}; \
             pub fnc main() -> int {{ let Count x = 1; let int i = 0; \
             while i < 5 {{ val int y = Integer.div_trunc(42, x); {step} set i <- i + 1; }} return x; }}"
        )
    };
    // The second round would divide by zero.
    let error = compile_verified_strict(&program("42", "set x <- 0;")).unwrap_err();
    assert_eq!(error.code, "E_VERIFY_UNPROVEN", "{error}");
    // Without the write, `x` is still 1.
    compile_verified_strict(&program("42", "")).unwrap();
}
