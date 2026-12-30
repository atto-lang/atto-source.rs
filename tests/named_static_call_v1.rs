use atto_compiler::compile;

const PREFIX: &str = "fnc combine(a: int, b: int): int { return a*10+b; } pub fnc main():int { ";
fn body(t: &str) -> String { format!("{PREFIX}{t} }}") }

#[test]
fn named_static_invocations_are_byte_identical() {
    let expected = compile(&body("return combine(4,2);")).unwrap();
    for t in ["return combine.call(4,2);", "return combine.call 4,2;",
              "return (combine.call 4,2);"] {
        assert_eq!(compile(&body(t)).unwrap(), expected, "{t}");
    }
}

#[test]
fn ownership_argument_paths_match_direct_invocation() {
    for qualifier in ["borrow!", "share!", "take!", "copy!", "copy!!", "borrow! mut", "borrow! mut!", "mut", "mut!"] {
        let prefix = "val x = 4; return ";
        let direct = compile(&body(&format!("{prefix}combine({qualifier} x,2);")));
        let delimited = compile(&body(&format!("{prefix}combine.call({qualifier} x,2);")));
        let bare = compile(&body(&format!("{prefix}combine.call {qualifier} x,2;")));
        match direct {
            Ok(bytes) => { assert_eq!(delimited.unwrap(),bytes); assert_eq!(bare.unwrap(),bytes); }
            Err(e) => {
                assert!(delimited.is_err(), "delimited widened {qualifier}: {e}");
                assert!(bare.is_err(), "bare widened {qualifier}: {e}");
            }
        }
    }
    // Independent positive controls prevent an all-reject implementation.
    for q in ["borrow!", "share!", "copy!", "copy!!"] {
        assert!(compile(&body(&format!("val x = 4; return combine.call {q} x,2;"))).is_ok(), "{q}");
    }
}

