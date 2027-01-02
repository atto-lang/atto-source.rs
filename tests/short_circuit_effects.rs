//! `&&` and `||` share the ternary lowering but are not value conditionals:
//! a statement condition may call an ordinary function in either operand.
use atto_compiler::compile;

const DEFS: &str = "fnc probe(int x): bool { return x > 0; } fnc impure(int x): int { return x; } ";

fn main_with(body: &str) -> String {
    format!("{DEFS}pub fnc main(): int {{ {body} }}")
}

#[test]
fn ordinary_calls_are_admitted_in_short_circuit_operands() {
    for body in [
        "if probe(1) && probe(2) then return 1; fi return 0;",
        "if probe(1) || !probe(2) then return 1; fi return 0;",
        "if !(probe(1) && probe(2)) then return 1; fi return 0;",
        "if !((probe(1) || probe(2)) && probe(3)) then return 1; fi return 0;",
        "const bool both = (probe(1) && probe(2)); if both then return 1; fi return 0;",
    ] {
        compile(&main_with(body)).unwrap_or_else(|e| panic!("{e}: {body}"));
    }
}

#[test]
fn value_conditionals_stay_pure_around_and_inside_short_circuit_operands() {
    for body in [
        "return true ? 1 : impure(3);",
        "return probe(1) ? 1 : 0;",
        "return if true && probe(1) then 1 else 0 fi;",
        "return if (true || probe(1)) then 1 else 0 fi;",
        "const bool b = true ? true : probe(1); return 0;",
        "const bool b = (true ? probe(1) : false); return 0;",
        "if (true ? 1 : impure(3)) == 1 && true then return 1; fi return 0;",
    ] {
        let error = compile(&main_with(body)).expect_err(body);
        assert_eq!(error.code, "E_IF_EFFECT", "{body}: {error}");
    }
}

#[test]
fn a_pure_fnc_may_update_its_locals_but_not_inside_a_value_conditional() {
    compile("pure fnc p(int n): int { let int z = n; set z <- z + 1; return z; } pub fnc main(): int { return p(41); }").unwrap();
    for (source, code) in [
        ("pure fnc p(int n): int { let int z = n; return true ? seq! (z += 1, z) : 0; } pub fnc main(): int { return p(1); }", "E_PURE"),
        ("pub fnc main(): int { let int z = 1; return true ? seq! (z += 1, z) : 0; }", "E_IF_EFFECT"),
        ("fnc f(int n): bool { return n > 0; } pure fnc p(int n): bool { return n > 1 && f(n); } pub fnc main(): int { return 0; }", "E_PURE"),
    ] {
        let error = compile(source).expect_err(source);
        assert_eq!(error.code, code, "{source}: {error}");
    }
}
