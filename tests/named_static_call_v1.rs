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
    let nominal = "define class Calculator as int bias: 1; end pub mtd (self: Calculator) call(int n) -> int :: self.bias+n end pub fnc main():int { val c = new Calculator(); return c.call(41); }";
    assert!(compile(nominal).is_ok());
    assert!(compile(&nominal.replace("c.call(41)", "c.call 41")).is_err());
}

#[test]
fn ordinary_numeric_member_arithmetic_unchanged() {
    let prefix = "fnc foo(a: int): int { return a; } define class CallCounter as pub let int call = 50; end pub fnc main():int { let foo = new CallCounter(); ";
    let source = |e: &str| format!("{prefix} return {e}; }}");
    let expected = compile(&source("(foo.call) - 8")).unwrap();
    for e in ["foo.call -8", "foo.call - 8", "foo.call -/*gap*/8"] {
        assert_eq!(compile(&source(e)).unwrap(), expected, "{e}");
    }
}
