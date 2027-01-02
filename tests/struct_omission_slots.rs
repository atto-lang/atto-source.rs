use atto_compiler::{compile, compile_js};

#[test]
fn positional_holes_must_target_defaulted_slots() {
    for defaults in 0..8 {
        let params = (0..3)
            .map(|i| {
                let suffix = if defaults & (1 << i) != 0 {
                    "? ??= 1"
                } else {
                    ""
                };
                format!("int x{i}{suffix}")
            })
            .collect::<Vec<_>>()
            .join(",");
        for holes in 0..8 {
            let args = (0..3)
                .map(|i| match (holes & (1 << i) != 0, i) {
                    (false, _) => "2",
                    (true, 1) => "_",
                    _ => "omit",
                })
                .collect::<Vec<_>>()
                .join(",");
            let source = format!(
                "define struct A {{int n;}} with {{
                constructor({params}){{self.n=x0+x1+x2;}}
            }} fnc main():int{{const A a=A::make({args});return a.n;}}"
            );
            for outcome in [
                compile(&source),
                compile_js(&source).map(String::into_bytes),
            ] {
                if holes & !defaults == 0 {
                    assert!(!outcome.unwrap().is_empty(), "{source}");
                } else {
                    assert_eq!(outcome.unwrap_err().code, "E_ARITY", "{source}");
                }
            }
        }
    }
}

#[test]
fn only_bare_holes_are_contextual() {
    for arg in ["(omit)", "(_)", "omit + 1", "mut omit"] {
        let src = format!(
            "define struct A {{int n;}} with {{
            constructor(int x? ??= 42){{self.n=x;}}
        }} fnc main():int{{const A a=A::make({arg});return a.n;}}"
        );
        assert!(compile(&src).is_err(), "{src}");
        assert!(compile_js(&src).is_err(), "{src}");
    }
}
