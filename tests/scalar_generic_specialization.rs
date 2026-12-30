//! End-to-end browser compiler admission for bounded scalar generics.
//! These cases must run against a real Rust parser, checked IR and Wasm emitter.

use atto_compiler::compile;

#[test]
fn contextual_and_explicit_scalar_generic_calls_compile() {
    for src in [
        "fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate(5) as float; if x eq 8.0 then return 42; fi return 0; }",
        "fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate(5) : int; return x; }",
        "fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x: float = calculate(5); if x eq 8.0 then return 42; fi return 0; }",
        "fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate<float>(5); if x eq 8.0 then return 42; fi return 0; }",
        "fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate<int>(5); return x; }",
        "fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val a = calculate<int>(5); val b = calculate<float>(5); if b eq 8.0 then return a; fi return 0; }",
    ] {
        let bytes = compile(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    }
}

#[test]
fn unsupported_or_conflicting_generic_inference_fails_before_wasm_emission() {
    for (source, expected) in [
        ("fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate(5); return 0; }", "E_INFER"),
        ("fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate<float>(5) : int; return 0; }", "E_TYPE"),
        // The existing nominal Array<T> source preflight rejects before the
        // bounded scalar generic specializer: rejection remains fail-closed.
        ("fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate<Array<int>>(5); return 0; }", "E_UNSUPPORTED"),
        ("fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { return 0; }", "E_UNSUPPORTED"),
        ("fnc calculate<T>(int x): T { return (x + 3) as T; } pub fnc main(): int { val x = calculate<bool>(5); return 0; }", "E_UNSUPPORTED_CAST"),
    ] {
        let error = compile(source).expect_err(source);
        assert_eq!(error.code, expected, "{source}: {error}");
    }
}

#[test]
fn explicit_multiple_scalar_slots_are_independent() {
    for src in [
        "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first<int,bool>(42,true); }",
        "fnc second<T,U>(T a,U b): U { return b; } pub fnc main(): int { val x: int = second<bool,int>(true,42); return x; }",
        "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val x = first<int,bool>(42,true); val y = first<bool,int>(true,1); if y then return x; fi return 0; }",
        "fnc fourth<A,B,C,D>(A a,B b,C c,D d): D { return d; } pub fnc main(): int { return fourth<bool,float,bool,int>(true,1.0,false,42); }",
    ] {
        let bytes = compile(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    }
}

#[test]
fn multiple_slots_fail_closed_on_ambiguity_arity_and_scope() {
    for (src, code) in [
        ("fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val x = 42; return first(x,true); }", "E_INFER"),
        ("fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first<int>(42,true); }", "E_TYPE"),
        ("fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val x: bool = first<int,bool>(42,true); return 0; }", "E_TYPE"),
        ("fnc first<T,T>(T a,T b): T { return a; } pub fnc main(): int { return first<int,int>(42,1); }", "E_DUPLICATE"),
        ("fnc first<T,U>(T a,U b): T { val U = 1; return a; } pub fnc main(): int { return first<int,bool>(42,true); }", "E_GENERIC_SCOPE"),
        ("fnc f<A,B,C,D,E>(A a,B b,C c,D d,E e): A { return a; } pub fnc main(): int { return 0; }", "E_SOURCE_LIMIT"),
    ] {
        let error=compile(src).expect_err(src);
        assert_eq!(error.code,code,"{src}: {error}");
    }
}

#[test]
fn inferred_independent_scalar_slots_compile() {
    for src in [
        "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first(42,true); }",
        "fnc second<T,U>(T a,U b): U { return b; } pub fnc main(): int { val x: int = second(true,42); return x; }",
        "fnc choose<T,U>(T a,T b,U c): T { return a; } pub fnc main(): int { return choose(42,1,true); }",
        "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val x = first(42,true); val y = first(true,1); if y then return x; fi return 0; }",
    ] {
        let bytes = compile(src).unwrap_or_else(|e| panic!("{src}: {e}"));
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
    }
}

#[test]
fn inferred_slots_reject_conflicting_and_incomplete_witnesses() {
    for (src, code) in [
        ("fnc choose<T,U>(T a,T b,U c): T { return a; } pub fnc main(): int { return choose(42,true,false); }", "E_TYPE"),
        ("fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val x: bool = first(42,true); return 0; }", "E_TYPE"),
        ("fnc first<T,U>(T a,int b): T { return a; } pub fnc main(): int { return first(42,1); }", "E_INFER"),
        ("fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first(42); }", "E_TYPE"),
        ("fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first(40+2,true); }", "E_INFER"),
    ] {
        let error=compile(src).expect_err(src);
        assert_eq!(error.code,code,"{src}: {error}");
    }
}

#[test]
fn scalar_defaults_and_named_calls_preserve_slot_identity() {
    let source = "fnc first<A=int,B=A,C=B>(A x,B y,C z) -> A { return x; } pub fnc main(): int { return first<C=bool,A=int>(42,1,true); }";
    let guest = compile(source).unwrap();
    for args in ["int,int,bool", "int,C=bool", "B=int,A=int,C=bool", "C=bool", "A=_,C=_"] {
        let equivalent = source.replace("C=bool,A=int", args);
        assert_eq!(compile(&equivalent).unwrap(), guest, "{args}");
    }
    for args in ["A=int,int,bool", "int,A=int", "a=int", "C=bool,C=bool", "D=int", "A=bool", "B=bool,C=bool", "A=List<_>"] {
        assert!(compile(&source.replace("C=bool,A=int", args)).is_err(), "{args}");
    }
    for declarations in ["A=A,B=int,C=bool", "A=B,B=int,C=bool", "A=Unknown,B=int,C=bool"] {
        assert!(compile(&source.replace("A=int,B=A,C=B", declarations)).is_err(), "{declarations}");
    }
}

#[test]
fn default_is_distinct_from_explicit_inference_hole() {
    let source = "fnc fixed<T=int>(): int { return 42; } pub fnc main(): int { return fixed(); }";
    assert!(compile(source).is_ok());
    assert_eq!(compile(&source.replace("fixed()", "fixed<T=_>()")).unwrap_err().code, "E_INFER");
    let named = "fnc identity<T>(T value) -> T :: return value end pub fnc main(): int { return identity<T=_>(value: 42); }";
    assert!(compile(named).is_ok());
    assert!(compile(&named.replace("value:", "other:")).is_err());
}
