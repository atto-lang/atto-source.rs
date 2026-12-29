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
        ("apply","return op(sub,(6+3,5));","sub(6+3,5)"),
        ("apply","return op(sub,(inc(8),5));","sub(inc(8),5)"),
        ("apply","return op(sub,{b:5,a:-9});","sub(-9,5)"),
        ("apply","return op(sub,(9,5));","sub(9,5)"),
        ("apply","return op(sub,{b:5,a:9});","sub(9,5)"),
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
        "const op=Fnc.apply;return op(sub,(op,5));",
        "const op=Fnc.apply;return op(sub,(op(9),5));",
        "const op=Fnc.apply;return op(sub,(9,$));",
        "return Fnc.apply(sub,9,5);",
        "return Fnc.apply((sub,5));",
        "return Fnc.apply(sub,(9,));",
        "return Fnc.apply(sub,{a:9,a:5});",
        "return Fnc.apply(sub,{b:5,c:9});",
        "return Fnc.apply(sub,{a:inc(8),b:5});",
        "return Fnc.apply(sub,($,5));",
        "return Fnc.call(sub,(9,5));",
        "return sub(9,(9,5));",
    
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

#[test]
fn typed_composition_and_slot_order() {
    use atto_compiler::{ast::Type::*, check::callable_ir::CallableSignature as Sig};
    let p = Default::default();
    let sig = |args, result| Sig::scalar(args, result, p).unwrap();
    let f = sig(vec![Str, Float, Int], Bool);
    let open = f.partial(&[None, Some(Float), None], p).unwrap();
    assert_eq!(open, sig(vec![Str, Int], Bool));
    let unary = open.partial(&[Some(Str), None], p).unwrap();
    let render = sig(vec![Bool], Str);
    assert_eq!(unary.and_then(&render, p).unwrap(), sig(vec![Int], Str));
    assert!(render.and_then(&unary, p).is_err());
    assert!(open.and_then(&render, p).is_err());
    assert!(open.partial(&[None, Some(Str)], p).is_err());
    assert!(open.partial(&[None], p).is_err());
    assert!(open.partial(&[None, None], p).is_err());
    assert!(open.partial(&[Some(Str), Some(Int)], p).is_err());
}

const TYPED: &str = r#"
fnc positive(int n): bool { return n > 0; }
fnc score(bool b): int { if b { return 42; } return 0; }
fnc choose(bool b, int n): int { if b { return n; } return 0; }
fnc same_float(float x): float { return x; }
fnc same_string(string x): string { return x; }
fnc check_string(string x): bool { return x == "yes"; }
"#;

#[test]
fn heterogeneous_plans_emit_ordinary_guest_calls() {
    let compile = |body: &str| atto_compiler::compile(
        &format!("{TYPED} pub fnc main(): int {{ {body} }}")).unwrap();
    for (body, expected) in [
        ("const f=positive::and_then score; return f(7);", "score(positive(7))"),
        ("const f=score::compose positive; return f(7);", "score(positive(7))"),
        ("const f=Fnc.partial(choose,true,$); return f(42);", "choose(true,42)"),
        ("const f=choose::partial $,42; return f(true);", "choose(true,42)"),
        ("const f=choose::curry $, $; const g=f(true); return g(42);","choose(true,42)"),
        ("const f=Fnc.compose(score,positive); const g=f::and_then positive; const h=g::and_then score; return h(1);","score(positive(score(positive(1))))"),
        ("const f=same_string::and_then check_string; const g=f::and_then score; return g(\"yes\");","score(check_string(same_string(\"yes\")))"),
        ("const f=same_float::ref; return f::arity!;","1"),
    ] {
        assert_eq!(compile(body),compile(&format!("return {expected};")),"{body}");
    }
}

#[test]
fn invalid_typed_plans_reject_even_when_only_arity_is_observed() {
    for body in [
        "const f=positive::and_then positive; return f::arity!;",
        "const f=choose::partial 1,$; return f::arity!;",
        "const f=choose::curry!; const g=f(1); return g::arity!;",
        "const f=same_float::and_then check_string; return f::arity!;",
        "const f=choose::partial $,42; return f(1);",
    ] {
        assert!(atto_compiler::compile(&format!("{TYPED} pub fnc main(): int {{ {body} }}")).is_err(),"{body}");
    }
}
