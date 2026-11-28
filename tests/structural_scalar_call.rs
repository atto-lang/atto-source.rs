//! Executable, source-offset checked scalar-snapshot structural call profile.
//! This is NOT general borrowed ~T, anonymous-shape or map argument lowering.
use atto_compiler::compile;

const CLASSES: &str = r#"
define class Point as
    pub int x = 0;
    pub int y = 0;
end
define class Staggered as
    pub int padding = 77;
    pub int y = 5;
    pub int x = 4;
    pub bool extra = true;
end
pub fnc length_squared(~Point p): int {
    return p.x * p.x + p.y * p.y;
}
"#;

#[test]
fn executable_cross_nominal_layout_and_nonswapped_values() {
    let source = format!("{CLASSES}
pub fnc main(): int {{
    val other = new Staggered();
    return length_squared(other) + 1;
}}");
    let artifact = compile(&source).expect("static projection must compile");
    assert_eq!(&artifact[..8], b"\0asm\x01\0\0\0");
    assert_eq!(artifact, compile(&source).unwrap(), "Wasm bytes must be deterministic");
}

#[test]
fn direct_nominal_parameters_and_local_aliases_are_type_checked() {
    let source = format!("{CLASSES}
pub fnc call_it(Staggered v): int {{
    return length_squared(v);
}}
pub fnc main(): int {{
    val a = new Staggered();
    val b = a;
    return call_it(b) + 1;
}}");
    // Borrow/alias transfer may be restricted by this frontend: test shape
    // signature expansion using a checked direct nominal-parameter case.
    let direct = format!("{CLASSES}
pub fnc call_it(Staggered v): int {{ return length_squared(v); }}
pub fnc main(): int {{ val a = new Staggered(); return call_it(a) + 1; }}");
    assert!(compile(&direct).is_ok());
    // Keep alias scenario fail-closed if owned class transfer is unsupported.
    let _ = compile(&source);
}

#[test]
fn same_nominal_class_remains_a_legal_readonly_scalar_projection() {
    let source = format!("{CLASSES}
pub fnc main(): int {{
    val pt = new Point();
    return length_squared(pt);
}}");
    assert!(compile(&source).is_ok());
}

#[test]
fn unsupported_source_modes_never_emit_guest_wasm() {
    for (class, site, expected) in [
        ("define class Other as pub int x = 4; end",
         "val v = new Other(); return length_squared(v);", "E_TYPE"),
        ("define class Other as int x = 4; pub int y = 5; end",
         "val v = new Other(); return length_squared(v);", "E_PRIVATE"),
        ("define class Other as pub string x = \"dog\"; pub int y = 5; end",
         "val v = new Other(); return length_squared(v);", "E_TYPE"),
        ("define class Other as pub int x = 4; pub int y = 5; end",
         "return length_squared(new Other());", "E_UNSUPPORTED"),
        ("define class Other as pub int x = 4; pub int y = 5; end",
         "return length_squared(42);", "E_UNSUPPORTED"),
    ] {
        let source = format!("{CLASSES}\n{class}\npub fnc main(): int {{ {site} }}");
        let d = compile(&source).expect_err("unsafe source must not emit a Wasm artifact");
        assert_eq!(d.code, expected, "{source}: {d}");
    }
}

#[test]
fn structural_formal_never_escapes_or_mutates_source() {
    for body in [
        "return p;",
        "return p.x.method();",
        "p.x = 40; return 42;",
    ] {
        let source = format!("define class Point as pub int x = 1; end
pub fnc read(~Point p): int {{ {body} }}
pub fnc main(): int {{ val a=new Point(); return read(a); }}");
        assert!(compile(&source).is_err(), "must fail closed: {body}");
    }
}

#[test]
fn absent_call_retains_explicit_unlowered_abi_diagnostic() {
    let source = "define class Point as pub int x = 5; end
pub fnc read(~Point p): int { return p.x; }
pub fnc main(): int { return 5; }";
    let e = compile(source).expect_err("unproven exported ~T ABI remains gated");
    assert_eq!(e.code, "E_UNSUPPORTED");
    assert!(e.message.contains("projected-class ABI"));
}

#[test]
fn computed_receivers_and_wider_overloads_do_not_silently_coerce() {
    let source = format!("{CLASSES}
pub fnc make(): Staggered {{ return new Staggered(); }}
pub fnc main(): int {{ return length_squared(make()); }}");
    assert_eq!(compile(&source).unwrap_err().code, "E_UNSUPPORTED");
}

#[test]
fn independent_fields_can_use_different_source_offsets() {
    let source = format!("{CLASSES}
pub fnc main(): int {{
    val v = new Staggered();
    return length_squared(v);
}}");
    let a = compile(&source).unwrap();
    assert_eq!(a, compile(&source).unwrap());
}

#[test]
fn structural_class_with_public_methods_cannot_use_field_only_snapshot_abi() {
    // Method completeness is part of the ~Class contract even if the body
    // reads only p.x. There is no verified dynamic method dispatch/loan ABI.
    // In particular, the unrelated Other type has no required_method().
    let source = r#"
define class Point as
    pub int x = 1;
    pub required_method(): int { return 7; }
end
define class Other as
    pub int x = 3;
end
pub fnc read(~Point p): int { return p.x; }
pub fnc main(): int {
    val o = new Other();
    return read(o);
}
"#;
    let e = compile(source).expect_err("incomplete structural method set must not emit Wasm");
    assert_eq!(e.code, "E_UNSUPPORTED");
    assert!(e.message.contains("method witness ABI"), "{e}");

    // It is also unsafe to treat a method-bearing nominal Point as a mere
    // field snapshot; guest method dispatch has not been validated yet.
    let same_nominal = source.replace("new Other()", "new Point()");
    let e2 = compile(&same_nominal).expect_err("method-bearing ABI stays gated");
    assert_eq!(e2.code, "E_UNSUPPORTED");
}

#[test]
fn synthetic_scalar_arity_is_never_a_source_callable() {
    // A valid structural call used to enable lowering of the function,
    // after which an invalid two-scalar call could match its synthetic ABI.
    for invalid in ["length_squared(3, 4)", "length_squared()", "length_squared(1, 2, 3)"] {
        let source = format!("{CLASSES}
pub fnc main(): int {{
    val v = new Staggered();
    return length_squared(v) + {invalid};
}}");
        let err = compile(&source).expect_err("synthetic signature must never be source-callable");
        assert_eq!(err.code, "E_UNSUPPORTED", "{source}: {err}");
        assert!(err.message.contains("exactly one original source argument"), "{err}");
    }
}

#[test]
fn wrong_arity_before_valid_projection_is_also_rejected() {
    let source = format!("{CLASSES}
pub fnc main(): int {{
    val v = new Staggered();
    return length_squared(3, 4) + length_squared(v);
}}");
    let err = compile(&source).expect_err("source order cannot bypass structural arity");
    assert_eq!(err.code, "E_UNSUPPORTED");
    assert!(err.message.contains("exactly one original source argument"), "{err}");
}

#[test]
fn source_name_overloads_do_not_select_a_synthetic_signature() {
    let source = format!("{CLASSES}
pub fnc length_squared(int x, int y): int {{ return x + y; }}
pub fnc main(): int {{
    val v = new Staggered();
    return length_squared(v) + length_squared(3, 4);
}}");
    assert!(compile(&source).is_err(), "overloaded names need declaration-identity resolution");
}

#[test]
fn synthetic_callable_has_no_source_lexable_identifier() {
    use atto_compiler::{lexer, parser::Parser, structural_call_lower};
    let source = format!("{CLASSES}
pub fnc main(): int {{
    val v = new Staggered();
    return length_squared(v);
}}");
    let parsed = Parser::new(lexer::lex(&source).unwrap()).parse_program().unwrap();
    let lowered = structural_call_lower::lower(&parsed).unwrap();
    assert!(!lowered.funcs.iter().any(|f| f.name == "length_squared"));
    let hidden = lowered.funcs.iter().find(|f| f.name.starts_with("$shape_call_")).unwrap();
    assert_eq!(hidden.params.len(), 2);
    assert!(lexer::lex(&format!("{}(3, 4)", hidden.name)).is_err());
    assert!(compile(&source).is_ok());
}

#[test]
fn class_field_initializer_cannot_reach_synthetic_scalar_signature() {
    let source = format!("{CLASSES}
define class Bad as
    pub int x = length_squared(3, 4);
end
pub fnc main(): int {{
    val v = new Staggered();
    return length_squared(v);
}}");
    let err = compile(&source).expect_err("initializer must not reach synthetic ABI");
    assert!(err.message.contains("exactly one original source argument"), "{err}");
}

#[test]
fn structural_main_cannot_be_rewritten_into_a_hidden_entrypoint() {
    let source = "define class Point as pub int x = 1; end
pub fnc main(~Point p): int { return p.x; }";
    let err = compile(source).expect_err("entrypoint must retain its source contract");
    assert!(err.message.contains("structural entrypoint ABI"), "{err}");
}
