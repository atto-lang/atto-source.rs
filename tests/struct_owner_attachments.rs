use atto_compiler::{compile, compile_js};

#[test]
fn reject_invalid_attachments_before_emission() {
    for declaration in [
        "define constructor on B() {}",
        "define constructor on A with {}",
        "define constructor on A with () {",
        "define constructor on A() { constructor(true); }",
        "define constructor on A() {} define constructor on A with () {}",
        "define mtd on A get():int{return 1;} define mtd on A get():int{return 2;}",
        "define constructor on A() { self.x=1; }",
    ] {
        let source = format!("{declaration} define struct A as end fnc main():int{{const A a=A::make{{}};return 42;}}");
        assert!(compile(&source).is_err(), "{source}");
        assert!(compile_js(&source).is_err(), "{source}");
    }
}

#[test]
fn resolve_inline_delegation_after_external_constructor_is_known() {
    let source = "define struct A as int n; end with {constructor(){constructor(42);}}
        define constructor on A with (int x){self.n=x;}
        fnc main():int{const A a=A::make();return a.n;}";
    compile(source).unwrap();
    compile_js(source).unwrap();
}
