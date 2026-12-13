//! UTF-8 lexer for the browser AttoLang subset.
//!
//! Follows spec chapter 16 lexical rules: case-sensitive identifiers that start
//! with a letter or `_`, `//` line comments, nesting `/* */` block comments,
//! decimal integers with `_` separators, `"..."`/`'...'` strings.
//! Floats, imaginary literals, templates and Symbols are recognised so that
//! they can be rejected with a precise diagnostic instead of a generic error.

use crate::diag::{Diagnostic, Pos};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tok {
    Ident(String),
    /// Decimal integer literal. `None` means it exceeds 2^63 (only valid
    /// directly after unary minus as `-9223372036854775808`).
    Int(Option<u64>),
    /// Float literal, stored as `f64::to_bits` so `Tok` stays `Eq`.
    Float(u64),
    /// Duration literal normalized to milliseconds: `100ms`, `2s`.
    Duration(u64),
    Str(String),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Semi,
    Comma,
    Colon,
    ColonColon,
    Arrow,
    /// Exact contiguous return-first callable delimiter `<-`.
    LeftArrow,
    /// U+2022 return-first signature delimiter, never a binding transfer.
    SignatureBullet,
    FatArrow,
    Dot,
    /// Exact contiguous `...` token. Interpretation is restricted to pattern context.
    Ellipsis,
    Assign,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    PlusPlus,
    PlusAssign,
    Minus,
    MinusMinus,
    Star,
    /// Contiguous `yield*` delegation token; whitespace makes it two tokens.
    YieldStar,
    Slash,
    Bang,
    UnicodeNot,
    Question,
    Pipe,
    PipeGt,
    /// Right-associative functional application: f <| value.
    PipeLt,
    Amp,
    Caret,
    Tilde,
    At,
    /// Compiler-generated proof marker. The lexer never emits this token;
    /// only a validated file-export directive can create it.
    CheckedFileExport,
    Eof,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub pos: Pos,
}

pub const MAX_TOKENS: usize = 32_768;
pub const MAX_STRING_BYTES: usize = 4_096;

// Treat CR, LF and CRLF consistently in raw diagnostics and token positions.
// CRLF is a single line ending; a standalone CR is also a line ending.
fn advance_source_position(c: char, previous_cr: &mut bool, line: &mut u32, col: &mut u32) {
    match c {
        '\r' => { *line += 1; *col = 1; }
        '\n' if *previous_cr => {}
        '\n' => { *line += 1; *col = 1; }
        _ => { *col += 1; }
    }
    *previous_cr = c == '\r';
}

