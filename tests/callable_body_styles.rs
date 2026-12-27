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

#[test]
fn suspension_aliases_preserve_static_effect_and_bytes() {
  let reference = compile("pub suspends fnc main(): int { return 42; }").unwrap();
  for marker in ["susp", "suspends", "⧖", "∂"] {
    let source = format!("pub {marker} fnc main(): int {{ return 42; }}");
    assert_eq!(compile(&source).unwrap(), reference, "{marker}");
    let unmarked = format!("pub {marker} fnc ready(): int {{ return 42; }} pub fnc main(): int {{ return ready(); }}");
    assert!(matches!(compile(&unmarked).unwrap_err().code, "E_SUSPEND" | "E_EFFECT"), "{marker}");
    let duplicate = format!("pub {marker} ⧖ fnc main(): int {{ return 42; }}");
    assert!(compile(&duplicate).is_err(), "{marker}");
  }
  assert!(compile("pub ▽ fnc main(): int { return 42; }").is_err());
  assert!(compile("pub # fnc main(): int { return 42; }").is_err());
}

#[test]
fn brace_conditional_and_legacy_keyword_terminator_boundaries() {
  for src in [
    "pub fnc main(): int { if false { return 41; } return 42; }",
    "pub fnc main(): int { if false { return 41; } fi return 42; }",
    "pub fnc main(): int { if false then return 41; fi return 42; }",
    "pub fnc main(): int { if true then if false { return 41; } fi return 42; }",
    "pub fnc main(): int { if false then if false { return 41; } else return 42; fi return 42; }",
  ] {
    assert!(compile(src).is_ok(), "{src}: {:?}", compile(src).err());
  }
  assert!(compile("pub fnc main(): int { if true then return 42; }").is_err());
  assert!(compile("pub fnc main(): int { if true { return 42; } else { return 41; }").is_err());
}

#[test]
fn every_ordered_suspension_alias_pair_rejects_with_precise_diagnostic() {
  let markers = ["susp", "suspends", "⧖", "∂"];
  for first in markers {
    for second in markers {
      let source = format!("pub {first} {second} fnc main(): int {{ return 42; }}");
      let diagnostic = compile(&source).unwrap_err();
      assert_eq!(diagnostic.code, "E_DUPLICATE_EFFECT", "{source}");
      assert_eq!(diagnostic.pos.line, 1, "{source}");
      assert_eq!(diagnostic.pos.col as usize, 6 + first.chars().count(), "{source}");
    }
  }
}

#[test]
fn nested_braced_if_does_not_steal_outer_keyword_elif() {
  for word in ["elif", "elseif", "else if"] {
    let outer = format!("pub fnc main(): int {{ if false then if true {{ return 0; }} {word} true then return 42; else return 1; fi return 2; }}");
    assert!(compile(&outer).is_ok(), "{outer}: {:?}", compile(&outer).err());
    let inner = format!("pub fnc main(): int {{ if true then if false {{ return 0; }} {word} true {{ return 42; }} fi return 1; }}");
    assert!(compile(&inner).is_ok(), "{inner}: {:?}", compile(&inner).err());
    let missing = format!("pub fnc main(): int {{ if false then if true {{ return 0; }} {word} true then return 42; }}");
    assert!(compile(&missing).is_err(), "{missing}");
  }
}

#[test]
fn both_named_argument_spellings_fail_closed_until_checked_lowering() {
    use atto_compiler::{lexer, parser::Parser};
    for args in [
        "a: 4, b: 2", "a = 4, b = 2", "a: 4, b = 2",
        "4, b = 2", "a /* label gap */ = 4, b: 2",
        "a = set x <- 4, b: 2",
    ] {
        let source = format!("fnc f(int a, int b): int {{ return a*10+b; }} pub fnc main(): int {{ return f({args}); }}");
        let error = Parser::new(lexer::lex(&source).unwrap()).parse_program().err()
            .expect("named calls must not lower as positional calls");
        assert_eq!(error.code, "E_UNSUPPORTED", "{args}: {error}");
        assert!(error.to_string().contains("named arguments"), "{args}: {error}");
        assert!(compile(&source).is_err(), "compiler accepted {args}");
    }
}

#[test]
fn equality_and_pair_tokens_are_not_named_argument_separators() {
    use atto_compiler::{lexer, parser::Parser};
    let src = "fnc f(bool a): int { if a then return 42; else return 0; fi } pub fnc main(): int { return f(4 == 4); }";
    // Use the real parser, independently of the callable ABI.
    assert!(Parser::new(lexer::lex(src).unwrap()).parse_program().is_ok());
    let pair = "fnc f(int a): int { return a; } pub fnc main(): int { return f(a:=4); }";
    let error = Parser::new(lexer::lex(pair).unwrap()).parse_program().err().expect("unsupported Pair");
    assert_eq!(error.code, "E_UNSUPPORTED");
    assert!(error.to_string().contains("Pair expressions"));
    assert!(compile(pair).is_err());
}
