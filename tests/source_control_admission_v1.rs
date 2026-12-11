//! Regression coverage for the active browser compiler lexer and public emitters.
use atto_compiler::{compile, compile_js, lexer::lex, Pos};

const CONTROLS: &[(char, &str)] = &[
    ('\0', "E_NUL"), ('\u{001b}', "E_SOURCE_CONTROL"), ('\u{007f}', "E_SOURCE_CONTROL"),
    ('\u{0085}', "E_SOURCE_CONTROL"), ('\u{2028}', "E_SOURCE_CONTROL"), ('\u{2029}', "E_SOURCE_CONTROL"),
    ('\u{061c}', "E_SOURCE_BIDI"), ('\u{200e}', "E_SOURCE_BIDI"), ('\u{200f}', "E_SOURCE_BIDI"),
    ('\u{202a}', "E_SOURCE_BIDI"), ('\u{202b}', "E_SOURCE_BIDI"), ('\u{202c}', "E_SOURCE_BIDI"),
    ('\u{202d}', "E_SOURCE_BIDI"), ('\u{202e}', "E_SOURCE_BIDI"), ('\u{2066}', "E_SOURCE_BIDI"),
    ('\u{2067}', "E_SOURCE_BIDI"), ('\u{2068}', "E_SOURCE_BIDI"), ('\u{2069}', "E_SOURCE_BIDI"),
];

fn assert_rejected(source: &str, code: &str, pos: Pos) {
    let error = lex(source).expect_err("raw source control was admitted");
    assert_eq!(error.code, code);
    assert_eq!(error.pos, pos);
    // Public compiler entrypoints must not produce an artifact.
    assert!(compile(source).is_err(), "Wasm compiler accepted raw control");
    assert!(compile_js(source).is_err(), "JS compiler accepted raw control");
}

#[test]
fn raw_controls_rejected_in_all_lexical_contexts() {
    for &(control, code) in CONTROLS {
        for (prefix, suffix) in [
            ("", " pub fnc main(): int { return 42; }"),
            ("/* café 😀 ", " */ pub fnc main(): int { return 42; }"),
            ("// café 😀 ", "\npub fnc main(): int { return 42; }"),
            ("\"", "\""),
        ] {
            let source = format!("{prefix}{control}{suffix}");
            assert_rejected(&source, code, Pos { line: 1, col: prefix.chars().count() as u32 + 1 });
        }
    }
}

#[test]
fn first_raw_control_in_source_order_and_scalar_position() {
    for &(first, code) in CONTROLS {
        for &(second, _) in CONTROLS {
            let prefix = "/* café 😀 */\n// π ";
            let source = format!("{prefix}{first}{second}");
            assert_rejected(&source, code, Pos { line: 2, col: 6 });
        }
    }
}

#[test]
fn ordinary_unicode_comments_remain_admitted() {
    let source = "/* café 😀 */ pub fnc main(): int { return 42; }";
    assert!(lex(source).is_ok());
    assert!(compile(source).is_ok());
    assert!(compile_js(source).is_ok());
}
