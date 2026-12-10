use atto_compiler::{diag::portable_move_spans_v1,sha256::hex_digest};
#[test]
fn exact_original_scalar_move_spans_and_digest() {
    for prefix in ["", "// take! x é 😀\r\n", "/* take! x α */\n"] {
        let source = format!("{prefix}pub fnc main(): int {{\r\n  val x = 42;\r\n  val y = /* take! x */ take! x;\r\n  return x;\r\n}}");
        let spans = portable_move_spans_v1(&source).expect("actual compiler-owned spans");
        let origin = source.rfind("take!").unwrap();
        let access = source.rfind("x;").unwrap();
        assert_eq!(spans.origin, origin..origin+5);
        assert_eq!(spans.access, access..access+1);
        assert_eq!(spans.source_sha256, hex_digest(source.as_bytes()));
    }
}
#[test]
fn unsupported_or_accepted_sources_do_not_get_move_spans() {
    for source in [
        "pub fnc main(): int { val x = 42; val y = take! x; return y; }",
        "pub fnc main(): int { val x = 42; val y = take! x; return missing; }",
        "pub fnc main(): int { val x = 42; val y = take! x; return x+1; }",
        "\u{feff}pub fnc main(): int { val x = 42; val y = take! x; return x; }",
        "// \0 comment\npub fnc main(): int { val x = 42; val y = take! x; return x; }",
        "pub fnc main(): int { return missing; }",
    ] { assert!(portable_move_spans_v1(source).is_none(), "{source}"); }
}
