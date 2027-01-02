//! `int a` and `a: int` are the same parameter, so an out-of-line method or
//! constructor must give the same Wasm for both.
use atto_compiler::compile;

fn method(params: &str) -> String {
    format!("define class X as\nend\npub mtd (X self) pick({params}) -> int {{ return a - b; }}\n\
             pub fnc main(): int {{ val x = new X(); return x.pick(50, 8); }}")
}

#[test]
fn out_of_line_methods_accept_both_parameter_orders() {
    let type_first = compile(&method("int a, int b")).unwrap();
    for params in ["a: int, b: int", "int a, b: int", "a: int, int b"] {
        assert_eq!(compile(&method(params)).unwrap_or_else(|d| panic!("{params}: {d}")), type_first, "{params}");
    }
}

#[test]
fn out_of_line_constructors_accept_both_parameter_orders() {
    let source = |param: &str| format!(
        "define class P as\n  let int v = 0;\n  pub get(): int {{ return self.v; }}\nend\n\
         constructor (P) ({param}): self {{ self.v = v; }}\n\
         pub fnc main(): int {{ val p = new P(42); return p.get(); }}");
    assert_eq!(compile(&source("v: int")).unwrap(), compile(&source("int v")).unwrap());
}

#[test]
fn both_orders_of_one_signature_are_duplicates() {
    let source = "define class X as\nend\npub mtd (X self) hi(int a) -> int { return a; }\n\
                  pub mtd (X self) hi(a: int) -> int { return a; }\npub fnc main(): int { return 0; }";
    assert_eq!(compile(source).unwrap_err().code, "E_DUPLICATE");
}

#[test]
fn mistakes_in_a_name_first_list_are_still_rejected() {
    for (params, code) in [("a: int, a: int", "E_DUPLICATE"), ("int a, a: int", "E_DUPLICATE"),
                           ("a:, b: int", "E_SYNTAX"), ("int a: int, b: int", "E_SYNTAX")] {
        let d = compile(&method(params)).unwrap_err();
        assert_eq!(d.code, code, "{params}: {d}");
    }
}
