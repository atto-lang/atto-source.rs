//! Target-only schema declarations cannot be erased by dead-code or scalar
//! lowering. Positive schema execution will require a checked storage ABI.
//! Both production browser outputs must fail closed in the meantime.
use atto_compiler::{compile, compile_js};

const TARGETS: &[&str] = &[
    r#"define class Person<infer T> extends Map<string, T> as
    key "foo-five": int = 5;
    key "bar-yes": bool = true;
    key ...: string;
end"#,
    r#"type Person extends Map<string, infer T> = {
    "foo-five" => int,
    "bar-yes" => bool,
    ... => string,
};"#,
    r#"define class Person extends Map<string, Any> as
    key foo: int = 5;
end"#,
];

#[test]
fn unused_schema_declarations_cannot_be_erased_into_scalar_guests() {
    for declaration in TARGETS {
        let source = format!("{declaration}\npub fnc main(): int {{ return 42; }}");
        assert!(compile(&source).is_err(), "unsupported schema emitted Wasm");
        assert!(compile_js(&source).is_err(), "unsupported schema emitted JS");
    }
}

#[test]
fn scalar_key_identifier_is_not_reserved_globally() {
    let source = "pub fnc main(): int { let int key = 42; return key; }";
    let wasm = compile(source).expect("ordinary scalar key identifier");
    assert_eq!(&wasm[..8], b"\0asm\x01\0\0\0");
    assert!(!compile_js(source).expect("ordinary JS scalar").is_empty());
}
