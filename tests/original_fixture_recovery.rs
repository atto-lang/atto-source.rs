//! Independent qualification of the two first failures reproduced on
//! 417cbbc6 and c62969d. Never changes the corpus or its expected diagnostics.
const NOMINAL: &str = include_str!("fixtures/fail/1000-class-type-as-generic-value.atto");
const SCOPED: &str = include_str!("fixtures/pass/205-play-scoped-span.atto");

#[test]
fn original_nominal_generic_value_is_rejected_with_the_expected_code() {
    let expected = NOMINAL.lines().find_map(|line| line.strip_prefix("// expect-error: "))
        .expect("original fixture diagnostic");
    assert_eq!(expected, "E_TYPE_NOT_VALUE");
    let err = atto_compiler::compile(NOMINAL).expect_err("bare class name is not a value");
    assert_eq!(err.code, expected, "{err}");
    assert_eq!(err.pos.line, 7, "diagnostic must point to the original call");
}

#[test]
fn original_scoped_import_fixture_compiles_deterministically() {
    let first = atto_compiler::compile(SCOPED).expect("original scoped resource source");
    assert!(first.starts_with(b"\0asm\x01\0\0\0"));
    let second = atto_compiler::compile(SCOPED).expect("repeat original source");
    assert_eq!(first, second, "nondeterministic output");
    // This is compile-only. Runtime lifecycle and stdout require execution.
}
