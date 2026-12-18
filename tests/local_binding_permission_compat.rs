//! Compatibility behavior must not change while local permissions are split.
use atto_compiler::compile;

const DECL: &str = r#"
define class Cell as
    pub let int value = 40;
    pub final int fixed = 7;
end
"#;
fn check(body: &str) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    compile(&format!("{DECL}\npub fnc main(): int {{ {body} }}"))
}

#[test]
fn const_sigil_is_exact_existing_const_admission() {
    for (short, full) in [
        ("int @x = 42; return x;", "const int x = 42; return x;"),
        ("@x = 42; return x;", "const x = 42; return x;"),
        ("bool @x = true; if x then return 42; fi return 0;", "const bool x = true; if x then return 42; fi return 0;"),
        ("@x = n; return x;", "const x = n; return x;"),
    ] {
        let source = |body| format!("fnc pick(int n): int {{ {body} }} pub fnc main(): int {{ return pick(42); }}");
        let actual = compile(&source(short)).unwrap_or_else(|e| panic!("{short}: {e:?}"));
        let expected = compile(&source(full)).unwrap_or_else(|e| panic!("{full}: {e:?}"));
        assert_eq!(actual, expected, "{short}");
    }
}
#[test]
fn const_sigil_does_not_grant_mutation_or_reference_syntax() {
    for body in [
        "@x = 1; set x <- 42; return x;",
        "@x = 42; return @x;",
        "const @x = 42; return x;",
        "let @x = 42; return x;",
        "int @x; return 42;",
        "@x = 1; const x = 42; return x;",
    ] {
        let src = format!("pub fnc main(): int {{ {body} }}");
        assert!(compile(&src).is_err(), "{src}");
    }
}
