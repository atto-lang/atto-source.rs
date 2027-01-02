// Actual compiler admission; the runtime guest harness separately executes the emitted Wasm.
use atto_compiler::{compile, lexer, parser::Parser};

#[test]
fn obsolete_lexical_do_select_never_emits_guest_bytes() {
    for source in [
        "pub fnc main(): int { do select { default: -> { return 42; } } return 99; }",
        "pub fnc main(): int { do select first over default: { return 42; } end return 99; }",
        "pub fnc main(): int { let n: int = 40; do select fair { default: { set n <- n + 2; } } return n; }",
        "pub fnc main(): int { do select random over default: { do select { default: { return 42; } } } end return 99; }",
        "pub fnc main(): int { let n: int = 0; loop { do select { default: { set n <- n + 1; if n < 42 then continue; fi break; } } } return n; }",
    ] {
        assert!(compile(source).is_err(), "legacy caller transfer must not emit bytes: {source}");
    }
}

#[test]
fn unsupported_or_malformed_selects_never_emit_guest_bytes() {
    for source in [
        "pub fnc main(): int { do select {} return 0; }",
        "pub fnc main(): int { return select(3) { default: -> { return 42; } }; }",
        "pub fnc main(): int { return select<int>(3) over default: -> { return 42; } end; }",
        "pub fnc main(): int { return await select<int>(3) { default: -> { return 42; } }; }",
        "pub fnc main(): int { return nb select(3) over default: -> { return 42; } end; }",
        "pub fnc main(): int { do select(3) { default: {} } return 0; }",
        "pub fnc main(): int { return try select(0) { default: -> { return 42; } }; }",
        "pub fnc main(): int { do select over end return 0; }",
        "pub fnc main(): int { do select { default: -> -> {} } return 0; }",
        "pub fnc main(): int { do select over default: => {} end return 0; }",
        "pub fnc main(): int { do select { default: {} default: {} } return 0; }",
        "pub fnc main(): int { do select { when readch ch: val v {} } return 0; }",
        "pub fnc main(): int { do select { default: {} when readch ch: val v {} } return 0; }",
        "pub fnc main(): int { do nb select { default: {} } return 0; }",
        "pub fnc main(): int { nb select { default: {} } return 0; }",
        "pub fnc main(): int { select { default: {} } return 0; }",
        "pub fnc main(): int { val x = select { default: { return 42; } }; return x; }",
        "pub fnc main(): int { do select<int> over default: {} end return 0; }",
        "pub fnc main(): int { do select { default: { val hidden = 42; } } return hidden; }",
        "pub fnc main(): int { do select { default: { return true; } } return 0; }",
        "pub fnc main(): int { do select { default: { break; } } return 0; }",
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}

#[test]
fn detached_select_is_rejected_at_parser_not_translated_to_a_block() {
    for source in [
        "pub fnc main(): int { do select over default: { return 42; } end return 99; }",
        "pub fnc main(): int { do select { default: -> { return; } } return 42; }",
        "pub fnc main(): int { do select { default: -> {} } return 42; }",
    ] {
        let error = match Parser::new(lexer::lex(source).unwrap()).parse_program() {
            Ok(_) => panic!("unexpected legacy lexical block: {source}"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("supervised detached"), "{error}");
        assert!(compile(source).is_err());
    }
    let control = compile("pub fnc main(): int { return 42; }").unwrap();
    assert!(control.starts_with(b"\0asm"));
}

#[test]
fn retired_select_spellings_have_specific_migration_diagnostic() {
    for spelling in ["nb select", "nb-select", "do nb select", "do nb-select"] {
        let source = format!("pub fnc main(): int {{ {spelling} {{ default: -> {{}} }} return 42; }}");
        let error = match Parser::new(lexer::lex(&source).unwrap()).parse_program() {
            Ok(_) => panic!("retired spelling admitted: {spelling}"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("retired"), "{error}");
        assert!(compile(&source).is_err());
    }
    for spelling in ["nb select", "nb-select"] {
        let source = format!("pub fnc main(): int {{ val x = {spelling} {{ default: -> 7 }}; return 42; }}");
        let error = match Parser::new(lexer::lex(&source).unwrap()).parse_program() {
            Ok(_) => panic!("retired value spelling admitted: {spelling}"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("retired"), "{error}");
        assert!(compile(&source).is_err());
    }
}

#[test]
fn mixed_counted_portable_sources_fail_closed_until_guest_lowering() {
    for (name, source) in [
        ("counted-mixed-future-alias", include_str!("fixtures/select-source-v2/counted-mixed-future-alias.atto")),
        ("counted-multi-channel-fair", include_str!("fixtures/select-source-v2/counted-multi-channel-fair.atto")),
        ("counted-distinct-alias-projection", include_str!("fixtures/select-source-v2/counted-distinct-alias-projection.atto")),
        ("counted-mixed-zero", include_str!("fixtures/select-source-v2/counted-mixed-zero.atto")),
    ] {
        assert!(compile(source).is_err(), "{name}: unsupported counted source must not emit guest bytes");
    }
    // Scalar control proves compiler availability, not supported select admission.
    let control = compile("pub fnc main(): int { return 42; }").unwrap();
    assert!(control.starts_with(b"\0asm"));
}

#[test]
fn stateful_policy_targets_fail_closed_until_checked_lowering() {
    // These are target spellings. The detached select mode is currently
    // unsupported as a whole; this is not policy-specific rejection evidence.
    for arm in [
        "ready readch ch: int v -> { return v; }",
        "once readch ch: int v -> { return v; }",
        "case readch ch: int v -> { return v; }",
        "ready<rl=100, per=1s, burst=20> readch ch: int v -> { return v; }",
        "ready<MyReadyParams> readch ch: int v -> { return v; }",
        "once<count=3> readch ch: int v -> { return v; }",
        "when<all>(readch a, readch b) -> { return 42; }",
        "ready<rl=2, burst=3> readch ch: int v -> { return v; }",
    ] {
        let source = format!("pub fnc main(): int {{ do select {{ {arm} default: -> {{ return 42; }} }} return 99; }}");
        assert!(compile(&source).is_err(), "unsupported event arm emitted bytes: {arm}");
    }
    // Scalar control proves compiler availability, not supported select admission.
    let control = compile("pub fnc main(): int { return 42; }").unwrap();
    assert!(control.starts_with(b"\0asm"));
}

#[test]
fn only_nb_select_is_retired_nb_channel_operations_remain() {
    for source in [
        "pub susp fnc main(): int { return nb select<int> { default: -> 42 }; }",
        "pub fnc main(): int { nb select { default: -> { return 1; } } return 42; }",
        "pub fnc main(): int { do nb select { default: -> { return 1; } } return 42; }",
    ] {
        assert_eq!(atto_compiler::compile(source).unwrap_err().code, "E_SELECT_RETIRED", "{source}");
    }
    // nb readch / nb writech are kept: still recognized, still fail closed
    // until their non-blocking lowering lands, and never reported as retired.
    for source in [
        "pub fnc main(): void { nb writech foo, \"hi\"; }",
        "pub fnc main(): void { val pending = nb readch foo; }",
    ] {
        let error = atto_compiler::compile(source).unwrap_err();
        assert_eq!(error.code, "E_UNSUPPORTED", "{source}: {error}");
        assert!(!error.message.contains("retired"), "{source}: {error}");
    }
}

#[test]
fn bare_select_reports_unused_future_with_working_await_control() {
    let control = "pub susp fnc main(): int { await select<int> { default: -> 7 }; return 42; }";
    assert!(compile(control).unwrap().starts_with(b"\0asm"));
    for source in [
        "pub susp fnc main(): int { select<int> { default: -> 7 }; return 42; }",
        "pub susp fnc main(): int { select<int> over default: -> 7 end; return 42; }",
        "pub susp fnc main(): int { select<void> { default: -> {} }; return 42; }",
    ] {
        let d = compile(source).unwrap_err().to_string();
        assert!(d.contains("E_SELECT_UNUSED"), "{d}");
    }
}