pub fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    // Scan raw source before comments or quoted literals can hide controls.
    let (mut raw_line, mut raw_col) = (1u32, 1u32);
    let mut raw_previous_cr = false;
    for c in source.chars() {
        // Report the first prohibited raw scalar before comment/string elision.
        let raw_pos = Pos { line: raw_line, col: raw_col };
        if c == '\0' {
            return Err(Diagnostic::new(raw_pos, "E_NUL", "NUL characters are not allowed in source"));
        }
        if matches!(c, '\u{001b}' | '\u{007f}') {
            return Err(Diagnostic::new(raw_pos, "E_SOURCE_CONTROL", "source contains terminal control"));
        }
        if matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}') {
            return Err(Diagnostic::new(raw_pos, "E_SOURCE_CONTROL", "unsupported Unicode line separator in source"));
        }
        if matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            return Err(Diagnostic::new(Pos { line: raw_line, col: raw_col },
                "E_SOURCE_BIDI", "bidirectional Unicode control in source"));
        }
        advance_source_position(c, &mut raw_previous_cr, &mut raw_line, &mut raw_col);
    }
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let (mut i, mut line, mut col) = (0usize, 1u32, 1u32);
    let mut previous_cr = false;
    macro_rules! bump {
        () => {{
            advance_source_position(chars[i], &mut previous_cr, &mut line, &mut col);
            i += 1;
        }};
    }
    while i < chars.len() {
        let c = chars[i];
        let pos = Pos { line, col };
        if c == '\0' {
            return Err(Diagnostic::new(pos, "E_NUL", "NUL characters are not allowed in source"));
        }
        if matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c') {
            bump!();
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && !matches!(chars[i], '\r' | '\n') {
                bump!();
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            let mut depth = 0usize;
            loop {
                if i >= chars.len() {
                    return Err(Diagnostic::new(pos, "E_COMMENT", "unterminated block comment"));
                }
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    if depth > 64 {
                        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "block comment nesting exceeds 64"));
                    }
                    bump!();
                    bump!();
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    bump!();
                    bump!();
                    if depth == 0 {
                        break;
                    }
                } else {
                    bump!();
                }
            }
            continue;
        }
        if out.len() >= MAX_TOKENS {
            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "too many tokens"));
        }
        if matches!(c, '⧖' | '∂') {
            bump!();
            out.push(Token { tok: Tok::Ident("suspends".to_owned()), pos });
            continue;
        }
        if c.is_alphabetic() || c == '_' || c == '〇' {
            let mut s = String::new();
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '〇') {
                s.push(chars[i]);
                bump!();
            }
            // Transfer aliases have exactly the same source separator rule.
            // Preserve comparison spellings and ordinary longer identifiers.
            if matches!(s.as_str(), "take" | "move") && chars.get(i) == Some(&'!')
                && chars.get(i + 1) != Some(&'=')
                && !(chars.get(i + 1) == Some(&'e') && chars.get(i + 2) == Some(&'q')
                    && chars.get(i + 3).is_none_or(|c| !(c.is_alphanumeric() || *c == '_' || *c == '〇')))
                && !chars.get(i + 1).is_some_and(|c| matches!(*c, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c'))
            {
                return Err(Diagnostic::new(pos, "E_BANG_KEYWORD_WHITESPACE",
                    "whitespace required after the complete transfer keyword bang"));
            }
            // Canonical trap! requires immediate whitespace (spec #244).
            // Keep comparison tokens and the blocked trap!? candidate separate;
            // the parser still rejects canonical Result lowering (spec #468).
            if s == "trap" && chars.get(i) == Some(&'!')
                && chars.get(i + 1) != Some(&'=')
                && chars.get(i + 1) != Some(&'?')
                && !(chars.get(i + 1) == Some(&'e') && chars.get(i + 2) == Some(&'q')
                    && chars.get(i + 3).is_none_or(|c| !(c.is_alphanumeric() || *c == '_' || *c == '〇')))
                && !chars.get(i + 1).is_some_and(|c| matches!(*c, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c'))
            {
                return Err(Diagnostic::new(pos, "E_BANG_KEYWORD_WHITESPACE",
                    "whitespace required after canonical trap!"));
            }
            // Generator delegation is a single contiguous lexical spelling.
            // Do not consume a separated star: `yield *value` is not `yield*`.
            let tok = if s == "yield" && chars.get(i) == Some(&'*') {
                bump!();
                Tok::YieldStar
            } else {
                Tok::Ident(if s == "susp" { "suspends".to_owned() } else { s })
            };
            out.push(Token { tok, pos });
            continue;
        }
        if c.is_ascii_digit() {
            let mut digits = String::new();
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                if chars[i] != '_' {
                    digits.push(chars[i]);
                }
                bump!();
            }
            // Flags/masks in the public bitwise preview use binary literals.
            // Keep exactly the signed i64 range and decimal underscore rules;
            // other radix prefixes remain explicitly unsupported.
            if digits == "0" && i > 0 && chars[i - 1] == '0' &&
                chars.get(i).is_some_and(|c| *c == 'b' || *c == 'B') {
                bump!();
                let mut bits = String::new();
                while i < chars.len() && matches!(chars[i], '0' | '1' | '_') {
                    if chars[i] != '_' { bits.push(chars[i]); }
                    bump!();
                }
                if bits.is_empty() || i < chars.len() &&
                    (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '〇') {
                    return Err(Diagnostic::new(pos, "E_INTEGER_LITERAL",
                        "malformed binary integer literal"));
                }
                let value = u64::from_str_radix(&bits, 2).ok()
                    .filter(|v| *v <= (1_u64 << 63))
                    .ok_or_else(|| Diagnostic::new(pos, "E_INTEGER_RANGE",
                        "integer literal does not fit in a signed 64-bit int"))?;
                out.push(Token {
                    tok: Tok::Int(if value == (1_u64 << 63) { None } else { Some(value) }),
                    pos,
                });
                continue;
            }
            if i < chars.len() && matches!(chars[i], 'x' | 'X' | 'b' | 'B' | 'o' | 'O') && digits == "0" {
                return Err(Diagnostic::new(
                    pos, "E_INTEGER_LITERAL",
                    "only decimal and binary integer literals are supported",
                ));
            }
            // Float literals follow the Java lexer exactly: digits '.' digits,
            // and/or an exponent e/E [+-] digits; '_' separators allowed.
            let mut floating = false;
            if i < chars.len() && chars[i] == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                floating = true;
                digits.push('.');
                bump!();
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                    if chars[i] != '_' {
                        digits.push(chars[i]);
                    }
                    bump!();
                }
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                floating = true;
                digits.push('e');
                bump!();
                if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
                    digits.push(chars[i]);
                    bump!();
                }
                if !(i < chars.len() && chars[i].is_ascii_digit()) {
                    return Err(Diagnostic::new(pos, "E_FLOAT_LITERAL", "malformed exponent"));
                }
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '_') {
                    if chars[i] != '_' {
                        digits.push(chars[i]);
                    }
                    bump!();
                }
            }
            if i < chars.len() && chars[i] == 'i' && !chars.get(i + 1).is_some_and(|d| d.is_alphanumeric() || *d == '_' || *d == '〇') {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED_TYPE",
                    "imaginary literals are not supported by the browser compiler yet",
                ));
            }
            // Duration literal: decimal digits immediately followed by ms or s.
            if !floating && i < chars.len() && (chars[i] == 'm' || chars[i] == 's') {
                let unit_len = if chars[i] == 'm' && chars.get(i + 1) == Some(&'s') { 2 }
                    else if chars[i] == 's' { 1 } else { 0 };
                let after = i + unit_len;
                if unit_len > 0 && !(after < chars.len() && (chars[after].is_alphanumeric() || chars[after] == '_')) {
                    let scale: u64 = if unit_len == 2 { 1 } else { 1000 };
                    let ms = digits.parse::<u64>().ok().and_then(|v| v.checked_mul(scale))
                        .filter(|v| *v <= i64::MAX as u64)
                        .ok_or_else(|| Diagnostic::new(pos, "E_INTEGER_RANGE", "duration literal out of range"))?;
                    for _ in 0..unit_len { bump!(); }
                    out.push(Token { tok: Tok::Duration(ms), pos });
                    continue;
                }
            }
            if i < chars.len() && (chars[i].is_alphabetic() || chars[i] == '_' || chars[i] == '〇') {
                return Err(Diagnostic::new(pos, "E_INTEGER_LITERAL", "malformed integer literal"));
            }
            if floating {
                // Rust and Java both parse decimal text with correct rounding.
                let v: f64 = digits
                    .parse()
                    .map_err(|_| Diagnostic::new(pos, "E_FLOAT_LITERAL", "malformed float literal"))?;
                out.push(Token {
                    tok: Tok::Float(v.to_bits()),
                    pos,
                });
                continue;
            }
            let value = digits.parse::<u64>().ok().filter(|v| *v <= 1u64 << 63);
            if value.is_none() {
                return Err(Diagnostic::new(
                    pos,
                    "E_INTEGER_RANGE",
                    "integer literal does not fit in a signed 64-bit int",
                ));
            }
            let v = value.unwrap();
            out.push(Token {
                tok: Tok::Int(if v == 1u64 << 63 { None } else { Some(v) }),
                pos,
            });
            continue;
        }
        // Match the narrow Java pilot; GT and LBrace remain parser-sensitive.
        if c == '|' && out.last().is_none_or(|token| {
            matches!(&token.tok, Tok::Assign | Tok::LParen | Tok::Comma)
                || matches!(&token.tok, Tok::Ident(word) if word == "return")
        }) {
            let mut quote_at = i;
            while chars.get(quote_at) == Some(&'|') { quote_at += 1; }
            if let Some(&quote) = chars.get(quote_at).filter(|&&q| matches!(q, '\'' | '"' | '`')) {
                let count = quote_at - i;
                if count > 32 {
                    return Err(Diagnostic::new(pos, "E_RAW_FENCE_LIMIT", "raw fence exceeds 32 pipes"));
                }
                let mut at = quote_at + 1;
                let mut value = String::new();
                let mut end = None;
                while at < chars.len() {
                    let ch = chars[at];
                    if ch == quote {
                        let mut next = at + 1;
                        while chars.get(next) == Some(&'|') { next += 1; }
                        if next - at - 1 == count {
                            end = Some(next);
                            break;
                        }
                        if next - at > MAX_STRING_BYTES - value.len() {
                            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "raw string literal is too long"));
                        }
                        value.extend(chars[at..next].iter().copied());
                        at = next;
                    } else {
                        if ch.len_utf8() > MAX_STRING_BYTES - value.len() {
                            return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "raw string literal is too long"));
                        }
                        value.push(ch);
                        at += 1;
                    }
                }
                let end = end.ok_or_else(|| Diagnostic::new(pos, "E_UNTERMINATED_RAW_STRING", "unterminated raw string"))?;
                while i < end { bump!(); }
                out.push(Token { tok: Tok::Str(value), pos });
                continue;
            }
        }
        if c == '"' || c == '\'' {
            let quote = c;
            bump!();
            let mut s = String::new();
            loop {
                if i >= chars.len() || chars[i] == '\n' {
                    return Err(Diagnostic::new(pos, "E_STRING", "unterminated string literal"));
                }
                let ch = chars[i];
                if ch == quote {
                    bump!();
                    break;
                }
                if ch == '\\' {
                    bump!();
                    if i >= chars.len() {
                        return Err(Diagnostic::new(pos, "E_STRING", "unterminated string literal"));
                    }
                    let e = chars[i];
                    match e {
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        '"' => s.push('"'),
                        '\'' => s.push('\''),
                        '\\' => s.push('\\'),
                        'u' if chars.get(i + 1) == Some(&'{') => {
                            bump!();
                            bump!();
                            let mut hex = String::new();
                            while i < chars.len() && chars[i] != '}' && hex.len() <= 6 {
                                hex.push(chars[i]);
                                bump!();
                            }
                            if i >= chars.len() || chars[i] != '}' {
                                return Err(Diagnostic::new(pos, "E_STRING", "malformed \\u{...} escape"));
                            }
                            let cp = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32);
                            match cp {
                                Some(cp) => s.push(cp),
                                None => return Err(Diagnostic::new(pos, "E_STRING", "invalid Unicode scalar in \\u{...} escape")),
                            }
                        }
                        other => s.push(other), // spec 16: unknown escape keeps the character
                    }
                    // Escaped characters, including Unicode scalar escapes,
                    // must obey the same decoded UTF-8 byte budget as plain
                    // characters. Without this check repeated \\u{...} could
                    // bypass MAX_STRING_BYTES and inflate tuple source data.
                    if s.len() > MAX_STRING_BYTES {
                        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT",
                            "string literal is too long"));
                    }
                    bump!();
                    continue;
                }
                s.push(ch);
                bump!();
                if s.len() > MAX_STRING_BYTES {
                    return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "string literal is too long"));
                }
            }
            out.push(Token { tok: Tok::Str(s), pos });
            continue;
        }
        let next = chars.get(i + 1).copied();
        let (tok, len) = match (c, next) {
            ('(', _) => (Tok::LParen, 1),
            (')', _) => (Tok::RParen, 1),
            ('{', _) => (Tok::LBrace, 1),
            ('}', _) => (Tok::RBrace, 1),
            ('[', _) => (Tok::LBracket, 1),
            (']', _) => (Tok::RBracket, 1),
            (';', _) => (Tok::Semi, 1),
            (',', _) => (Tok::Comma, 1),
            (':', Some(':')) => (Tok::ColonColon, 2),
            (':', _) => (Tok::Colon, 1),
            ('-', Some('>')) => (Tok::Arrow, 2),
            ('-', Some('-')) => (Tok::MinusMinus, 2),
            ('-', _) => (Tok::Minus, 1),
            ('+', Some('+')) => (Tok::PlusPlus, 2),
            ('+', Some('=')) => (Tok::PlusAssign, 2),
            ('+', _) => (Tok::Plus, 1),
            ('.', Some('.')) if chars.get(i + 2) == Some(&'.') => (Tok::Ellipsis, 3),
            ('.', _) => (Tok::Dot, 1),
            ('=', Some('=')) => (Tok::EqEq, 2),
            ('=', Some('>')) => (Tok::FatArrow, 2),
            ('=', _) => (Tok::Assign, 1),
            ('!', Some('=')) => (Tok::NotEq, 2),
            ('!', _) => (Tok::Bang, 1),
            ('¬', _) => (Tok::UnicodeNot, 1),
            // Keep the last bracket of '<<<=' / '>>>=' separate from
            // '='. This also protects unspaced triple generic closers
            // (e.g. T<U<V<W>>>=value) from becoming comparison tokens.
            ('<', Some('=')) if i >= 2 && chars[i - 1] == '<' && chars[i - 2] == '<' =>
                (Tok::Lt, 1),
            ('<', Some('-')) => (Tok::LeftArrow, 2),
            ('•', _) => (Tok::SignatureBullet, 1),
            ('<', Some('|')) => (Tok::PipeLt, 2),
            ('<', Some('=')) => (Tok::Le, 2),
            ('<', _) => (Tok::Lt, 1),
            ('>', Some('=')) if i >= 2 && chars[i - 1] == '>' && chars[i - 2] == '>' =>
                (Tok::Gt, 1),
            ('>', Some('=')) => (Tok::Ge, 2),
            ('>', _) => (Tok::Gt, 1),
            ('*', _) => (Tok::Star, 1),
            ('/', _) => (Tok::Slash, 1),
            ('%', _) => {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    "removed arithmetic operator is not part of AttoLang",
                ));
            }
            ('^', _) => (Tok::Caret, 1),
            ('~', _) => (Tok::Tilde, 1),
            ('?', _) => (Tok::Question, 1),
            ('|', Some('>')) => (Tok::PipeGt, 2),
            ('|', _) => (Tok::Pipe, 1),
            ('&', _) => (Tok::Amp, 1),
            ('@', _) => (Tok::At, 1),
            ('`', _) => {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    "template strings are not supported by the browser compiler yet",
                ))
            }
            ('#', _) => {
                return Err(Diagnostic::new(
                    pos,
                    "E_UNSUPPORTED",
                    "Symbols are not supported by the browser compiler yet",
                ))
            }
            _ => return Err(Diagnostic::new(pos, "E_TOKEN", "unexpected character")),
        };
        for _ in 0..len {
            bump!();
        }
        out.push(Token { tok, pos });
    }
    out.push(Token {
        tok: Tok::Eof,
        pos: Pos { line, col },
    });
    Ok(out)
}

