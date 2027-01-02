//! Bounded qualified constructor path: no claims about val mut or generic classes.
use atto_compiler::compile;
const DECL: &str = r#"define enum Capability as
    Stripped
    Dynamic
end
define enum OtherCapability as
    Stripped
    Dynamic
end
define class Controller as
    pub final Capability capability;
    pub let int count = 40;
    constructor(Capability initial) { self.capability = initial; }
end
"#;
fn source(body: &str) -> String {
    format!("{DECL}\npub fnc main(): int {{ {body} }}")
}
#[test]
fn qualified_and_prefix_constructor_compile() {
    for init in ["Controller.new(Capability.Dynamic)", "new Controller(Capability.Dynamic)"] {
        let bytes = compile(&source(&format!("let mut c = {init}; c.count = 42; return c.count;"))).unwrap();
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    }
}
#[test]
fn qualified_constructor_checks_arity_and_nominal_enum_identity() {
    for (body, want) in [
        ("val c = Controller.new(); return 0;", "E_ARITY"),
        ("val c = Controller.new(OtherCapability.Dynamic); return 0;", "E_TYPE"),
    ] {
        assert_eq!(compile(&source(body)).unwrap_err().code, want);
    }
}
#[test]
fn qualified_new_never_dispatches_on_values_or_unsupported_owners() {
    for body in [
        "val c = new Controller(Capability.Dynamic); val d = c.new(Capability.Dynamic); return 0;",
        "val Controller = 1; val c = Controller.new(Capability.Dynamic); return 0;",
        "val c = Capability.new(Capability.Dynamic); return 0;",
        "val c = Missing.new(Capability.Dynamic); return 0;",
    ] {
        assert_eq!(compile(&source(body)).unwrap_err().code, "E_UNSUPPORTED", "{body}");
    }
    let no_ctor = "define class C as end pub fnc main(): int { val c = C.new(); return 0; }";
    assert_eq!(compile(no_ctor).unwrap_err().code, "E_UNSUPPORTED");
}
#[test]
fn qualified_new_does_not_bypass_live_loans() {
    let body = "let mut c = Controller.new(Capability.Dynamic); val r = borrow! c; c.count = 42; return r.count;";
    assert_eq!(compile(&source(body)).unwrap_err().code, "E_BORROW");
}

#[test]
fn all_constructor_spellings_share_checked_constructor_path() {
    for init in [
        "new Controller(Capability.Dynamic)",
        "Controller.new(Capability.Dynamic)",
        "Controller.make(Capability.Dynamic)",
        "Controller(Capability.Dynamic)",
    ] {
        let bytes = compile(&source(&format!("let mut c = {init}; c.count = 42; return c.count;"))).unwrap();
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    }
}
#[test]
fn new_aliases_keep_semantic_rejections() {
    for init in ["Controller.make()", "Controller()"] {
        assert_eq!(compile(&source(&format!("val c = {init}; return 0;"))).unwrap_err().code, "E_ARITY");
    }
    for init in ["Controller.make(OtherCapability.Dynamic)", "Controller(OtherCapability.Dynamic)"] {
        assert_eq!(compile(&source(&format!("val c = {init}; return 0;"))).unwrap_err().code, "E_TYPE");
    }
    for init in ["Controller.make(Capability.Dynamic)", "Controller(Capability.Dynamic)"] {
        let body = format!("let mut c = {init}; val r = borrow! c; c.count = 42; return r.count;");
        assert_eq!(compile(&source(&body)).unwrap_err().code, "E_BORROW");
    }
}

#[test]
fn authored_make_retains_legacy_dispatch_and_visibility() {
    let public = r#"
        define class Factory as
            pub let int value = 0;
            constructor(int value) { self.value = value; }
            pub static fnc make(int x): int { return x + 2; }
        end
        pub fnc main(): int { return Factory.make(40); }
    "#;
    let bytes = compile(public).unwrap();
    assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    let private = public.replace("pub static fnc make", "static fnc make");
    assert_eq!(compile(&private).unwrap_err().code, "E_PRIVATE");
    let wrong_arity = public.replace("Factory.make(40)", "Factory.make()");
    assert_eq!(compile(&wrong_arity).unwrap_err().code, "E_ARITY");
    let alias = public.replace("return Factory.make(40);", "val f = Factory.new(42); return f.value;");
    assert_eq!(compile(&alias).unwrap_err().code, "E_UNSUPPORTED");
}

#[test]
fn direct_alias_retains_local_shadow_and_constructor_free_rejection() {
    let shadow = "val Controller = 1; val c = Controller(Capability.Dynamic); return 0;";
    assert_eq!(compile(&source(shadow)).unwrap_err().code, "E_UNSUPPORTED");
    let no_ctor = "define class P as mut int n = 0; end pub fnc main(): int { val p = P(); return 0; }";
    assert_eq!(compile(no_ctor).unwrap_err().code, "E_NEW_REQUIRED");
}
