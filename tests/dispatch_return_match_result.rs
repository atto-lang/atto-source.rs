use atto_compiler::compile;

#[test]
fn return_match_rejects_void_fallthrough_and_cross_region_loop_transfers() {
    for arm in ["{}", "{ return; }", "{ val seen = 0; }",
                "{ break; return 7; }", "{ continue; return 7; }"] {
        let source = format!("pub fnc main(): int {{ loop {{ return match 1 over on 1 -> {arm} on _ -> {{ return 8; }} end; }} return 99; }}");
        let error = compile(&source).expect_err("invalid value arm must emit no artifact");
        assert_eq!(error.code, "E_RETURN", "{arm}: {error}");
        assert!(error.message.contains("braced return match arm must produce a value"),
                "{arm}: {error}");
    }
}

#[test]
fn value_arms_and_procedural_fallthrough_remain_admitted() {
    for source in [
        "pub fnc main(): int { return match 1 over on 1 -> { return 7; } on _ -> { return 8; } end; }",
        "pub fnc main(): int { return match 1 over on 1 -> 7, on _ -> 8 end; }",
        "pub fnc main(): int { do match 1 over on 1 -> {} on _ -> { return 7; } end return 42; }",
    ] {
        let wasm = compile(source).unwrap_or_else(|e| panic!("{source}: {e}"));
        assert!(wasm.starts_with(b"\0asm"));
    }
    // #2201 retired the lexical-block `do select` form.
    assert!(compile("pub fnc main(): int { do select { default: -> { return 7; } } return 42; }").is_err());
}

#[test]
fn retired_lexical_do_select_cannot_return_from_caller() {
    let source = "pub fnc main(): int { do select { default: -> { return 7; } } return 42; }";
    let error = compile(source).expect_err("legacy lexical select must not emit an artifact");
    assert_eq!(error.code, "E_UNSUPPORTED");
    assert!(error.message.contains("legacy lexical block retired"), "{error}");
}

#[test]
fn braced_if_preserves_keyword_delimiter_ownership() {
    for source in [
        "pub fnc main(): int { if true { return 42; } else { return 1; } }",
        "pub fnc main(): int { if true do if true { return 42; } else { return 1; } fi return 2; }",
        "pub fnc main(): int { if true { return 42; } else { return 1; } fi }",
    ] {
        assert!(compile(source).is_ok(), "{source}: {:?}", compile(source).err());
    }
    for source in [
        "pub fnc main(): int { if true do return 42; }",
        "pub fnc main(): int { if 1 { return 42; } else { return 1; } }",
        "pub fnc main(): int { if true { return 42; } else { return 1; } fi fi }",
    ] {
        assert!(compile(source).is_err(), "unexpected acceptance: {source}");
    }
}
