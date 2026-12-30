//! Direct local class owners under contracts/local-binding-mutability-v1.json.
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
        ("val", false, false),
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
    assert!(check("const mut Cell x = new Cell(); x.value = 2; return x.value;").is_err());
}

#[test]
fn direct_replacement_preserves_but_never_recreates_freshness() {
    check("let mut x = new Cell(); x.value = 3; set x <- new Cell(); x.value = 7; return x.value;").unwrap();
    let alias = "let mut x = new Cell(); val y = new Cell(); x = y; set x <- new Cell(); x.value = 4; return x.value;";
    assert_eq!(check(alias).unwrap_err().code, "E_OWNERSHIP");
}

#[test]
fn a_loan_cannot_upgrade_its_owner() {
    for binding in ["val", "let", "val mut", "let mut"] {
        let src = format!("{binding} x = new Cell(); block {{ val w = borrow! mut x; w.value = 42; }} return x.value;");
        if binding.ends_with("mut") {
            check(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
        } else {
            assert_eq!(check(&src).unwrap_err().code, "E_IMMUTABLE");
        }
    }
}

#[test]
fn arrow_does_not_acquire_an_existing_owner() {
    let src = "let x = new Cell(); val y = new Cell(); set x <- y; return x.value;";
    assert_eq!(check(src).unwrap_err().code, "E_OWNERSHIP");
}
