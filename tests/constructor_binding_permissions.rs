//! Composition regressions: alias freshness is not binding permission.
use atto_compiler::compile;
const DECL: &str = r#"
define class Cell as
    pub let int value = 40;
    pub final int fixed = 7;
    constructor(int initial) { self.value = initial; }
end
"#;
fn source(body: &str) -> String {
    format!("{DECL}\npub fnc main(): int {{ {body} }}")
}
#[test]
fn constructor_forms_do_not_let_a_const_object_change() {
    let strict = cfg!(feature = "local-owner-permissions");
    let readonly_error = if strict { "E_IMMUTABLE" } else { "E_OWNERSHIP" };
    for init in ["new Cell(40)", "Cell.new(40)", "Cell.make(40)", "Cell(40)"] {
        let fixed_name = source(&format!("val c = {init}; c.value = 42; return c.value;"));
        assert!(compile(&fixed_name).is_ok(), "{init}");
        let readonly = source(&format!("const c = {init}; c.value = 42; return c.value;"));
        assert_eq!(compile(&readonly).unwrap_err().code, readonly_error, "{init}");
        let plain = source(&format!("let c = {init}; c.value = 42; return c.value;"));
        if strict {
            assert_eq!(compile(&plain).unwrap_err().code, "E_IMMUTABLE", "{init}");
        } else {
            assert!(compile(&plain).is_ok(), "{init}");
        }
        let writable = source(&format!("let mut c = {init}; c.value = 42; return c.value;"));
        assert!(compile(&writable).is_ok(), "{init}");
        let fixed = source(&format!("let mut c = {init}; c.fixed = 42; return c.value;"));
        assert_eq!(compile(&fixed).unwrap_err().code, "E_IMMUTABLE", "{init}");
        let moved = source(&format!("let mut c = {init}; val d = take! c; c.value = 42; return d.value;"));
        assert_eq!(compile(&moved).unwrap_err().code, "E_MOVED", "{init}");
        let loan = source(&format!("let mut c = {init}; val r = borrow! c; c.value = 42; return r.value;"));
        assert_eq!(compile(&loan).unwrap_err().code, "E_BORROW", "{init}");
    }
}
