//! The default build: `val` is `const mut`, so its object may change. Plain
//! `let` still may change its object too, unlike in the opt-in profile.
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
// The opt-in profile makes plain `let` owners read-only; see local_owner_permissions.rs.
#[cfg(not(feature = "local-owner-permissions"))]
#[test]
fn default_bindings_write_through_let_and_val_but_not_const() {
    assert!(check("let c = new Cell(); c.value = 42; return c.value;").is_ok());
    assert!(check("let c = new Cell(); set c <- new Cell(); return c.value;").is_ok());
    assert_eq!(check("val c = new Cell(); set c <- new Cell(); return c.value;").unwrap_err().code, "E_IMMUTABLE");
    for fixed in ["val", "val mut", "const mut"] {
        assert!(check(&format!("{fixed} c = new Cell(); c.value = 42; return c.value;")).is_ok(), "{fixed}");
    }
    assert_eq!(check("const c = new Cell(); c.value = 42; return c.value;").unwrap_err().code, "E_OWNERSHIP");
    assert_eq!(check("const c = new Cell(); val w = borrow! mut c; w.value = 42; return 0;").unwrap_err().code, "E_IMMUTABLE");
}
#[test]
fn permissions_do_not_replace_owner_and_field_checks() {
    assert_eq!(check("let c = new Cell(); c.fixed = 42; return c.value;").unwrap_err().code, "E_IMMUTABLE");
    assert_eq!(check("let c = new Cell(); val r = borrow! c; c.value = 42; return r.value;").unwrap_err().code, "E_BORROW");
    assert_eq!(check("let c = new Cell(); val d = take! c; c.value = 42; return d.value;").unwrap_err().code, "E_MOVED");
}

#[test]
fn typed_const_sigil_matches_keyword_wasm() {
    for (short, full) in [
        ("int @x = 42; return x;", "const int x = 42; return x;"),
        ("int @ x = 42; return x;", "const x = 42; return x;"),
        ("bool @x = true; if x then return 42; fi return 0;", "const bool x = true; if x then return 42; fi return 0;"),
        ("int @x = n; return x;", "const x = n; return x;"),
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
        "int @x = 1; set x <- 42; return x;",
        "int @x = 42; return @x;",
        "const @x = 42; return x;",
        "let @x = 42; return x;",
        "int @x; return 42;",
        "int @x = 1; const x = 42; return x;",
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
    for decl in ["@x = n;", "@ x = n;"] {
        assert_eq!(compile(&program(decl)).unwrap_err().code, "E_CONST_SIGIL_TYPE", "{decl}");
    }
    for decl in ["@ x: int = n;", "@ int x = n;", "int @x = n;",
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
        "mut @x=42;", "@ mut x;", "val mut mut x=42;", "int @ x=42; return @x;"] {
        let src=format!("pub fnc main(): int {{ {decl} return x; }}");
        assert!(compile(&src).is_err(),"{src}");
    }
}

#[test]
fn explicit_unary_pattern_capture_matches_legacy_checked_wasm() {
    let source = |p| format!("fnc pick(Option<int> x): int {{ return match x over on {p} -> n, on None -> 0 end; }} pub fnc main(): int {{ return pick(Some(42)); }}");
    let expected = compile(&source("Some(n)")).unwrap();
    for p in ["Some.(-> n)", "Some as n"] {
        assert_eq!(compile(&source(p)).unwrap(), expected, "{p}");
    }
    for p in ["Some.(n)", "Some.(42 -> n)", "Some.(-> mut n)", "Some.(-> @n)", "Some.(-> const n)", "Some.(Ok.(-> n))"] {
        assert!(compile(&source(p)).is_err(), "{p}");
    }
}

#[test]
fn constrained_scalar_capture_matches_existing_typed_guard() {
    let source = |pattern: &str| format!("fnc pick(Option<int> x): int {{ return match x over on {pattern} -> v, on Some(n) -> n, on None -> 7 end; }} pub fnc main(): int {{ return pick(Some(42)); }}");
    for literal in ["42", "-1", "0", "-9223372036854775808", "9223372036854775807"] {
        let guard = source(&format!("Some(v) when v eq {literal}"));
        let expected = compile(&guard).unwrap_or_else(|e| panic!("{guard}: {e}"));
        for pattern in [
            format!("Some.({literal} -> v)"),
            format!("Some.({literal} -> @v)"),
            format!("Some.({literal} -> const v)"),
            format!("Some of {literal} as @v"),
        ] {
            let new = source(&pattern);
            let actual = compile(&new).unwrap_or_else(|e| panic!("{new}: {e}"));
            assert_eq!(actual, expected, "{pattern}");
        }
    }
}

#[test]
fn constrained_capture_denies_uncovered_wrong_typed_duplicate_and_escaping_patterns() {
    for arms in [
        "on Some.(42 -> v) -> v, on None -> 7",
        "on Some(n) -> n, on Some.(42 -> v) -> v, on None -> 7",
        "on Some.(42 -> v) -> v, on Some.(42 -> w) -> w, on Some(n) -> n, on None -> 7",
        "on Some.(42 -> v) -> v, on Some(n) -> v, on None -> 7",
        "on Some.(42 -> mut v) -> v, on Some(n) -> n, on None -> 7",
        "on Some.(9223372036854775808 -> v) -> v, on Some(n) -> n, on None -> 7",
        "on Some.(42 -> v) when true -> v, on Some(n) -> n, on None -> 7",
    ] {
        let source = format!("fnc pick(Option<int> x): int {{ return match x over {arms} end; }} pub fnc main(): int {{ return pick(Some(42)); }}");
        assert!(compile(&source).is_err(), "{source}");
    }
    let wrong_type = "fnc pick(Result<int,string> x): int { return match x over on Err.(42 -> @v) -> 42, on Err(e) -> 7, on Ok(n) -> n end; } pub fnc main(): int { return pick(Err(\"error\")); }";
    assert!(compile(wrong_type).is_err());
}

#[test]
fn binding_free_adt_variant_matches_compile_without_payload_binding() {
    let src = |p: &str| format!("fnc pick(Option<int> x): int {{ return match x over on {p} -> 42, on None -> 7 end; }} pub fnc main(): int {{ return pick(Some(42)); }}");
    let bare = compile(&src("Some")).unwrap();
    assert_eq!(compile(&src("Some.(_)")).unwrap(), bare);
    for arms in ["on Some -> 42", "on Some -> 1, on Some.(_) -> 2, on None -> 0", "on Some -> n, on None -> 0", "on Ok -> 1, on Err -> 0"] {
        let source = format!("fnc pick(Option<int> x): int {{ return match x over {arms} end; }} pub fnc main(): int {{ return pick(Some(42)); }}");
        assert!(compile(&source).is_err(), "{source}");
    }
}
