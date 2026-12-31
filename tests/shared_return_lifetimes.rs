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

#[test]
fn a_pending_timer_checks_the_returned_loan_at_the_actual_await() {
    let src = program(VIEW, "val v = view(one); await sleeper(1ms); return v.value;").replace("pub fnc main", "pub susp fnc main");
    assert_eq!(compile(&src).unwrap_err().code, "E_LOAN_SUSPEND");
    compile(&src.replace(
        "await sleeper(1ms); return v.value;",
        "val n = v.value; await sleeper(1ms); return n;",
    ))
    .unwrap();
    compile(&src.replace("sleeper(1ms)", "0")).unwrap();
}

#[test]
fn class_mail_diagnostic_requires_a_proven_local_loan() {
    let actor = "define actor Sink as receive(ActorMail<Item> mail): void { return; } end";
    let src = format!("{CLASS} {actor} {VIEW} pub fnc main(): int {{ val item = new Item(); val alias = view(item); val sink = spawn Sink(); sink.send(alias); return item.value; }}");
    assert_eq!(compile(&src).unwrap_err().code, "E_ACTOR_LOAN_ESCAPE");
    let direct = src.replace(VIEW, "").replace("view(item)", "borrow! item");
    assert_eq!(compile(&direct).unwrap_err().code, "E_ACTOR_LOAN_ESCAPE");
    // Single-int nominal mail requires explicit move!/take!; general classes still fail closed.
    assert_eq!(
        compile(&direct.replace("send(alias)", "send(item)")).unwrap_err().code,
        "E_OWNERSHIP"
    );
    let general = "define class TwoFields as pub let int a = 1; pub let int b = 2; end
        define actor Sink as receive(ActorMail<TwoFields> mail): void { return; } end
        pub fnc main(): int { val item = new TwoFields(); val sink = spawn Sink(); sink.send(take! item); return 0; }";
    assert_eq!(compile(general).unwrap_err().code, "E_UNSUPPORTED_TYPE");
}

#[test]
fn embedded_child_loan_is_rooted_in_exactly_one_parent() {
    let src = "define class Leaf as pub let int n = 21; end
        define class Tree as pub let Leaf branch = new Leaf(); end
        fnc get(Tree t): Borrow<Leaf> { return t.branch; }
        fnc bump(mut Tree t): void { t.branch.n += 1; }
        pub fnc main(): int { let mut a = new Tree(); let mut b = new Tree();
          val v = get(a); bump(mut b); return v.n + b.branch.n - 1; }";
    let (_, loans) = compile_with_loan_binding_census(src).unwrap();
    assert_eq!(loans.len(), 1);
    assert_eq!(loans[0].owner, 0);
    assert_eq!(loans[0].kind, Kind::SharedClass);
    assert_eq!(compile(&src.replace("bump(mut b)", "bump(mut a)")).unwrap_err().code, "E_BORROW");
    for invalid in [
        src.replace("mut Tree t", "Tree t"),
        src.replace("get(a)", "get(v)"),
        src.replace("bump(mut b)", "bump(b)"),
        src.replace("b.branch.n", "b.n"),
        src.replace("return t.branch", "return t.missing"),
        src.replace("new Leaf()", "new Tree()"),
        src.replace("let mut b", "val b"),
        src.replace("v.n + b.branch.n - 1", "v"),
    ] {
        assert!(compile(&invalid).is_err(), "{invalid}");
    }
}

#[cfg(feature = "local-owner-permissions")]
#[test]
fn lowered_selector_does_not_grant_implicit_mutation() {
    let src = program(VIEW, "one.value = 42; return view(one).value;");
    assert_eq!(
        compile(&src.replace("let mut one", "let one")).unwrap_err().code,
        "E_IMMUTABLE"
    );
    assert!(compile(&src.replace("let mut one", "val one")).is_ok());
}

