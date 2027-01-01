//! Real compiler contracts for the corrected exact website boolean preview.
use atto_compiler::{compile, lexer::{lex, Tok}};
fn valid(src: &str) {
    let bytes = compile(src).unwrap_or_else(|e| panic!("expected valid Wasm: {e}"));
    assert!(bytes.starts_with(b"\0asm\x01\0\0\0"));
    assert_eq!(bytes, compile(src).unwrap());
}
fn invalid(src: &str) {
    let d = compile(src).expect_err("invalid boolean source must emit no Wasm");
    assert!(d.code.starts_with("E_"), "{d}");
    assert!(d.pos.line > 0 && d.pos.col > 0, "{d}");
}
#[test]
fn corrected_exact_website_boolean_source_compiles_guest_deterministically() {
    valid(include_str!("playground_previews/boolean-operators.atto"));
}
#[test]
fn infix_short_circuit_uses_typed_ternary_and_does_not_break_lambda_pipes() {
    valid(r#"
        pub fnc main(): int {
            val a = true; val b = false;
            val ok = a && b || a;
            stdio.println(ok);
            return 42;
        }
    "#);
    let tokens = lex("|| -> 42").unwrap();
    assert_eq!(tokens[0].tok, Tok::Pipe);
    assert_eq!(tokens[1].tok, Tok::Pipe);
    valid("pub fnc main(): int { val f = || -> 42; return f(); }");
}
#[test]
fn invalid_operator_types_remain_rejected_and_bool_xor_is_admitted() {
    invalid("pub fnc main(): int { stdio.println(1 && true); return 0; }");
    invalid("pub fnc main(): int { stdio.println(true || 7); return 0; }");
    invalid("pub fnc main(): int { stdio.println(true ^^ 0); return 0; }");
    valid("pub fnc main(): int { stdio.println(true ^^ false); stdio.println(true xor false); return 0; }");
    invalid("pub fnc main(): int { stdio.println(And(true)); return 0; }");
    invalid("pub fnc main(): int { stdio.println(And(true, 7)); return 0; }");
    for name in ["And", "Or", "Xor"] {
        for args in ["", "true", "false, 7", "true, 7", "[true, 7]", "[true], [false]", "[[true]]"] {
            invalid(&format!("pub fnc main(): int {{ stdio.println({name}({args})); return 0; }}"));
        }
        valid(&format!("pub fnc main(): int {{ stdio.println({name}([])); stdio.println({name}([true])); stdio.println({name}([false])); return 0; }}"));
    }
}
#[test]
fn literal_bool_packs_and_bool_arrays_are_checked() {
    valid("pub fnc main(): int { stdio.println(And([true, true, false])); return 0; }");
    valid("pub fnc main(): int { val list = [true,false]; return list.size; }");
    invalid("pub fnc main(): int { val list = [true,1]; return 0; }");
    valid(r#"
        fnc effect(): bool { return true; }
        pub fnc main(): int { stdio.println(And([effect(), false])); return 0; }
    "#);
    invalid("pub fnc main(): int { stdio.println(And([false, 1 + 2])); return 0; }");
    invalid("pub fnc main(): int { stdio.println(Or([true, [false]])); return 0; }");
    invalid("pub fnc main(): int { stdio.println(Xor([true, 7])); return 0; }");
}

#[test]
fn split_infix_boolean_operators_fail_before_wasm_emission() {
    for (op, word) in [("&", "AND"), ("|", "OR")] {
        for gap in [" ", "\t", "\n", " // split operator\n "] {
            let source = format!(
                "pub fnc main(): int {{ val a = true; val b = false; val ok = a {op}{gap}{op} b; stdio.println(ok); return 42; }}"
            );
            let err = compile(&source).expect_err("split infix operator must emit no Wasm");
            assert_eq!(err.code, "E_UNSUPPORTED", "{source}: {err}");
            assert!(err.to_string().contains(&format!("logical {word} requires adjacent")),
                "{source}: {err}");
        }
    }
}

#[test]
fn contiguous_infix_keeps_bitwise_lambda_and_match_delimiter_roles() {
    for source in [
        "pub fnc main(): int { val f = || -> 42; if true && (false || true) then return f(); fi return 0; }",
        "pub fnc main(): int { return (12 & 10) + (12 | 10) + (12 ^^ 10); }",
        "pub fnc main(): int { return match |true || false| over on true -> 42, on false -> 0 end; }",
        "pub fnc main(): int { return match |(2 | 4)| over on 6 -> 42, on _ -> 0 end; }",
    ] {
        valid(source);
    }
}
