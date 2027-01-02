//! Direct local class owners under the local bindings v2 table in
//! atto-spec/spec/27-implicit-const-and-const-mut.md: `val` is `const mut`.
#![cfg(feature = "local-owner-permissions")]
use atto_compiler::compile;

fn check(body: &str) -> Result<Vec<u8>, atto_compiler::Diagnostic> {
    compile(&format!(
        "define class Cell as pub let int value = 1; pub final int fixed = 9; let int secret = 0; end
         pub fnc main(): int {{ {body} }}"
    ))
}

#[test]
fn name_and_field_permissions_are_independent() {
    for (binding, rebind, write) in [
        ("const", false, false),
        ("const mut", false, true),
        ("val", false, true),
        ("val mut", false, true),
        ("let", true, false),
        ("let mut", true, true),
    ] {
        for form in ["Cell x", "x: Cell", "x as Cell", "x"] {
            for (stmt, allowed) in [("set x <- new Cell();", rebind), ("x.value = 42;", write)] {
                let src = format!("{binding} {form} = new Cell(); {stmt} return x.value;");
                let result = check(&src);
                if allowed {
                    result.unwrap_or_else(|e| panic!("{src}: {e}"));
                } else {
                    assert_eq!(result.unwrap_err().code, "E_IMMUTABLE", "{src}");
                }
            }
        }
    }
}

#[test]
fn explicit_mut_preserves_owner_guards() {
    for (body, code) in [
        ("x.fixed = 3; return 0;", "E_IMMUTABLE"),
        ("x.secret = 3; return 0;", "E_PRIVATE"),
        ("val y = x; x.value = 2; return y.value;", "E_MOVED"),
        ("val y = borrow! x; x.value = 2; return y.value;", "E_BORROW"),
        ("x.value.foo = 2; return 0;", "E_OWNERSHIP"),
    ] {
        let src = format!("val mut Cell x = new Cell(); {body}");
        assert_eq!(check(&src).unwrap_err().code, code, "{src}");
    }
    // An alias is not a proven-unique owner, whichever binding holds it.
    let shared = "val x = new Cell(); val s = share! x; s.value = 2; return x.value;";
    assert!(check(shared).is_err());
}

#[test]
fn fresh_replacement_and_owner_moves_preserve_uniqueness() {
    check("let mut x = new Cell(); x.value = 3; set x <- new Cell(); x.value = 7; return x.value;").unwrap();
    // `take!` moves a unique object. It leaves no alias to y.
    let moved = "let mut x = new Cell(); val y = new Cell(); set x <- take! y;";
    check(&format!("{moved} x.value = 2; set x <- new Cell(); x.value = 4; return x.value;")).unwrap();
    assert_eq!(check(&format!("{moved} return y.value;")).unwrap_err().code, "E_MOVED");
}

#[test]
fn a_loan_cannot_upgrade_its_owner() {
    for binding in ["const", "let", "const mut", "val", "val mut", "let mut"] {
        let src = format!("{binding} x = new Cell(); block {{ val w = borrow! mut x; w.value = 42; }} return x.value;");
        if binding.ends_with("mut") || binding == "val" {
            check(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
        } else {
            assert_eq!(check(&src).unwrap_err().code, "E_IMMUTABLE");
        }
    }
}

#[test]
fn arrow_does_not_acquire_an_existing_owner() {
    // decisions/2026-12-31-arrow-borrows.md: a plain object on the right
    // lends. Both names can read, and neither can write during the loan.
    let loan = "let mut x = new Cell(); val y = new Cell(); set x <- y;";
    check(&format!("{loan} return x.value + y.value;")).unwrap();
    for write in ["x.value = 2;", "y.value = 2;"] {
        let source = format!("{loan} {write} return x.value + y.value;");
        assert_eq!(check(&source).unwrap_err().code, "E_BORROW", "{source}");
    }
    check(&format!("{loan} set x <- new Cell(); x.value = 3; y.value = 4; return x.value + y.value;")).unwrap();
}

#[test]
fn owners_from_calls_and_moves_keep_their_write_permission() {
    for init in ["mk()", "take! y"] {
        for binding in ["const", "let", "const mut", "val", "val mut", "let mut"] {
            let src = format!(
                "define class Cell as pub let int value = 1; end
                 fnc mk(): Cell {{ return new Cell(); }}
                 pub fnc main(): int {{ val y = new Cell(); {binding} x = {init};
                 block {{ val w = borrow! mut x; w.value = 42; }} return x.value; }}"
            );
            if matches!(binding, "const" | "let") {
                assert_eq!(compile(&src).unwrap_err().code, "E_IMMUTABLE", "{src}");
            } else {
                compile(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
            }
        }
    }
}

#[test]
fn let_mut_scalars_compile_exactly_like_let() {
    for body in [
        "x = 5; set x <- x + 1; return x;",
        "x = pick(4); while x < 9 do set x <- x + 1; done return x;",
        "x = true; set x <- false; return x ? 1 : 2;",
    ] {
        let source = |b: &str| format!("fnc pick(int n): int {{ return n; }} pub fnc main(): int {{ {b} {body} }}");
        assert_eq!(compile(&source("let mut")).unwrap(), compile(&source("let")).unwrap(), "{body}");
    }
}

#[test]
fn only_val_mut_reports_a_redundant_qualifier() {
    use atto_compiler::{lexer::lex, parser::Parser};
    for (binding, warnings) in [("val", 0), ("const mut", 0), ("val mut", 1), ("let mut", 0)] {
        let src = format!("pub fnc main(): int {{ {binding} x = 1; return x; }}");
        let mut parser = Parser::new(lex(&src).unwrap());
        parser.parse_program().unwrap();
        assert_eq!(parser.warnings().len(), warnings, "{binding}");
    }
}