#[cfg(test)]
mod suspension_alias_lex_tests {
    use super::*;
    #[test]
    fn exact_aliases_share_the_existing_effect_word() {
        for spelling in ["suspends", "susp", "⧖", "∂"] {
            let source = format!("{spelling} fnc");
            let tokens = lex(&source).expect("valid alias");
            assert_eq!(tokens[0].tok, Tok::Ident("suspends".into()));
            assert_eq!(tokens[1].tok, Tok::Ident("fnc".into()));
            assert_eq!(tokens[0].pos.col, 1);
            assert_eq!(tokens[1].pos.col, spelling.chars().count() as u32 + 2);
        }
        let tokens = lex("suspension susp2 π \"⧖ ∂ susp\" // ⧖ ∂").unwrap();
        for (i, name) in ["suspension", "susp2", "π"].iter().enumerate() {
            assert_eq!(tokens[i].tok, Tok::Ident((*name).into()));
        }
        assert_eq!(tokens[3].tok, Tok::Str("⧖ ∂ susp".into()));
        assert_eq!(tokens[4].tok, Tok::Eof);
    }
}

#[cfg(test)]
mod ownership_arrow_lex_tests {
    use super::*;

    #[test]
    fn bullet_and_contiguous_arrow_are_distinct() {
        let tokens = lex("<- • < - -> <=").unwrap();
        let actual: Vec<_> = tokens.into_iter().map(|t| t.tok).collect();
        assert_eq!(actual, vec![Tok::LeftArrow, Tok::SignatureBullet, Tok::Lt, Tok::Minus, Tok::Arrow, Tok::Le, Tok::Eof]);
    }

