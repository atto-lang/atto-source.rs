use atto_compiler::{compile, compile_js};

fn reject(source: &str) {
    for outcome in [
        compile(source),
        compile_js(source).map(String::into_bytes),
    ] {
        assert!(outcome.is_err(), "unexpected admission: {source}");
    }
}

#[test]
fn option_payload_cannot_escape_or_mask_incomplete_initialization() {
    for body in [
        "self.n=x;",
        "self.n=x+1;",
        "if (x==None){self.n=1;}",
        "if (x==Some(false)){self.n=42;}else{self.n=0;}",
        "if (x is omitted){self.n=42;}else{self.n=0;}",
        "if (x==Some(1)){self.n=42;self.n=0;}else{self.n=0;}",
    ] {
        reject(&format!(
            "define struct A {{int n;}} with {{constructor(int? x){{{body}}}}}
            fnc main():int{{const A a=A::make(None);return a.n;}}"
        ));
    }
}
#[test]
fn defaults_require_literals_and_option_types() {
    for param in [
        "int? x? ??= true",
        "bool? x? ?= Some(0)",
        "int? x? ??= 2+3",
        "int? x? ?= 3 ?= 4",
        "int? x? ??= 3 ??= 4",
        "int? x ?= 3 ??= 1",
        "int? x? ? = 3",
        "int? x? ??= Some(None)",
        "int? x? ??= 9223372036854775808",
        "int? x? ?= 4 ??= Some(2+2)",
        "int? mut x",
        "Option<Option<int>> x",
    ] {
        reject(&format!(
            "define struct A {{int n;}} with {{constructor({param}){{self.n=1;}}}}
            fnc main():int{{const A a=A::make(None);return a.n;}}"
        ));
    }
}
#[test]
fn expanded_option_slots_respect_parameter_limit() {
    for count in [10, 11] {
        let params = (0..count)
            .map(|i| format!("int? x{i}?"))
            .collect::<Vec<_>>()
            .join(",");
        let src = format!(
            "define struct A {{int n;}} with {{constructor({params}){{self.n=42;}}}}
            fnc main():int{{const A a=A::make();return a.n;}}"
        );
        if count == 10 {
            compile(&src).unwrap();
        } else {
            reject(&src);
        }
    }
}

#[test]
fn mutable_options_require_authority_and_checked_payloads() {
    let guest = |binding: &str, body: &str, call: &str| {
        format!(
            "define struct A {{int n;}} with {{constructor(){{self.n=0;}}
        mut mtd set(int? x):void{{{body}}}}}
        fnc main():int{{{binding} A a=A::make();{call}return a.n;}}"
        )
    };
    let valid = "self.n=(x==Some(0)) ? 42 : 0;";
    compile(&guest("val", valid, "a.set(Some(0));")).unwrap();
    reject(&guest("const", valid, "a.set(Some(0));"));
    reject(&guest("val", valid, "a.set(Some(false));"));
    reject(&guest("val", valid, "a.set(0);"));
    reject(&guest("val", "self.n=x;", ""));
    reject(&guest("val", "self.n=(x==None);", ""));
}

#[test]
fn product_expansion_preserves_nominal_identity_and_slot_limit() {
    let guest = |n: usize, arg: &str| {
        let fields = (0..n).map(|i| format!("int f{i};")).collect::<Vec<_>>().join("");
        let values = vec!["0"; n].join(",");
        format!(
            "define struct P {{{fields}}} define struct Q {{{fields}}}
             define struct A {{P p;}} with {{constructor(P p,int? x){{self.p=p;}}}}
             fnc main():int{{const A a=A::make({arg}::make{{{values}}},None);return a.p.f0;}}"
        )
    };
    compile(&guest(29, "P")).unwrap();
    reject(&guest(30, "P"));
    reject(&guest(2, "Q"));
}

#[test]
fn delegation_rejects_cycles_ambiguity_and_payload_escape_even_when_unused() {
    for members in [
        "constructor(int? x){constructor(true);}constructor(bool b){constructor(Some(1));}",
        "constructor(int? x){constructor(x);}constructor(int y){self.n=y;}",
        "constructor(int? x){constructor(Some(x));}",
        "constructor(int x){constructor(None);}constructor(bool? y){self.n=0;}constructor(int? y){self.n=1;}",
        "constructor(int x){constructor(Some(true));}constructor(int? y){self.n=1;}",
        "constructor(int x){constructor(Some(x+1));}constructor(int? y){self.n=1;}",
    ] {
        reject(&format!(
            "define struct A {{int n;}} with {{constructor(){{self.n=42;}}{members}}}
             fnc main():int{{const A a=A::make();return a.n;}}"
        ));
    }
}
