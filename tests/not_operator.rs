//! `not` is the word for `!` (atto-spec grammar.ebnf, `unary`).
use atto_compiler::compile;

const HELPERS: &str = "fnc big(int n): bool { return n > 10; }
define class Flag as pub let bool on = true; pub isOn(): bool { return self.on; } pub not(): bool { return !self.on; } end\n";

fn main(body: &str) -> String { format!("{HELPERS}pub fnc main(): int {{ val b = true; val n = 20; val f = new Flag(); {body} }}") }

/// Programs with `!` and the same programs with ` not ` are one guest.
#[test]
fn not_compiles_like_the_sign() {
    for body in [
        "if NOT b { return 1; } return 0;",
        "if NOT b do return 1; fi return 0;",
        "if NOT b then return 1; else return 0; fi",
        "if NOT big(n) { return 1; } return 0;",
        "if NOT (big(n)) { return 1; } return 0;",
        "if NOT (n > 3 and b) { return 1; } return 0;",
        "if NOT NOT b { return 1; } return 0;",
        "if NOT b and b or NOT big(3) { return 1; } return 0;",
        "if b && NOT big(3) { return 1; } return 0;",
        "if NOT f.isOn() { return 1; } return 0;",
        "if NOT f.on eq b { return 1; } return 0;",
        "let i = 0; while NOT (i eq 3) { set i <- i + 1; } return i;",
        "val c = NOT b; val d = NOT false; return c eq d ? 1 : 0;",
        "val bool c = NOT big(n); return NOT c ? 1 : 2;",
        "let c = b; set c <- NOT c; return NOT c ? 1 : 2;",
        "return NOT b ? 1 : 2;",
        "return n > (NOT b ? 1 : 2) ? 1 : 0;",
    ] {
        let word = compile(&main(&body.replace("NOT", "not"))).unwrap_or_else(|d| panic!("{body}: {d}"));
        let sign = compile(&main(&body.replace("NOT ", "!"))).unwrap_or_else(|d| panic!("{body}: {d}"));
        assert_eq!(word, sign, "{body}");
    }
}

#[test]
fn not_needs_a_bool_and_names_nothing_of_its_own() {
    for (body, code) in [
        ("if not n { return 1; } return 0;", "E_TYPE"),
        ("val not = true; return 0;", "E_RESERVED"),
        ("let bool not = true; return 0;", "E_RESERVED"),
    ] {
        assert_eq!(compile(&main(body)).unwrap_err().code, code, "{body}");
    }
    for source in [
        "fnc not(bool b): bool { return b; } pub fnc main(): int { return 0; }",
        "fnc f(bool not): bool { return true; } pub fnc main(): int { return 0; }",
    ] {
        assert_eq!(compile(source).unwrap_err().code, "E_RESERVED", "{source}");
    }
}

#[test]
fn a_method_may_be_called_not() {
    compile(&main("if f.not() { return 1; } return 0;")).unwrap();
}
