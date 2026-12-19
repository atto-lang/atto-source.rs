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
fn existing_legacy_binding_behavior_is_preserved() {
    assert!(check("let c = new Cell(); c.value = 42; return c.value;").is_ok());
    assert!(check("let c = new Cell(); c = new Cell(); return c.value;").is_ok());
    assert_eq!(check("val c = new Cell(); c = new Cell(); return c.value;").unwrap_err().code, "E_IMMUTABLE");
    assert_eq!(check("val c = new Cell(); c.value = 42; return c.value;").unwrap_err().code, "E_OWNERSHIP");
}
#[test]
fn permissions_do_not_replace_owner_and_field_checks() {
    assert_eq!(check("let c = new Cell(); c.fixed = 42; return c.value;").unwrap_err().code, "E_IMMUTABLE");
    assert_eq!(check("let c = new Cell(); val r = borrow! c; c.value = 42; return r.value;").unwrap_err().code, "E_BORROW");
    assert_eq!(check("let c = new Cell(); val d = take! c; c.value = 42; return d.value;").unwrap_err().code, "E_MOVED");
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

#[test]
fn local_alias_v2_scalar_wasm_and_parser_warning() {
    use atto_compiler::{lexer::lex, parser::Parser};
    let program = |decl: &str| format!("fnc pick(int n): int {{ {decl} return x; }} pub fnc main(): int {{ return pick(42); }}");
    let fixed = compile(&program("const x = n;")).unwrap();
    for decl in ["@x = n;", "@ x = n;", "@ x: int = n;", "@ int x = n;", "int @x = n;",
        "const mut x = n;", "@mut x = n;", "@ mut x = n;", "@ mut x: int = n;",
        "val x = n;", "val mut x = n;"] {
        let src=program(decl);
        let mut parser=Parser::new(lex(&src).unwrap());
        parser.parse_program().unwrap_or_else(|e| panic!("{decl}: {e}"));
        assert_eq!(parser.warnings().len(), usize::from(decl.starts_with("val mut")), "{decl}");
        if let Some(w)=parser.warnings().first() {
            assert_eq!(w.code,"redundant_mut");
            assert_eq!(w.pos.line,1);
            assert_eq!(w.pos.col as usize,src.find("mut").unwrap()+1);
        }
        assert_eq!(compile(&src).unwrap_or_else(|e| panic!("{decl}: {e}")),fixed,"{decl}");
    }
}
#[test]
fn local_alias_v2_rejects_fixed_root_and_context_escape() {
    for decl in ["@ mut x = 1; set x <- 42;", "val mut x = 1; set x <- 42;",
        "@ mut x=1; @x=42;", "@ x:int=true;", "const @x=42;", "let @x=42;",
        "mut @x=42;", "@ mut x;", "val mut mut x=42;", "@ x=42; return @x;"] {
        let src=format!("pub fnc main(): int {{ {decl} return x; }}");
        assert!(compile(&src).is_err(),"{src}");
    }
}
