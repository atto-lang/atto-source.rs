//! Scoped mut!/mut lexical and compiler artifact equivalence.
use atto_compiler::lexer::lex;

#[test]
fn mut_bang_exact_token_alias() {
    for sep in [" ", "\t", "\n", "\r\n", "\x0c", "\x0b"] {
        let plain = lex(&format!("mut{sep}value")).unwrap();
        let bang = lex(&format!("mut!{sep}value")).unwrap();
        assert_eq!(plain.iter().map(|t| &t.tok).collect::<Vec<_>>(),
                   bang.iter().map(|t| &t.tok).collect::<Vec<_>>());
    }
    for invalid in ["mut!value", "mut!! value", "mut!/*comment*/ value", "mut!", "mut!\u{a0}value"] {
        assert_eq!(lex(invalid).unwrap_err().code, "E_BANG_KEYWORD_WHITESPACE", "{invalid:?}");
    }
    use atto_compiler::lexer::Tok;
    assert_eq!(lex("mut ! x").unwrap()[1].tok, Tok::Bang);
    assert_eq!(lex("mut!=x").unwrap()[1].tok, Tok::NotEq);
    assert_eq!(lex("mut!eq x").unwrap()[1].tok, Tok::Bang);
    assert_eq!(lex("\"mut!x\"").unwrap()[0].tok, Tok::Str("mut!x".into()));
}

#[test]
fn mut_bang_compiled_wasm_and_borrow_diagnostic_match() {
    use atto_compiler::compile;
    let plain = include_str!("fixtures/pass/field-loan-nll-copy-after-last-mut-use.atto");
    let bang = plain.replace("borrow! mut ", "borrow! mut! ");
    assert_ne!(plain, bang);
    let baseline = compile(plain).expect("existing mutable-loan positive control");
    assert_eq!(&baseline[..8], b"\0asm\x01\0\0\0");
    assert_eq!(compile(&bang).expect("bang mutable loan"), baseline,
               "the alias adds no Wasm bytes");
    let negative = include_str!("fixtures/fail/157-borrow-mut-owner-read.atto");
    let bang_negative = negative.replace("borrow! mut ", "borrow! mut! ");
    assert_eq!(compile(negative).unwrap_err().code, "E_BORROW");
    assert_eq!(compile(&bang_negative).unwrap_err().code, "E_BORROW");
    for source in [
        "pub fnc main(): int { let mut mut! item = 42; return item; }",
        "pub fnc main(): int { let mut! mut item = 42; return item; }",
        "pub fnc main(): int { return mut!; }",
    ] {
        assert!(compile(source).is_err(), "{source}");
    }
}
