use atto_compiler::compile;
/// Whether the program divides with the helper that checks its operands. The
/// plain Wasm instruction would trap past every catch, so it needs a proof.
fn divides_checked(source: &str) -> bool {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    wasm.windows(12).any(|name| name == b"atto.int_div")
}

#[test]
fn safe_division() {
    for source in [
        "pub fnc main():int{return 39+Integer.div_trunc(7, 2);}",
        "pub fnc main():int{return 45+(Integer.div_trunc(-7, 2));}",
        "pub fnc main():int{return 45+Integer.div_trunc(7, -2);}",
        "fnc divide(int n):int{return Integer.div_trunc(n, 2);} pub fnc main():int{return divide(85);}",
        "pub fnc main():int{guard Integer.div_trunc(-9223372036854775808, 2) eq -4611686018427387904{return 1;}return 42;}",
        "pub fnc main():int{return Integer.div_trunc(-42, -1);}",
    ] { assert!(!divides_checked(source), "{source}"); }
}
#[test]
fn possibly_failing_division_is_checked() {
    for source in [
        "pub fnc main():int{return Integer.div_trunc(42, 0);}",
        "pub fnc main():int{return Integer.div_trunc(-9223372036854775808, -1);}",
        "fnc divide(int n,int d):int{return Integer.div_trunc(n, d);}pub fnc main():int{return divide(42,1);}",
        "fnc divide(int n):int{return Integer.div_trunc(n, -1);}pub fnc main():int{return divide(-42);}",
    ] { assert!(divides_checked(source), "{source}"); }
}
