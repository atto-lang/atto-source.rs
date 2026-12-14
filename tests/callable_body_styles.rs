//! End-style callable syntax is parsed by the actual compiler, not a regex stub.
use atto_compiler::compile;

#[test]
fn all_callable_brace_and_end_forms_compile_to_deterministic_wasm() {
    for src in [
        "fnc f(): int { return 5; } pub fnc main(): int { return f(); }",
        "fnc f(): int -> { return 5; } pub fnc main(): int { return f(); }",
        "fnc f() -> int { return 5; } pub fnc main(): int { return f(); }",
        "fnc f() -> int let int x = 3, x + 2 end pub fnc main(): int { return f(); }",
        "fnc f() -> int :: let int x = 3, x + 2 end pub fnc main(): int { return f(); }",
    ] {
        let bytes = compile(src).unwrap_or_else(|d| panic!("{src}: {d}"));
        assert_eq!(&bytes[..8], b"\0asm\x01\0\0\0");
        assert_eq!(bytes, compile(src).unwrap(), "compiler output is deterministic");
    }
}

#[test]
fn end_style_does_not_make_commas_valid_in_brace_blocks() {
    let src = "pub fnc main() -> int { let int x = 3, x + 2 }";
    assert_eq!(compile(src).unwrap_err().code, "E_SEMICOLON");
}

#[test]
fn end_style_rejects_missing_end_and_ambiguous_delimiters() {
    assert_eq!(compile("pub fnc main() -> int :: let int x = 3, x + 2")
        .unwrap_err().code, "E_EOF");
    assert_eq!(compile("pub fnc main() -> int :: { return 5; } end")
        .unwrap_err().code, "E_SYNTAX");
    assert_eq!(compile("pub fnc main() -> int :: let int x = 3, x + 2, end")
        .unwrap_err().code, "E_SYNTAX");
}

#[test]
fn suspension_marker_and_nested_conditional_forwardport() {
    let reference = compile("pub suspends fnc main(): int { return 42; }").unwrap();
    for marker in ["susp", "suspends", "⧖", "∂"] {
        let source = format!("pub {marker} fnc main(): int {{ return 42; }}");
        assert_eq!(compile(&source).unwrap(), reference);
        for second in ["susp", "suspends", "⧖", "∂"] {
            let duplicate = format!("pub {marker} {second} fnc main(): int {{ return 42; }}");
            assert_eq!(compile(&duplicate).unwrap_err().code, "E_DUPLICATE_EFFECT");
        }
    }
    for word in ["elif", "elseif", "else if"] {
        let outer = format!("pub fnc main(): int {{ if false then if true {{ return 0; }} {word} true then return 42; else return 1; fi return 2; }}");
        assert!(compile(&outer).is_ok(), "{outer}: {:?}", compile(&outer).err());
        let inner = format!("pub fnc main(): int {{ if true then if false {{ return 0; }} {word} true {{ return 42; }} fi return 1; }}");
        assert!(compile(&inner).is_ok(), "{inner}: {:?}", compile(&inner).err());
    }
    assert!(compile("pub fnc main(): int { if true then return 42; }").is_err());
}
