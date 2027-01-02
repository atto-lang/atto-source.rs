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
fn named_argument_spellings_match_the_checked_call() {
    let source = |call: &str| format!(
        "fnc f(int a, int b): int {{ return a*10+b; }} pub fnc main(): int {{ val a=4; val b=2; return f{call} }}"
    );
    for (call, control) in [
        ("(a: 4, b: 2);", "(4,2);"),
        ("(a = 4, b = 2);", "(4,2);"),
        ("(a /* label gap */ = 4, b: 2);", "(4,2);"),
        (" a: 4 b=2\n", "(4,2);"),
        (" 4 :b\n", "(4,b);"),
        (" :b :a\n", "(:b,:a);"),
        ("\n  :a\n  b=2\n", "(a,2);"),
    ] {
        assert_eq!(compile(&source(call)).unwrap(), compile(&source(control)).unwrap(), "{call}");
    }
    for invalid in ["(a = set x <- 4, b: 2);", " :a a=2;", " a: 4:b;", " a=4 b==2;", " :a :missing;"] {
        assert!(compile(&source(invalid)).is_err(), "{invalid}");
    }
}

#[test]
fn direct_calls_accept_labels_without_changing_positional_arguments() {
    let source = |args: &str| format!(
        "fnc f(int a, int b): int {{ return a*10+b; }} pub fnc main(): int {{ return f({args}); }}");
    let positional = compile(&source("4, 2")).unwrap();
    for args in [
        "a: 4, b: 2", "a = 4, b = 2", "a: 4, b = 2",
        "4, b = 2", "4, b: 2", "a /* label gap */ = 4, b: 2",
    ] {
        assert_eq!(compile(&source(args)).unwrap(), positional, "{args}");
    }
    for (args, code) in [
        ("a: 4, other: 2", "E_ARGUMENT_LABEL"),
        ("a: 4, a = 2", "E_DUPLICATE"),
        ("4, a: 2", "E_DUPLICATE"),
        ("b: 2, 4", "E_SYNTAX"),
        ("b: 2", "E_ARITY"),
        ("b: true, a = 4", "E_TYPE"),
    ] {
        assert_eq!(compile(&source(args)).unwrap_err().code, code, "{args}");
    }
    assert!(compile(&source("a = set x <- 4, b: 2")).is_err());
    let mixed = "fnc value(int n, bool ok): int { if ok { return n; } return 0; }
        pub fnc main(): int { return value(ok: true, n = 42); }";
    compile(mixed).unwrap();
}

#[test]
fn named_arguments_check_permissions_and_moves_in_source_order() {
    let inspect = |params: &str, args: &str| format!(
        "define class ValueCell as pub let int value = 21; end
         fnc inspect({params}): int {{ return first.value + second.value; }}
         pub fnc main(): int {{ val x = new ValueCell(); return inspect({args}); }}");
    for (params, args, code) in [
        ("ValueCell first, rebind ValueCell second", "second: take! x, first: x", "E_MOVED"),
        ("rebind ValueCell first, ValueCell second", "second: x, first: take! x", "E_BORROW"),
        ("ValueCell first, rebind ValueCell second", "x, second = take! x", "E_BORROW"),
    ] {
        let source = inspect(params, args);
        assert_eq!(compile(&source).unwrap_err().code, code, "{args}");
        let bare = source.replace(&format!("inspect({args})"), &format!("inspect {}", args.replace(", ", " ")));
        assert_eq!(compile(&bare).unwrap_err().code, code, "{bare}");
    }
    compile(&inspect("ValueCell first, rebind ValueCell second",
        "second: take! x, first: new ValueCell()")).unwrap();
}

#[test]
fn reordered_named_effects_can_borrow_the_same_counter_in_successive_calls() {
    let source = "define class Counter as pub let int value = 0; end
        fnc step(mut Counter counter, int digit): int {
            set counter.value <- counter.value * 10 + digit;
            return counter.value;
        }
        fnc combine(int first, int second): int { return first * 2 + second; }
        pub fnc main(): int {
            val c = new Counter();
            return combine(second: step(borrow! c, 2), first = step(borrow! c, 0));
        }";
    compile(source).unwrap();
}

#[test]
fn equality_and_pair_tokens_are_not_named_argument_separators() {
    use atto_compiler::{lexer, parser::Parser};
    let src = "fnc f(bool a): int { if a then return 42; else return 0; fi } pub fnc main(): int { return f(4 == 4); }";
    // Use the real parser, independently of the callable ABI.
    assert!(Parser::new(lexer::lex(src).unwrap()).parse_program().is_ok());
    let pair = "fnc f(int a): int { return a; } pub fnc main(): int { return f(a:=4); }";
    // `a:=4` is one positional Pair<int>, not the named argument a.
    assert!(Parser::new(lexer::lex(pair).unwrap()).parse_program().is_ok());
    assert_eq!(compile(pair).expect_err("a pair is not an int").code, "E_TYPE");
}