    #[test]
    fn strings_and_comments_do_not_produce_arrows() {
        let tokens = lex("\"<- •\" // <- •\n42").unwrap();
        assert_eq!(tokens[0].tok, Tok::Str("<- •".into()));
        assert_eq!(tokens.len(), 3);
        assert_eq!(tokens[2].tok, Tok::Eof);
    }
}

#[cfg(test)]
mod line_ending_parity_tests {
    use super::*;

    #[test]
    fn line_comment_and_position_parity() {
        for newline in ["\n", "\r", "\r\n"] {
            let source = format!("// fake /*{newline}  next");
            let tokens = lex(&source).unwrap();
            assert_eq!(tokens[0].tok, Tok::Ident("next".into()), "{source:?}");
            assert_eq!(tokens[0].pos, Pos { line: 2, col: 3 });
            assert_eq!(tokens[1].tok, Tok::Eof);
            let bad = format!("// fake /*{newline}  \0");
            let error = lex(&bad).unwrap_err();
            assert_eq!(error.code, "E_NUL");
            assert_eq!(error.pos, Pos { line: 2, col: 3 });
            let block = format!("/*{newline}*/ next");
            let tokens = lex(&block).unwrap();
            assert_eq!(tokens[0].pos, Pos { line: 2, col: 4 });
        }
        let tokens = lex("a\r\nb\r\rc\n d").unwrap();
        let positions: Vec<_> = tokens[..4].iter().map(|t| t.pos).collect();
        assert_eq!(positions, vec![
            Pos { line: 1, col: 1 }, Pos { line: 2, col: 1 },
            Pos { line: 4, col: 1 }, Pos { line: 5, col: 2 },
        ]);
    }
}

