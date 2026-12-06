use atto_compiler::compile;

#[test]
fn legacy_undelimited_switch_rejects_at_missing_over() {
    let source = include_str!("fixtures/fail/34-match.atto");
    let error = compile(source).expect_err("legacy switch must not emit a guest");
    assert_eq!(error.code, "E_SYNTAX");
    assert_eq!((error.pos.line, error.pos.col), (6, 5));
    assert!(error.message.contains("over"), "{error:?}");
}

#[test]
fn canonical_switch_keeps_braced_and_do_forms_distinct_from_legacy() {
    for source in [
        "pub fnc main(): int { switch 1 over { case 1: return 42; default: return 0; } return 2; }",
        "pub fnc main(): int { do switch 1 over case 1: return 42; default: return 0; end return 2; }",
    ] {
        assert!(compile(source).unwrap_or_else(|e| panic!("{e:?}")).starts_with(b"\0asm"));
    }
    let bad = "pub fnc main(): int { switch 1 over case 1: return 42; default: return 0; end return 2; }";
    assert_eq!(compile(bad).unwrap_err().code, "E_SYNTAX");
}
