use atto_compiler::compile;

#[test]
fn negative_aliases_preserve_scalar_guest_abi() {
    let plain = compile("pub fnc main(): int { return 42; }").unwrap();
    for marker in ["nos", "nosusp"] {
        let source = format!("pub {marker} fnc main(): int {{ return 42; }}");
        assert_eq!(compile(&source).unwrap(), plain, "{marker}");
    }
}

#[test]
fn negative_aliases_do_not_admit_await() {
    for marker in ["nos", "nosusp"] {
        for expression in ["await 42", "42 |> await"] {
            let source = format!("pub {marker} fnc main(): int {{ return {expression}; }}");
            let err = compile(&source).expect_err("explicit negative color is not susp");
            assert_eq!(err.code, "E_SUSPEND", "{source}: {err}");
        }
        let source = format!("pub {marker} fnc main(): int {{ if false {{ return await 42; }} return 42; }}");
        assert_eq!(compile(&source).unwrap_err().code, "E_SUSPEND");
    }
}

#[test]
fn all_mixed_or_duplicate_colors_reject() {
    for a in ["nos", "nosusp", "susp", "suspends", "⧖", "∂"] {
        for b in ["nos", "nosusp", "susp", "suspends", "⧖", "∂"] {
            if !matches!(a, "nos" | "nosusp") && !matches!(b, "nos" | "nosusp") { continue; }
            let source = format!("pub {a} {b} fnc main(): int {{ return 42; }}");
            assert_eq!(compile(&source).unwrap_err().code, "E_DUPLICATE_EFFECT", "{source}");
        }
    }
}

#[test]
fn negative_markers_are_not_global_reserved_identifiers() {
    let source = "pub fnc main(): int { val int nos = 20; val int nosusp = 22; return nos + nosusp; }";
    compile(source).expect("existing identifiers must remain valid");
}

#[test]
fn positive_duplicate_colors_reject_before_body_lowering() {
    for a in ["susp", "suspends", "⧖", "∂"] {
        for b in ["susp", "suspends", "⧖", "∂"] {
            let source = format!("pub {a} {b} fnc main(): int {{ return 42; }}");
            assert_eq!(compile(&source).unwrap_err().code, "E_DUPLICATE_EFFECT", "{source}");
        }
    }
}