#[cfg(test)]
mod lexical_refinement_tests {
    use super::*;

    // Independent prefix normalization: intentionally does not reuse
    // advance_source_position, its previous-CR flag or its counters.
    fn oracle(prefix: &str) -> Pos {
        let normalized = prefix.replace("\r\n", "\n").replace('\r', "\n");
        Pos {
            line: normalized.chars().filter(|&c| c == '\n').count() as u32 + 1,
            col: normalized.rsplit('\n').next().unwrap().chars().count() as u32 + 1,
        }
    }

    #[test]
    fn production_positions_refine_normalized_prefixes() {
        let alphabet = ['x', ' ', '\r', '\n', 'π', '🚀'];
        let mut cases = 0usize;
        let mut boundaries = 0usize;
        for len in 0..=6u32 {
            for mut code in 0..alphabet.len().pow(len) {
                let mut source = String::new();
                let mut line = 1u32;
                let mut col = 1u32;
                let mut prior = false;
                assert_eq!(Pos { line, col }, oracle(&source));
                boundaries += 1;
                for _ in 0..len {
                    let c = alphabet[code % alphabet.len()];
                    code /= alphabet.len();
                    source.push(c);
                    advance_source_position(c, &mut prior, &mut line, &mut col);
                    assert_eq!(Pos { line, col }, oracle(&source), "{source:?}");
                    boundaries += 1;
                }
                // Raw preflight sees the exact same prefix even inside a comment.
                let input = format!("/*{source}\0");
                let error = lex(&input).unwrap_err();
                assert_eq!(error.code, "E_NUL");
                assert_eq!(error.pos, oracle(&format!("/*{source}")), "{source:?}");
                // Token-path positions use the same transition but a separate loop.
                let prefix = format!("/*{source}*/ ");
                let tokens = lex(&format!("{prefix}next")).unwrap();
                assert_eq!(tokens[0].tok, Tok::Ident("next".into()));
                assert_eq!(tokens[0].pos, oracle(&prefix), "{source:?}");
                assert_eq!(tokens[1].tok, Tok::Eof);
                cases += 1;
            }
        }
        assert_eq!(cases, 55_987);
        assert_eq!(boundaries, 380713);
        println!("LEXICAL_REFINEMENT cases={cases} boundaries={boundaries}");
    }

