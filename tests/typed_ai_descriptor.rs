//! Descriptor generation from parsed Atto programs.

use atto_compiler::lexer;
use atto_compiler::parser::Parser;
use atto_compiler::typed_ai::{descriptor_for_class, AiKind};

fn parse(src: &str) -> atto_compiler::ast::Program {
    let toks = lexer::lex(src).unwrap();
    Parser::new(toks).parse_program().unwrap()
}

const PERSON: &str = "define class Person as\n    int age: 0\n    bool active: true\nend\n";

#[test]
fn generates_descriptor_from_class() {
    let program = parse(PERSON);
    let d = descriptor_for_class(&program, "Person").unwrap();
    assert_eq!(d.class_name, "Person");
    assert_eq!(d.fields.len(), 2);
    assert_eq!(d.fields[0].name, "age");
    assert_eq!(d.fields[0].kind, AiKind::Integer);
    assert_eq!(d.fields[1].name, "active");
    assert_eq!(d.fields[1].kind, AiKind::Boolean);
    assert_eq!(d.limits.max_fields, 32);
    assert_eq!(d.limits.max_input, 16_384);
    // Golden vector: same canonical encoding as the schema IR crate.
    assert_eq!(d.digest_hex, "21f5b0805fa2b5ac");
}

#[test]
fn digest_is_stable_and_json_round_trips_shape() {
    let a = descriptor_for_class(&parse(PERSON), "Person").unwrap();
    let b = descriptor_for_class(&parse(PERSON), "Person").unwrap();
    assert_eq!(a.digest_hex, b.digest_hex);
    let json = a.to_canonical_json();
    assert!(json.starts_with("{\"ir\":\"atto-typed-ai-schema-ir/v1\",\"version\":1,\"digest\":\""));
    assert!(json.contains("\"fields\":[{\"name\":\"age\",\"kind\":\"integer\"},{\"name\":\"active\",\"kind\":\"boolean\"}]"));
    assert!(json.ends_with("]}"));
}

#[test]
fn unknown_class_is_a_diagnostic() {
    let program = parse(PERSON);
    let err = descriptor_for_class(&program, "Missing").unwrap_err();
    assert_eq!(err.code, "E_TYPED_AI_UNKNOWN_CLASS");
}

#[test]
fn empty_class_is_rejected() {
    let program = parse("define class Empty as\nend\n");
    let err = descriptor_for_class(&program, "Empty").unwrap_err();
    assert_eq!(err.code, "E_TYPED_AI_EMPTY");
}

#[test]
fn non_scalar_field_is_rejected() {
    // A named (class) field type cannot be described.
    let program = parse("define class Inner as\n    int x: 0\nend\ndefine class Outer as\n    Inner inner: new Inner()\nend\n");
    let err = descriptor_for_class(&program, "Outer").unwrap_err();
    assert_eq!(err.code, "E_TYPED_AI_UNSUPPORTED_TYPE");
}

#[test]
fn bad_and_duplicate_names_are_rejected() {
    let program = parse("define class Bad as\n    int Age: 0\nend\n");
    assert_eq!(descriptor_for_class(&program, "Bad").unwrap_err().code, "E_TYPED_AI_BAD_NAME");
    let program = parse("define class Dup as\n    int age: 0\n    bool age: true\nend\n");
    assert_eq!(descriptor_for_class(&program, "Dup").unwrap_err().code, "E_TYPED_AI_DUPLICATE_NAME");
}

#[test]
fn string_field_is_rejected_by_generation() {
    // The parser accepts string fields; the descriptor has no string kind.
    for ty in ["string", "String"] {
        let program = parse(&format!("define class Named as\n    {ty} name: \"x\"\nend\n"));
        let err = descriptor_for_class(&program, "Named").unwrap_err();
        assert_eq!(err.code, "E_TYPED_AI_UNSUPPORTED_TYPE");
    }
}
