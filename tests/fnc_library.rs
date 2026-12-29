//! Compare emitted guest code directly, without any JS helper dispatch.
const PRE: &str = "fnc sub(int a,int b):int{return a-b;} fnc inc(int a):int{return a+1;} fnc twice(int a):int{return a*2;} pub fnc main():int{";
fn source(body: &str) -> String {
    format!("{PRE}{body}}}")
}
#[test]
fn library_reference_specializations() {
    for (op, body, expected) in [
        ("partial","const f=op(sub,$,5);return f(9);","sub(9,5)"),
        ("compose","const f=op(inc,twice);return f(5);","inc(twice(5))"),
        ("and_then","const f=op(inc,twice);return f(5);","twice(inc(5))"),
        ("curry","const f=op(sub);const g=f(9);return g(5);","sub(9,5)"),
        ("arity","return op(sub);","2"),
        ("call","return op(sub,9,5);","sub(9,5)"),
    ] {
        let expected=atto_compiler::compile(&source(&format!("return {expected};"))).unwrap();
        for suffix in ["","::ref"] {
            let src=source(&format!("const alias=Fnc.{op}{suffix};const op=alias;{body}"));
            assert_eq!(atto_compiler::compile(&src).unwrap(),expected,"{src}");
        }
        let src=source(&body.replace("op(",&format!("Fnc.{op}(")));
        assert_eq!(atto_compiler::compile(&src).unwrap(),expected,"{src}");
    }
}
#[test]
fn library_slots_require_a_proven_target() {
    for body in [
        "return sub(1,$);",
        "const op=Fnc.call;return op(sub,$,5);",
        "const op=Fnc.arity;return op(sub,5);",
        "const op=Fnc.partial;const f=op(sub,$,$);return f(9);",
        "const Fnc=3;const op=Fnc.arity;return op(sub);",
        "const op=sub::partial::ref;return op(5);",
    ] {
        assert!(atto_compiler::compile(&source(body)).is_err(),"{body}");
    }
}