#[test]
fn shadowing_and_noncallables_do_not_fall_back_to_global_function() {
    for t in ["val combine = 1; return combine.call 4,2;",
              "val combine = 1; return combine.call(4,2);",
              "return unknown.call 4,2;", "return combine.call 4;",
              "return combine.call true,2;"] {
        assert!(compile(&body(t)).is_err(), "{t}");
    }
    let nominal = "fnc c(int a,int b):int{return a+b;} define class Calculator as int bias: 1; end pub mtd (self: Calculator) call(int n) -> int :: self.bias+n end pub fnc main():int { val c = new Calculator(); return c.call(41); }";
    // A declared method named call follows ordinary receiver resolution.
    let direct = compile(nominal).unwrap();
    assert_eq!(compile(&nominal.replace("c.call(41)", "c.call 41")).unwrap(), direct);
    for invalid in ["c.call true", "c.call 41,1", "c.call 41,"] {
        assert!(compile(&nominal.replace("c.call(41)", invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn signed_named_function_arguments_use_ordinary_unary_rules() {
    for (a,b) in [("-5","4"),("+4","2"),("4","-2")] {
        let expected = compile(&body(&format!("return combine({a},{b});"))).unwrap();
        assert_eq!(compile(&body(&format!("return combine.call {a},{b};"))).unwrap(), expected);
        assert_eq!(compile(&body(&format!("return (combine.call {a},{b});"))).unwrap(), expected);
    }
}

#[test]
fn receiver_resolves_signed_operand_before_arity() {
    let prefix = "fnc negate(a: int): int { return -a; } pub fnc main():int { ";
    let source = |t: &str| format!("{prefix}{t} }}");
    let expected = compile(&source("return negate(-42);")).unwrap();
    for expression in ["negate.call -42", "negate.call - 42",
                       "negate.call -/*gap*/42"] {
        assert_eq!(compile(&source(&format!("return {expression};"))).unwrap(), expected, "{expression}");
    }
    let direct_error = compile(&source("return negate(-42,1);")).unwrap_err();
    assert_eq!(direct_error.code, "E_ARITY");
    for expression in ["negate.call -42,1", "negate.call - 42,1",
                       "negate.call -/*gap*/42,1"] {
        let err = compile(&source(&format!("return {expression};"))).unwrap_err();
        assert_eq!(err.code, direct_error.code, "{expression}: {err}");
    }
}

#[test]
fn signed_variable_and_grouped_argument_match_direct_call() {
    for (direct, bare) in [
        ("combine(-x,2)", "combine.call -x,2"),
        ("combine(-x,2)", "combine.call - x,2"),
        ("combine(+x,2)", "combine.call + /*gap*/ x,2"),
        ("combine(-(x+1),2)", "combine.call - (x+1),2"),
        ("combine(-5,2)", "combine.call -/*gap*/5,2"),
    ] {
        let expected = compile(&body(&format!("const x = 4; return {direct};"))).unwrap();
        for expr in [bare.to_owned(), format!("({bare})")] {
            assert_eq!(compile(&body(&format!("const x = 4; return {expr};"))).unwrap(), expected, "{expr}");
        }
    }
}

#[test]
fn numeric_call_field_retains_arithmetic_and_lexical_shadowing() {
    let prefix = "fnc foo(a: int): int { return a; } define class CallCounter as pub let int call = 50; end pub fnc main():int { let foo = new CallCounter(); ";
    let source = |t: &str| format!("{prefix}{t} }}");
    for (control, variants) in [
        ("(foo.call) - 8", ["foo.call -8", "foo.call - 8", "foo.call -/*gap*/8"]),
        ("(foo.call) - 5 * 2 + 2", ["foo.call -5 * 2 + 2", "foo.call - 5 * 2 + 2", "foo.call -/*gap*/5 * 2 + 2"]),
        ("(foo.call) + 8", ["foo.call +8", "foo.call + 8", "foo.call +/*gap*/8"]),
    ] {
        let expected = compile(&source(&format!("return {control};"))).unwrap();
        for expr in variants {
            assert_eq!(compile(&source(&format!("return {expr};"))).unwrap(), expected, "{expr}");
        }
    }
    assert!(compile(&source("return foo.call 8;")).is_err());
}

#[test]
fn ordinary_numeric_member_in_known_tuple_shape_keeps_outer_comma() {
    let prefix = "define class CallCounter as pub let int call = 50; end fnc pair(): Tuple<int,int> { let counter = new CallCounter(); return ";
    let suffix = "; } pub fnc main(): int { let (a,b) = pair(); return a+b; }";
    let source = |expr: &str| format!("{prefix}{expr}{suffix}");
    let expected = compile(&source("((counter.call) - 8,0)")).unwrap();
    for expr in ["(counter.call -8,0)", "(counter.call - 8,0)", "(counter.call -/*gap*/8,0)"] {
        assert_eq!(compile(&source(expr)).unwrap(), expected, "{expr}");
    }
}

#[test]
fn callable_infix_argument_boundary_is_not_reassociated() {
    let expected = compile(&body("return combine(-5*2+3,2);")).unwrap();
    for expr in ["combine.call -5*2+3,2", "combine.call - 5*2+3,2",
                 "combine.call -/*gap*/5*2+3,2"] {
        assert_eq!(compile(&body(&format!("return {expr};"))).unwrap(), expected, "{expr}");
    }
}

#[test]
fn invalid_bare_line_boundary_preserves_ordinary_member_arithmetic() {
    let prefix = "fnc foo(a: int): int { return a; } define class CallCounter as pub let int call = 50; end pub fnc main():int { let foo = new CallCounter(); ";
    let source = |t: &str| format!("{prefix}{t} }}");
    let expected = compile(&source("return (foo.call) - 8;")).unwrap();
    for expr in ["foo.call -\n8", "foo.call -/*\n*/8"] {
        assert_eq!(compile(&source(&format!("return {expr};"))).unwrap(), expected, "{expr}");
    }
    let bad = "fnc negate(a: int): int { return -a; } pub fnc main():int { return negate.call -\n42; }";
    assert!(compile(bad).is_err());
}

#[test]
fn nested_signed_groups_preserve_resolved_receiver_semantics() {
    let prefix = "fnc negate(a: int): int { return -a; } define class CallCounter as pub let int call = 50; end pub fnc main():int { let first = new CallCounter(); let second = new CallCounter(); ";
    let source = |e: &str| format!("{prefix} return {e}; }}");
    for (direct, candidate) in [
        ("(first.call) - ((second.call) - 42)", "first.call - (second.call - 42)"),
        ("(first.call) - negate(-8)", "first.call - (negate.call - 8)"),
        ("negate(-((first.call) - 8))", "negate.call - (first.call - 8)"),
        ("negate(-negate(-42))", "negate.call - (negate.call - 42)"),
    ] {
        assert_eq!(compile(&source(candidate)).unwrap(), compile(&source(direct)).unwrap(), "{candidate}");
    }
}

#[test]
fn ordinary_numeric_member_implicit_terminator_is_not_a_bare_call() {
    let prefix = "define class CallCounter as pub let int call = 50; end pub fnc main():int { let counter = new CallCounter(); ";
    let source = |s: &str| format!("{prefix}{s} }}");
    let control = compile(&source("return (counter.call) - 8;")).unwrap();
    assert_eq!(compile(&source("return counter.call - 8")).unwrap(), control);
    let callable = "fnc negate(a: int): int { return -a; } pub fnc main():int { return negate.call -42 }";
    assert!(compile(callable).is_err());
}

#[test]
fn catch_binder_cannot_fall_back_to_global_callable() {
    let source = body("try { return 0; } catch (Error combine) { return combine.call(4, 2); }");
    assert!(compile(&source).is_err());
    assert!(compile(&source.replace("Error combine", "Error other")).is_ok());
}
