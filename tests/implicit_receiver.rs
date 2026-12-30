use atto_compiler::compile;

fn program(methods: &str, call: &str) -> String {
    format!("fnc read(): int {{ return 99; }}
        define class ValueCell as
            {methods}
            pub answer(): int {{ return {call}; }}
        end
        pub fnc main(): int {{ let ValueCell box = new ValueCell(); return box.answer(); }}")
}

#[test]
fn implicit_and_explicit_calls_lower_identically_in_both_orders() {
    let zero = "read(): int { return 40; }";
    let one = "read(int n): int { return 40 + n; }";
    for methods in [format!("{zero} {one}"), format!("{one} {zero}")] {
        for call in ["read() + 2", "read(2)"] {
            let bare = compile(&program(&methods, call)).unwrap();
            let explicit = compile(&program(&methods, &format!("self.{call}"))).unwrap();
            assert_eq!(bare, explicit);
        }
    }
}

#[test]
fn method_family_is_selected_before_root_and_after_local() {
    let one = "read(int n): int { return n; }";
    let wrong = program(one, "read()");
    assert_eq!(compile(&wrong).unwrap_err().code, "E_ARITY");
    let duplicate = program(&format!("{one} {one}"), "read(42)");
    assert_eq!(compile(&duplicate).unwrap_err().code, "E_DUPLICATE");
    let shadow = program("read(): int { return 42; }", "read()")
        .replace("answer()", "answer(int read)").replace("box.answer(int read)", "box.answer(0)");
    let error = compile(&shadow).unwrap_err();
    assert_eq!(error.code, "E_UNSUPPORTED");
    assert!(error.message.contains("local value"));
}

#[test]
fn private_overload_cannot_borrow_public_sibling_visibility() {
    let source = program("pub read(): int { return 99; } read(int n): int { return n; }", "read(42)")
        .replace("box.answer()", "box.read(42)");
    assert_eq!(compile(&source).unwrap_err().code, "E_PRIVATE");
}