    #[test]
    fn production_nested_comment_depth_and_quote_shielding() {
        for newline in ["\n", "\r", "\r\n"] {
            for depth in 1..=65usize {
                let prefix = format!("{}{}{}", "/*".repeat(depth), newline, "*/".repeat(depth));
                let input = format!("{prefix} next");
                if depth <= 64 {
                    let tokens = lex(&input).unwrap();
                    assert_eq!(tokens[0].tok, Tok::Ident("next".into()));
                    assert_eq!(tokens[0].pos, oracle(&format!("{prefix} ")));
                    assert_eq!(tokens[1].tok, Tok::Eof);
                    let unfinished = format!("{}{}{}", "/*".repeat(depth), newline, "*/".repeat(depth - 1));
                    let error = lex(&unfinished).unwrap_err();
                    assert_eq!(error.code, "E_COMMENT");
                    assert_eq!(error.pos, Pos { line: 1, col: 1 });
                } else {
                    let error = lex(&input).unwrap_err();
                    assert_eq!(error.code, "E_SOURCE_LIMIT");
                    assert_eq!(error.pos, Pos { line: 1, col: 1 });
                }
            }
            let quoted = format!("\"/* // */\" '/* // */' // fake /*{newline}next");
            let tokens = lex(&quoted).unwrap();
            assert_eq!(tokens[0].tok, Tok::Str("/* // */".into()));
            assert_eq!(tokens[1].tok, Tok::Str("/* // */".into()));
            assert_eq!(tokens[2].tok, Tok::Ident("next".into()));
            assert_eq!(tokens[2].pos, Pos { line: 2, col: 1 });
            assert_eq!(tokens[3].tok, Tok::Eof);
        }
    }
}

