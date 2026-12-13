//! Finite qualification of first-forbidden-control ordering in the real lexer.
//! The contract is independent of byte width and comment/string preprocessing.
//!
//! Prefix induction: initially the scanned prefix is empty and admissible.
//! Each permitted scalar extends that prefix and advances its source position;
//! a forbidden scalar terminates immediately. Therefore any reported forbidden
//! scalar is the earliest one, provided the classifier and position update
//! agree with the contract. The finite tests below check every ordered pair
//! of forbidden scalars in four different prefix/position contexts; this is
//! not a machine-checked proof of the entire compiler.
use atto_compiler::{compile, lexer::lex};

const FORBIDDEN: [(char, &str); 18] = [
    ('\0', "E_NUL"),
    ('\u{001b}', "E_SOURCE_CONTROL"),
    ('\u{007f}', "E_SOURCE_CONTROL"),
    ('\u{0085}', "E_SOURCE_CONTROL"),
    ('\u{2028}', "E_SOURCE_CONTROL"),
    ('\u{2029}', "E_SOURCE_CONTROL"),
    ('\u{061c}', "E_SOURCE_BIDI"),
    ('\u{200e}', "E_SOURCE_BIDI"),
    ('\u{200f}', "E_SOURCE_BIDI"),
    ('\u{202a}', "E_SOURCE_BIDI"),
    ('\u{202b}', "E_SOURCE_BIDI"),
    ('\u{202c}', "E_SOURCE_BIDI"),
    ('\u{202d}', "E_SOURCE_BIDI"),
    ('\u{202e}', "E_SOURCE_BIDI"),
    ('\u{2066}', "E_SOURCE_BIDI"),
    ('\u{2067}', "E_SOURCE_BIDI"),
    ('\u{2068}', "E_SOURCE_BIDI"),
    ('\u{2069}', "E_SOURCE_BIDI"),
];

// Positions are explicit expected scalar coordinates rather than a copy of
// the production lexer's position arithmetic.
const PREFIXES: [(&str, u32, u32); 4] = [
    ("", 1, 1),
    ("/* é😀 ", 1, 7),
    ("// é😀\r\n/* ", 2, 4),
    ("\"é😀", 1, 4),
];

#[test]
fn all_ordered_control_pairs_preserve_first_diagnostic_and_deny_emission() {
    let mut cases = 0;
    for (prefix, line, col) in PREFIXES {
        for (first, expected_code) in FORBIDDEN {
            for (second, _) in FORBIDDEN {
                let source = format!("{prefix}{first}a{second}");
                let error = lex(&source).expect_err("forbidden source was admitted");
                assert_eq!(error.code, expected_code, "{source:?}");
                assert_eq!((error.pos.line, error.pos.col), (line, col), "{source:?}");
                assert!(!error.message.contains(first), "raw control leaked in diagnostic");
                assert!(compile(&source).is_err(), "invalid source emitted guest");
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 1296);
}

#[test]
fn valid_unicode_prefixes_do_not_break_guest_emission() {
    for source in [
        "/* é😀 */ pub fnc main(): int { return 42; }",
        "// é😀\r\npub fnc main(): int { return 42; }",
    ] {
        let guest = compile(source).expect("valid Unicode comment rejected");
        assert!(guest.starts_with(b"\0asm\x01\0\0\0"));
    }
}
