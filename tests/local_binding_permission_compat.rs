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