#[cfg(test)]
mod raw_fence_v1_tests {
    use super::*;
    #[test]
    fn raw_payload_and_position() {
        for quote in ['\'', '"', '`'] {
            let body = format!("{quote}| mixed ' \" ` \\n\r\né😀 ${{x}}");
            let source = format!("let x = ||{quote}{body}{quote}||;\nreturn x;");
            let tokens = lex(&source).unwrap();
            assert_eq!(tokens[3].tok, Tok::Str(body));
            assert_eq!(tokens[3].pos, Pos { line: 1, col: 9 });
            assert_eq!(tokens[5].pos, Pos { line: 3, col: 1 });
        }
    }
    #[test]
    fn unchanged_pipe_contexts() {
        let tokens = lex("x |> f").unwrap();
        assert_eq!(tokens[1].tok, Tok::PipeGt);
        let tokens = lex("|x| -> x").unwrap();
        assert_eq!(tokens[0].tok, Tok::Pipe);
        let tokens = lex("{|'key'=1|}").unwrap();
        assert_eq!(tokens[1].tok, Tok::Pipe);
        let tokens = lex("x > |'a'|").unwrap();
        assert_eq!(tokens[2].tok, Tok::Pipe);
    }
    #[test]
    fn errors_and_utf8_budget() {
        assert_eq!(lex("||'a'|").unwrap_err().code, "E_UNTERMINATED_RAW_STRING");
        assert_eq!(lex(&format!("{}'a'", "|".repeat(33))).unwrap_err().code, "E_RAW_FENCE_LIMIT");
        assert_eq!(lex(&format!("|'{}'|", "é".repeat(2048))).unwrap()[0].tok, Tok::Str("é".repeat(2048)));
        assert_eq!(lex(&format!("|'{}'|", "é".repeat(2049))).unwrap_err().code, "E_SOURCE_LIMIT");
        assert_eq!(lex("|'a\0b'|").unwrap_err().code, "E_NUL");
    }
}