#[test]
fn projection_readers_require_available_named_roots() {
    let reader = "fnc sum(Item a, Item b): int { return a.value + b.value; }";
    let implicit = compile(&program(reader, "return sum(one, one) + one.value;")).unwrap();
    assert_eq!(implicit, compile(&program(reader, "return sum(borrow! one, one) + one.value;")).unwrap());
    for (body, code) in [
        ("return sum(one, take! one);", "E_BORROW"),
        ("return sum(new Item(), one);", "E_BORROW_AMBIGUOUS"),
        ("val other = take! one; return sum(one, other);", "E_MOVED"),
        ("val view = borrow! mut one; return sum(one, one) + view.value;", "E_BORROW"),
    ] {
        assert_eq!(compile(&program(reader, body)).unwrap_err().code, code, "{body}");
    }
}

#[test]
fn forwarded_shared_arguments_retain_one_proven_root() {
    let src = format!("{CLASS}
        fnc sum(borrow! Item a, borrow! Item b): int {{ return a.value + b.value; }}
        fnc forward(borrow! Item x): int {{ return sum(x, borrow! x); }}
        pub fnc main(): int {{ val root = new Item(); return forward(borrow! root); }}");
    let (_, loans) = compile_with_loan_binding_census(&src).unwrap();
    assert_eq!(loans.len(), 1);
    for args in ["x", "x, x, x", "x, root", "x, borrow! mut x"] {
        assert!(compile(&src.replace("x, borrow! x", args)).is_err(), "{args}");
    }
}

#[test]
fn elided_borrow_needs_one_input_owner() {
    for inputs in ["", "bool flag", "bool flag, Item a, Item b"] {
        let bad = format!("fnc get({inputs}): Borrow<Item> {{ val local = new Item(); return local; }}");
        assert_eq!(compile(&program(&bad, "return 42;")).unwrap_err().code, "E_LIFETIME");
    }
}

#[test]
fn method_projection_preserves_its_argument() {
    let decl = "define class Reader as pub read(Item i): int { return i.value; } end";
    let body = "val reader = new Reader(); return reader.read(one) + reader.read(borrow! one);";
    assert!(compile(&program(decl, body)).is_ok());
}

#[test]
fn checked_increment_needs_exclusive_permission_at_both_ends() {
    let src = program("fnc bump(mut Item p): void { p.value += 21; }",
                      "bump(mut one); return one.value;");
    let (_, loans) = compile_with_loan_binding_census(&src).unwrap();
    assert_eq!(loans.len(), 1);
    assert!(compile(&src.replace("mut Item", "Item")).is_err());
    assert_eq!(compile(&src.replace("mut one)", "one)")).unwrap_err().code, "E_BORROW_MUT_REQUIRED");
    assert_eq!(compile(&src.replace("let mut one", "val one")).unwrap_err().code, "E_BORROW");
    let overlap = src.replace("bump(mut one); return one", "val v = borrow! one; bump(mut one); return v");
    assert_eq!(compile(&overlap).unwrap_err().code, "E_BORROW");
}

#[test]
fn same_call_conflicts_follow_argument_evaluation_order() {
    for (params, args, expected) in [
        ("Item a, take! Item b", "one, take! one", "E_BORROW"),
        ("take! Item a, Item b", "take! one, one", "E_MOVED"),
        ("Item a, Item b", "b: take! one, a: one", "E_BORROW"),
    ] {
        let decl = format!("fnc combine({params}): int {{ return a.value + b.value; }}");
        let body = format!("return combine({args});");
        assert_eq!(compile(&program(&decl, &body)).unwrap_err().code, expected);
    }
}

#[test]
fn forwarding_cannot_upgrade_or_overlap_a_read() {
    for (params, input, args) in [
        ("borrow! mut Item a", "borrow! Item x", "borrow! mut x"),
        ("borrow! Item a, borrow! mut Item b", "borrow! mut Item x", "x, borrow! mut x"),
    ] {
        let decl = format!("fnc read({params}): int {{ return a.value; }}
            fnc forward({input}): int {{ return read({args}); }}");
        assert_eq!(compile(&program(&decl, "return 42;")).unwrap_err().code, "E_BORROW");
    }
}

#[test]
fn apostrophe_binder_is_not_a_string_literal() {
    let bad = "fnc get<T, 'a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }";
    assert_eq!(compile(&program(bad, "return 42;")).unwrap_err().code, "E_SYNTAX");
    assert_eq!(compile(&program("", "val x = 'oops; return 42;")).unwrap_err().code, "E_STRING");
}
