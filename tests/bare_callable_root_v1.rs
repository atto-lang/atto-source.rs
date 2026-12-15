//! Bounded bare call syntax on statically lowered local scalar callables.
use atto_compiler::compile;
const PREFIX: &str = "pub fnc main():int { val f: fnc(int,int)->int = |a,b| : int -> a*10+b; ";
fn body(text: &str) -> String { format!("{PREFIX}{text} }}") }
#[test]
fn equivalent_bare_and_delimited_bytes() {
    let expected = compile(&body("return f(4,2);")).unwrap();
    for text in ["return f.call 4, 2;", "return f.call /*gap*/ 4, 2;",
                 "return (f.call 4, 2);"] {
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
fn explicit_boundaries_and_no_nominal_dispatch() {
    for text in ["return f.call\n4,2;", "return f.call -4,2;",
                 "return f.call 4,2 |> f;", "return f(f.call 4,2,0);",
                 "return f.call 4;", "return f.call 4, true;",
                 "return f.call 4,\n2;", "return f.call 4,2,0;"] {
        assert!(compile(&body(text)).is_err(), "{text}");
    }
    let nominal = "define class Calculator as int bias: 1; end pub mtd (self: Calculator) call(int n) -> int :: self.bias+n end pub fnc main():int { val c = new Calculator(); return c.call(41); }";
    assert!(compile(nominal).is_ok());
    assert!(compile(&nominal.replace("c.call(41)", "c.call 41")).is_err());
}
