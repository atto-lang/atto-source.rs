//! A terminal guard proves an immutable divisor positive. Every other divisor is
//! checked while the program runs.
use atto_compiler::compile;

/// Whether the program divides with the helper that checks its operands. The
/// plain Wasm instruction would trap past every catch, so it needs a proof.
fn divides_checked(source: &str) -> bool {
    let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
    wasm.windows(12).any(|name| name == b"atto.int_div")
}

#[test]
fn terminal_positive_immutable_parameter() {
    for source in [
        "fnc divide(int n,int d):int{if d <= 0 {return -1;}return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,2);}",
        "fnc divide(int n,int d):int{if d <= 0 {return -1;}return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,0);}",
        "fnc divide(int n,int d):int{if d <= 0 {return -1;}return Integer.div_trunc(n+1, d);}pub fnc main():int{return divide(83,2);}",
        // The parameter cannot be rebound, so the fact survives later statements.
        "fnc divide(int n,int d):int{if d <= 0 {return -1;}const int z = 1;return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,2);}",
    ] {
        assert!(!divides_checked(source), "{source}");
    }
}

#[test]
fn unproved_or_non_dominating_divisor_is_checked() {
    for source in [
        "fnc divide(int n,int d):int{return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,2);}",
        "fnc divide(int n,int d):int{if d < 0 {return -1;}return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,0);}",
        "fnc divide(int n,int d):int{if n <= 0 {return -1;}return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,0);}",
        "fnc divide(int n,int d):int{if d <= 0 {const int z = 0;}return Integer.div_trunc(n, d);}pub fnc main():int{return divide(84,0);}",
        "fnc divide(int n,int d):int{if d <= 0 {return -1;}return Integer.div_trunc(n, d-1);}pub fnc main():int{return divide(84,1);}",
    ] {
        assert!(divides_checked(source), "{source}");
    }
}
