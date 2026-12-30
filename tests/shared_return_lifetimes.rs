use atto_compiler::{compile, compile_with_loan_binding_census, loan_binding_census::Kind};

const CLASS: &str = "define class Item as pub let int value = 21; end";
const VIEW: &str = "fnc view<lt! a>(Borrow<Item, lt=a> x): Borrow<Item, lt=a> { return x; }";
fn program(decl: &str, body: &str) -> String {
    format!("{CLASS} {decl} pub fnc main(): int {{ let mut one = new Item(); {body} }}")
}

#[test]
fn valid_uncalled_identity_is_checked_then_erased() {
    let main = "pub fnc main(): int { return 42; }";
    for decl in [
        "fnc id<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }",
        "fnc id<T, lifetime! a>(Borrow<T, lt=a> x) -> Borrow<T, lt=a> { return x; }",
    ] {
        assert_eq!(compile(&format!("{decl} {main}")).unwrap(), compile(main).unwrap());
        assert!(compile(&format!("{} {main}", decl.replace("return x", "return absent"))).is_err());
    }
}

#[test]
fn equivalent_binders_and_elision_emit_the_same_checked_loan() {
    let body = "return view(one).value + one.value;";
    let reference = compile(&format!(
        "{CLASS} pub fnc main(): int {{ let mut one = new Item(); val alias = borrow! one; return alias.value + one.value; }}"
    ))
    .unwrap();
    for decl in [
        VIEW,
        "fnc view<T, lifetime! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }",
        "fnc view<T>(Borrow<T> x): Borrow<T> { return x; }",
        "fnc view(Item x): Borrow<Item> { return x; }",
        "fnc view<T, lt! T>(Borrow<T, lt=T> x): Borrow<T, lt=T> { return x; }",
    ] {
        let (bytes, loans) = compile_with_loan_binding_census(&program(decl, body)).unwrap();
        assert_eq!(bytes, reference, "{decl}");
        assert_eq!(loans.len(), 1);
        assert_eq!(loans[0].kind, Kind::SharedClass);
        assert_eq!(loans[0].owner, 0);
        assert!(loans[0].end.is_some());
    }
}

#[test]
fn generic_and_concrete_returns_follow_the_declared_owner() {
    let body = "let mut two = new Item(); two.value = 42; return select_input(one, two).value;";
    for (binders, ty) in [("lt! a, lt! b", "Item"), ("T, lt! a, lt! b", "T")] {
        let decl = format!("fnc select_input<{binders}>(Borrow<{ty}, lt=a> x, Borrow<{ty}, lt=b> y): Borrow<{ty}, lt=b> {{ return y; }}");
        let (_, loans) = compile_with_loan_binding_census(&program(&decl, body)).unwrap();
        assert_eq!(loans.len(), 1);
        assert_eq!(loans[0].owner, 1);
        let wrong = decl.replace("return y", "return x");
        assert_eq!(compile(&program(&wrong, body)).unwrap_err().code, "E_LIFETIME");
        assert!(compile(&program(&decl, &body.replace("one, two", "missing, two"))).is_err());
    }
}

#[test]
fn live_loans_block_write_and_drop_and_end_at_last_use() {
    let field = VIEW
        .replace("): Borrow<Item", "): Borrow<int")
        .replace("return x", "return x.value");
    for action in ["one.value = 42;", "drop! one;"] {
        let src = program(&field, &format!("val v = view(one); {action} return v + v;"));
        assert_eq!(compile(&src).unwrap_err().code, "E_BORROW");
    }
    let src = program(
        VIEW,
        "val v = view(one); val old = v.value; one.value = 22; return old + one.value - 1;",
    );
    let (_, loans) = compile_with_loan_binding_census(&src).unwrap();
    assert_eq!(loans[0].end, Some(2));
    assert!(compile(&program(&field.replace("x.value", "x.absent"), "return view(one);")).is_err());
}

#[test]
fn rejected_calls_cannot_bypass_loan_or_name_checks() {
    for body in [
        "val alias = view(one); return view(alias).value;",
        "val __atto_shared_result_0 = new Item(); return view(one).value;",
        "return view(new Item()).value;",
        "return view(one, one).value;",
        "val v = view(one); drop! one; return view(one).value;",
        "val v = view(one); return v;",
    ] {
        assert!(compile(&program(VIEW, body)).is_err(), "{body}");
    }
}

#[test]
fn a_read_only_formal_does_not_supply_owned_return_authority() {
    for body in [
        "return c;",
        "return take! c;",
        "val other = c; return other;",
        "drop! c; return new Item();",
    ] {
        let src = format!(
            "{CLASS} fnc steal(Item c): Item {{ {body} }} pub fnc main(): int {{ val item = new Item(); return steal(item).value; }}"
        );
        assert_eq!(compile(&src).unwrap_err().code, "E_BORROW", "{body}");
    }
    let fresh = format!("{CLASS} fnc fresh(Item c): Item {{ return new Item(); }} pub fnc main(): int {{ val item = new Item(); return fresh(item).value; }}");
    assert!(compile(&fresh).is_ok());
}

#[test]
fn diagnostics_identify_the_failed_lifetime_obligation() {
    for (decl, code, reason) in [
        (
            "fnc view<lt! a>(Borrow<Item, lt=b> x): Borrow<Item, lt=a> { return x; }",
            "E_LIFETIME",
            "unbound lifetime",
        ),
        (
            "fnc view<lt! a>(Borrow<Item, a> x): Borrow<Item, lt=a> { return x; }",
            "E_SYNTAX",
            "named lifetime",
        ),
        (
            "fnc view<lt! a, lt! b>(Borrow<Item, lt=a> x, Borrow<Item, lt=b> y): Borrow<Item, lt=a> { return y; }",
            "E_LIFETIME",
            "not universally justified",
        ),
    ] {
        let err = compile(&program(decl, "return 42;")).unwrap_err();
        assert_eq!(err.code, code);
        assert!(err.message.contains(reason), "{err:?}");
    }
}
