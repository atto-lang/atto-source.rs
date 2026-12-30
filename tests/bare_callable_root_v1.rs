//! Bounded bare call syntax on statically lowered local scalar callables.
use atto_compiler::compile;
const PREFIX: &str = "pub fnc main():int { val f: fnc(int,int)->int = |a,b| : int -> a*10+b; ";
fn body(text: &str) -> String { format!("{PREFIX}{text} }}") }
#[test]
fn equivalent_bare_and_delimited_bytes() {
    let expected = compile(&body("return f(4,2);")).unwrap();
    for text in ["return f.call 4, 2;", "return f.call /*gap*/ 4, 2;",
                 "return (f.call 4, 2);", "return f.call\n4,2;",
                 "return f.call 4,\n2;"] {
        assert_eq!(compile(&body(text)).unwrap(), expected, "{text}");
    }
    let expected = compile(&body("return f(4,1+1);")).unwrap();
    assert_eq!(compile(&body("return f.call 4, 1+1;")).unwrap(), expected);
    let expected = compile(&body("return f(4,1)+1;")).unwrap();
    assert_eq!(compile(&body("return (f.call 4,1)+1;")).unwrap(), expected);
    let expected = compile(&body("val n = f(4,2); return n;")).unwrap();
    assert_eq!(compile(&body("val n = f.call 4,2; return n;")).unwrap(), expected);
}
#[test]
fn explicit_boundaries_and_checked_nominal_dispatch() {
    for text in ["return f.call 4,2 |> f;", "return f(f.call 4,2,0);",
                 "return f.call 4;", "return f.call 4, true;",
                 "return f.call 4,2,0;", "return f.call 4,2",
                 "return f.call 4,2\nreturn 0;"] {
        assert!(compile(&body(text)).is_err(), "{text}");
    }
    let nominal = "define class Calculator as int bias: 1; end pub mtd (self: Calculator) call(int n) -> int :: self.bias+n end pub fnc main():int { val c = new Calculator(); return c.call(41); }";
    // A declared method named call follows ordinary receiver resolution.
    let direct = compile(nominal).unwrap();
    assert_eq!(compile(&nominal.replace("c.call(41)", "c.call 41")).unwrap(), direct);
    for invalid in ["c.call true", "c.call 41,1", "c.call 41,"] {
        assert!(compile(&nominal.replace("c.call(41)", invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn direct_literal_led_root_matches_conventional_call() {
    let src = |body: &str| format!(
        "fnc add(int a, int b) -> int {{ return a+b; }} pub fnc main() -> int {{ {body} }}");
    let expected = compile(&src("return add(40,2);")).unwrap();
    for body in ["return add 40,2;", "return add\n40,\n2;", "return (add 40,2);"] {
        assert_eq!(compile(&src(body)).unwrap(), expected, "{body}");
    }
    let expected = compile(&src("const n = add(40,2); return n;")).unwrap();
    assert_eq!(compile(&src("const n = add 40,2; return n;")).unwrap(), expected);
    for body in ["return add 40,2", "return add 40,2\nreturn 0;",
                 "return add 40,,2;", "return add 40,2,3;"] {
        assert!(compile(&src(body)).is_err(), "{body}");
    }
}

#[test]
fn signed_first_literal_preserves_grouping_and_wasm() {
    for (direct, bare) in [
        ("f(-5,4)", "f.call -5,4"),
        ("f(-5,4)", "f.call - 5,4"),
        ("f(-5,4)", "f.call -/*gap*/5,4"),
        ("f(+4,2)", "f.call + 4,2"),
        ("f(+4,2)", "f.call +4,2"),
        ("f(-9223372036854775808,0)", "f.call -9223372036854775808,0"),
        ("f(4,-2)", "f.call 4,-2"),
    ] {
        let expected = compile(&body(&format!("return {direct};"))).unwrap();
        for expression in [bare.to_owned(), format!("({bare})")] {
            assert_eq!(compile(&body(&format!("return {expression};"))).unwrap(), expected);
        }
    }
    for expression in ["f.call +\n5,4", "f.call --5,4", "f.call ++5,4"] {
        assert!(compile(&body(&format!("return {expression};"))).is_err(), "{expression}");
    }
}
