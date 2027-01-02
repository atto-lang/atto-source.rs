//! UTF-8 lexer for the browser AttoLang subset.
//!
//! Follows spec chapter 16 lexical rules: case-sensitive identifiers that start
//! with a letter or `_`, `//` line comments, nesting `/* */` block comments,
//! decimal integers with `_` separators, `"..."`/`'...'` strings.
//! Floats, imaginary literals, templates and Symbols are recognised so that
//! they can be rejected with a precise diagnostic instead of a generic error.

use crate::diag::{Diagnostic, Pos};
#[path = "pipe_template_v1.rs"]
mod pipe_template_v1;
// One table for every front end; the single-file guests compile this lexer alone.
#[allow(dead_code)]
#[path = "../nominal/frontend/src/primitive_spelling.rs"]
pub(crate) mod primitive_spelling;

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
    /// A value-only pipe template. Never a quoted import path or metadata literal.
    PipeStr(String),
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
    /// Return-first callable delimiters `<-` and `•`; same parser token.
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
    Dollar,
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
    /// `#[` and `#![`. Only `crate::attributes` reads them; `lex` never returns one.
    AttrOpen,
    InnerAttrOpen,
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

/// Current browser guest G0 floor. Native unsafe authority is not a
/// capability of this frontend; lexical recognition grants no execution.
pub(crate) fn reject_unsafe_guest_tokens(tokens: &[Token]) -> Result<(), Diagnostic> {
    fn ident(t: &Token, name: &str) -> bool {
        matches!(&t.tok, Tok::Ident(s) if s == name)
    }
    fn native_path(path: &str) -> bool {
        let unix = path.replace('\\', "/");
        fn reserved(value: &str) -> bool {
            let mut segments = value.split(['/', '.', ':']).filter(|p| !p.is_empty());
            let first = segments.next();
            let root = if matches!(first, Some("atto" | "ores")) { segments.next() } else { first };
            root == Some("std") && segments.next() == Some("unsafe")
        }
        if reserved(&unix) { return true; }
        // Preserve intermediate canonical identity. A later traversal
        // cannot erase the fact that an unsafe namespace was selected.
        let mut prefix = Vec::with_capacity(3);
        let mut stack = Vec::new();
        let mut root_depth = 0;
        for component in unix.split('/') {
            match component {
                "" | "." => continue,
                ".." => {
                    if root_depth != 0 && stack.len() <= root_depth { return true; }
                    if let Some(previous) = stack.pop() { prefix.truncate(previous); }
                    continue;
                }
                _ => {}
            }
            stack.push(prefix.len());
            for segment in component.split(['.', ':']).filter(|p| !p.is_empty()) {
                if prefix.len() == 3 { break; }
                prefix.push(segment);
            }
            let offset = usize::from(matches!(prefix.first().copied(), Some("atto" | "ores")));
            if prefix.get(offset) == Some(&"std") {
                if root_depth == 0 { root_depth = stack.len(); }
                if prefix.get(offset + 1) == Some(&"unsafe") { return true; }
            }
        }
        false
    }

    let mut import = false;
    for (i, token) in tokens.iter().enumerate() {
        if ident(token, "unsafe") {
            return Err(Diagnostic::new(token.pos, "E_UNSAFE_DOMAIN",
                "unsafe source is unavailable in browser/Wasm guests"));
        }
        if ident(token, "import") { import = true; }
        if matches!(token.tok, Tok::Semi | Tok::Eof) { import = false; }
        if import && ident(token, "from") {
            let mut at = i + 1;
            if tokens.get(at).is_some_and(|t| ident(t, "pkg")) { at += 1; }
            if let Some(Token { tok: Tok::Str(path), pos }) = tokens.get(at) {
                if native_path(path) {
                    return Err(Diagnostic::new(*pos, "E_UNSAFE_DOMAIN",
                        "native unsafe standard-library imports are unavailable in browser/Wasm guests"));
                }
            }
        }
    }
    Ok(())
}

pub fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    lex_profile(source, false)
}

/// The tokens of a source that is not compiled from them, such as to look for an `import`.
pub fn scan(source: &str) -> Result<Vec<Token>, Diagnostic> {
    let _session = crate::attributes::session();
    lex(source)
}

pub(crate) fn lex_regex_guest(source: &str) -> Result<Vec<Token>, Diagnostic> {
    lex_profile(source, true)
}

// Only in a function's generic list are lt! and lifetime! binders.
// Keep ordinary calls named lt or lifetime and body-context diagnostics intact.
fn generic_parameter_start(tokens: &[Token]) -> bool {
    if !matches!(tokens.last().map(|t| &t.tok), Some(Tok::Lt | Tok::Comma)) {
        return false;
    }
    let mut j = tokens.len();
    while j > 0 && matches!(tokens[j - 1].tok, Tok::Ident(_) | Tok::Comma | Tok::Bang) {
        j -= 1;
    }
    j >= 3 && tokens[j - 1].tok == Tok::Lt && matches!(tokens[j - 2].tok, Tok::Ident(_))
        && matches!(&tokens[j - 3].tok, Tok::Ident(name) if name == "fnc")
}

fn lex_profile(source: &str, regex_guest: bool) -> Result<Vec<Token>, Diagnostic> {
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
    let mut attribute_depth = 0usize;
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
            while i < chars.len() && !matches!(chars[i], '\n' | '\r' | '\u{0085}' | '\u{2028}' | '\u{2029}') {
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
        // A pipe template is an ordinary typed value only, never authority-bearing
        // quoted source metadata. The parser recognizes a distinct token.
        // Only this closed profile admits one decimal identifier hole.
        // The internal marker cannot be produced by the identifier scanner.
        if regex_guest && chars[i..].starts_with(&['@', '|', '$', '{']) {
            let mut end = i + 4;
            while chars.get(end).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') {
                end += 1;
            }
            if end > i + 4 && chars[end..].starts_with(&['}', '|']) {
                let id: String = chars[i+4..end].iter().collect();
                while i < end + 2 { bump!(); }
                out.push(Token { tok: Tok::Ident(format!("@decimal:{id}")), pos });
                continue;
            }
        }
        if pipe_template_v1::has_opener(&chars, i) {
            let (end, value) = pipe_template_v1::static_value(&chars, i, MAX_STRING_BYTES)
                .map_err(|code| Diagnostic::new(pos, code, "pipe template lexical boundary"))?;
            while i < end { bump!(); }
            out.push(Token { tok: Tok::PipeStr(value), pos });
            continue;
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
            // Token positions can distinguish an attached identifier
            // (diagnosed by lifetime parsing), but cannot tell a comment
            // from a space. Inspect the first character before trivia elision.
            if matches!(s.as_str(), "lt" | "lifetime") && chars.get(i) == Some(&'!')
                && ((chars.get(i + 1) == Some(&'/') && matches!(chars.get(i + 2), Some('/' | '*')))
                    || chars.get(i + 1).is_some_and(|c| c.is_whitespace() && !c.is_ascii()))
                && generic_parameter_start(&out)
            {
                return Err(Diagnostic::new(pos, "E_BANG_KEYWORD_WHITESPACE",
                    "a lifetime binder needs ASCII whitespace immediately after '!'"));
            }
            // Mandatory separator for complete Atto keyword suffixes (#449).
            // Keep != and exact !eq comparison token boundaries unchanged, and
            // keep the blocked trap!? candidate separate (spec #468).
            if ((regex_guest && s == "regex") || matches!(s.as_str(), "trap" | "throw" | "raise" | "panic" | "copy"
                | "take" | "move" | "borrow" | "share" | "mut" | "pin" | "drop" | "pipe" | "rpipe" | "stop" | "expand"
                | "checkpoint" | "fork" | "migrate" | "hibernate" | "restore"
                | "suspend" | "resume" | "terminate"))
                && chars.get(i) == Some(&'!')
                && chars.get(i + 1) != Some(&'=')
                && !(s == "trap" && chars.get(i + 1) == Some(&'?'))
                && !(chars.get(i + 1) == Some(&'e') && chars.get(i + 2) == Some(&'q')
                    && chars.get(i + 3).is_none_or(|c| !(c.is_alphanumeric() || *c == '_' || *c == '〇')))
            {
                let after = i + if s == "copy" && chars.get(i + 1) == Some(&'!') { 2 } else { 1 };
                if !chars.get(after).is_some_and(|c| matches!(*c, ' ' | '\t' | '\r' | '\n' | '\x0b' | '\x0c')) {
                    return Err(Diagnostic::new(pos, "E_BANG_KEYWORD_WHITESPACE",
                        "whitespace required after bang keyword"));
                }
            }
            // mut! is an exact spelling alias of the existing reserved mut
            // qualifier. The separator guard above validates the single bang
            // first. Emit the same token so every existing mutable binding,
            // formal, receiver and borrow path uses its original checker/IR.
            // Do not eat !=, !eq or a separated logical-not operator.
            if s == "mut" && chars.get(i) == Some(&'!')
                && chars.get(i + 1) != Some(&'=')
                && !(chars.get(i + 1) == Some(&'e') && chars.get(i + 2) == Some(&'q')
                    && chars.get(i + 3).is_none_or(|c| !c.is_alphanumeric() && *c != '_'))
            {
                bump!();
            }
            // Exception-control bangs are contiguous contextual spellings.
            // Keep !eq and != intact; do not consume whitespace or alter
            // unrelated ownership-bang / boolean-not syntax.
            if ((regex_guest && s == "regex") || matches!(s.as_str(), "trap" | "throw" | "raise" | "panic" | "seq"))
                && chars.get(i) == Some(&'!')
                && chars.get(i + 1) != Some(&'=')
                && chars.get(i + 1) != Some(&'?')
                && !(chars.get(i + 1) == Some(&'e')
                    && chars.get(i + 2) == Some(&'q')
                    && chars.get(i + 3).is_none_or(|c| !c.is_alphanumeric() && *c != '_'))
            {
                s.push('!');
                bump!();
            }
            // Match complete adjacent identifier tokens across lexical trivia.
            if s == "fail" {
                if let Some(previous) = out.last() {
                    if matches!(&previous.tok, Tok::Ident(name) if name == "rt") {
                        return Err(Diagnostic::new(previous.pos, "E_REMOVED_RT_FAIL",
                            "use typed throw! or raise!"));
                    }
                }
            }
            // Generator delegation is a single contiguous lexical spelling.
            // Do not consume a separated star: `yield *value` is not `yield*`.
            let tok = if s == "yield" && chars.get(i) == Some(&'*') {
                bump!();
                Tok::YieldStar
            } else {
                // A name after a dot is a member, never a type, and keeps its spelling.
                // The dot of `end.` is a terminator.
                let member = match out.as_slice() {
                    [.., Token { tok: Tok::Ident(end), .. }, Token { tok: Tok::Dot, .. }] => end != "end",
                    [.., Token { tok: Tok::Dot, .. }] => true,
                    _ => false,
                };
                Tok::Ident(if s == "susp" {
                    "suspends".to_owned()
                } else {
                    primitive_spelling::canonical_after(member.then_some("."), &s).to_owned()
                })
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
            // Canonical ByteBuffer fixtures use hexadecimal constants. Treat
            // them as the SAME signed i64 literal type as decimal/binary; do
            // not reinterpret high bits as a native unsigned host pointer.
            // Underscores may only separate actual digits.
            if digits == "0" && chars.get(i).is_some_and(|c| *c == 'x' || *c == 'X') {
                bump!(); // consume x/X
                let mut hex = String::new();
                let mut previous_digit = false;
                while i < chars.len() &&
                    (chars[i].is_ascii_hexdigit() || chars[i] == '_') {
                    if chars[i] == '_' {
                        if !previous_digit ||
                            !chars.get(i + 1).is_some_and(|c| c.is_ascii_hexdigit()) {
                            return Err(Diagnostic::new(pos, "E_INTEGER_LITERAL",
                                "hexadecimal underscores must separate digits"));
                        }
                        previous_digit = false;
                    } else {
                        hex.push(chars[i]);
                        previous_digit = true;
                    }
                    bump!();
                }
                if hex.is_empty() || i < chars.len() &&
                    (chars[i].is_alphanumeric() || chars[i] == '_') {
                    return Err(Diagnostic::new(pos, "E_INTEGER_LITERAL",
                        "malformed hexadecimal integer literal"));
                }
                let value = u64::from_str_radix(&hex, 16).ok()
                    .filter(|v| *v <= (1_u64 << 63))
                    .ok_or_else(|| Diagnostic::new(pos, "E_INTEGER_RANGE",
                        "hexadecimal literal exceeds signed 64-bit int"))?;
                out.push(Token {
                    tok: Tok::Int(if value == (1_u64 << 63) { None } else { Some(value) }),
                    pos,
                });
                continue;
            }
            if i < chars.len() && matches!(chars[i], 'x' | 'X' | 'b' | 'B' | 'o' | 'O') && digits == "0" {
                return Err(Diagnostic::new(
                    pos, "E_INTEGER_LITERAL",
                    "only decimal, hexadecimal and binary integer literals are supported",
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
        if c == '"' || c == '\'' {
            let quote = c;
            bump!();
            let mut s = String::new();
            loop {
                if i >= chars.len() || chars[i] == '\n' {
                    // A Rust-style apostrophe in a generic declaration
                    // is an invalid binder, not an unterminated string.
                    if quote == '\'' && generic_parameter_start(&out) {
                        return Err(Diagnostic::new(pos, "E_SYNTAX", "use lt! a for a lifetime binder"));
                    }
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
            // Keep compiler-private identifiers outside the source alphabet.
            ('$', Some(next)) if next == '_' || next.is_alphanumeric() => {
                return Err(Diagnostic::new(pos, "E_TOKEN", "unexpected character"));
            }
            ('$', _) => (Tok::Dollar, 1),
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
            ('#', Some('[')) => { attribute_depth = 1; (Tok::AttrOpen, 2) }
            ('#', Some('!')) if chars.get(i + 2) == Some(&'[') => { attribute_depth = 1; (Tok::InnerAttrOpen, 3) }
            // A symbol is a value only as an attribute argument: `restart(#permanent)`.
            ('#', Some(c)) if attribute_depth > 0 && (c.is_ascii_alphabetic() || c == '_') => {
                let length = chars[i + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').count();
                (Tok::Ident(chars[i..=i + length].iter().collect()), length + 1)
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
        // Follow the brackets of `#[...]` and of `@name(...)`.
        match tok {
            Tok::LParen if attribute_depth == 0 && matches!(out.as_slice(),
                [.., Token { tok: Tok::At, .. }, Token { tok: Tok::Ident(_), .. }]) => attribute_depth = 1,
            Tok::LParen | Tok::LBracket if attribute_depth > 0 => attribute_depth += 1,
            Tok::RParen | Tok::RBracket => attribute_depth = attribute_depth.saturating_sub(1),
            _ => {}
        }
        out.push(Token { tok, pos });
    }
    out.push(Token {
        tok: Tok::Eof,
        pos: Pos { line, col },
    });
    // First: `#![deny(unsafe)]` names a lint. What stays in the program is checked below.
    let mut out = crate::attributes::resolve(out)?;
    reject_unsafe_guest_tokens(&out)?;
    crate::project_root_import::normalize(&mut out)?;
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
mod pipe_template_admission_tests {
    use super::*;

    #[test]
    fn static_pipe_templates_publish_only_value_tokens() {
        for (source, value) in [("@|x|", "x"), ("@@333|A | B333|", "A | B"), ("@@EOF|α😀 EOF|", "α😀 ")] {
            assert!(matches!(&lex(source).unwrap()[0].tok, Tok::PipeStr(s) if s == value));
        }
        assert!(matches!(&lex("sql<>@@SQL|SELECT 1SQL|").unwrap()[3].tok, Tok::PipeStr(s) if s == "SELECT 1"));
        assert_eq!(lex(&format!("@|{}|", "é".repeat(2049))).unwrap_err().code, "E_SOURCE_LIMIT");
        // The source-wide bidirectional-control gate runs before template admission.
        assert_eq!(lex("@|\u{202e}|").unwrap_err().code, "E_SOURCE_BIDI");
        assert_eq!(lex("@@|x|").unwrap_err().code, "E_PIPE_TEMPLATE_EMPTY_TAG");
        assert_eq!(lex("@|${x}|").unwrap_err().code, "E_PIPE_TEMPLATE_INTERPOLATION_UNSUPPORTED");
        assert!(matches!(&lex("@Doc").unwrap()[0].tok, Tok::At));
        assert!(lex("/* @@bad tag| */ 7").is_ok());
        assert!(matches!(&lex("\"@@EOF| @|\"").unwrap()[0].tok, Tok::Str(s) if s == "@@EOF| @|"));
    }
}

#[cfg(test)]
mod removed_rt_fail_v1_tests {
    use super::*;
    #[test]
    fn rejects_removed_operation_across_trivia_and_unreachable_source() {
        for source in ["rt fail", "rt\tfail", "rt\nfail", "rt /* outer /* nested */ */ fail",
                       "rt // comment\n fail", "return 42; rt fail"] {
            let diagnostic = lex(source).expect_err(source);
            assert_eq!(diagnostic.code, "E_REMOVED_RT_FAIL", "{source}");
        }
    }
    #[test]
    fn preserves_comments_literals_identifiers_and_punctuation() {
        for source in ["// rt fail\n42", "/* rt fail /* nested */ */ 42", "\"rt fail\"",
                       "rt_failure", "fail", "rt + fail", "rt /* fail */ other"] {
            assert!(lex(source).is_ok(), "{source}");
        }
    }
}

#[cfg(test)]
mod bang_exception_keyword_tests {
    use super::*;

    #[test]
    fn canonical_exception_bang_lexical_boundaries() {
        // Mirrors atto-spec PR #146; this checks lexer identity, never
        // compiled Error/Result guest execution or actor supervision.
        let cases: &[(&str, &str)] = &[
            ("trap! parse_id(\"42\")", "trap!"),
            ("throw! Error(\"bad\")", "throw!"),
            ("raise! Error(\"bad\")", "raise!"),
            ("panic! Error(\"bad\")", "panic!"),
            ("trap parse_id(\"42\")", ""),
            ("throw Error(\"bad\")", ""),
            ("raise Error(\"bad\")", ""),
            ("panic Error(\"bad\")", ""),
            ("trap !ready", ""),
            ("trap!=next", ""),
            ("trap!eq next", ""),
            ("trapped! parse_id()", ""),
            ("copy! owned", ""),
            ("\"trap! throw! raise! panic!\"", ""),
            ("// trap! throw! raise! panic!\n42", ""),
            ("/* trap! throw! raise! panic! */ 42", ""),
        ];
        assert_eq!(cases.len(), 16);
        for (source, expected) in cases {
            let tokens = lex(source).unwrap();
            let got: Vec<&str> = tokens.iter().filter_map(|t| match &t.tok {
                Tok::Ident(s) if matches!(s.as_str(), "trap!" | "throw!" | "raise!" | "panic!") =>
                    Some(s.as_str()),
                _ => None,
            }).collect();
            let want: Vec<&str> = if expected.is_empty() { vec![] } else { vec![expected] };
            assert_eq!(got, want, "lexical exception-bang mismatch in {source:?}");
        }
    }

    #[test]
    fn contiguous_keywords_are_single_tokens_without_comparison_collisions() {
        let tokens = lex("trap! f(); throw! err; raise! err; panic! err").unwrap();
        let names: Vec<&str> = tokens.iter().filter_map(|t| match &t.tok {
            Tok::Ident(s) => Some(s.as_str()), _ => None,
        }).collect();
        assert_eq!(names, vec!["trap!", "f", "throw!", "err", "raise!", "err", "panic!", "err"]);

        let separate = lex("trap !f; trap!eq throw!= other_trap!").unwrap();
        assert!(matches!(&separate[0].tok, Tok::Ident(s) if s == "trap"));
        assert_eq!(separate[1].tok, Tok::Bang);
        assert!(matches!(&separate[4].tok, Tok::Ident(s) if s == "trap"));
        assert_eq!(separate[5].tok, Tok::Bang);
        assert!(matches!(&separate[6].tok, Tok::Ident(s) if s == "eq"));
        assert!(matches!(&separate[7].tok, Tok::Ident(s) if s == "throw"));
        assert_eq!(separate[8].tok, Tok::NotEq);
        assert!(matches!(&separate[9].tok, Tok::Ident(s) if s == "other_trap"));
        assert_eq!(separate[10].tok, Tok::Bang);
    }
}

#[cfg(test)]
#[test]
fn mandatory_bang_keyword_separator_rejects_compact_forms() {
    for keyword in ["trap!", "throw!", "raise!", "panic!", "copy!", "copy!!",
        "take!", "borrow!", "share!", "pin!", "drop!", "pipe!", "rpipe!", "stop!", "expand!"] {
        for tail in ["value", "(42)", "/*comment*/ value", "", "\u{a0}value"] {
            let source = format!("{keyword}{tail}");
            assert!(lex(&source).is_err(), "{source}");
        }
        assert!(lex(&format!("{keyword} value")).is_ok(), "{keyword}");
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

fn advance_source_position(c: char, previous_cr: &mut bool, line: &mut u32, col: &mut u32) {
    match c {
        '\r' => { *line += 1; *col = 1; }
        '\n' if *previous_cr => {}
        '\n' => { *line += 1; *col = 1; }
        _ => { *col += 1; }
    }
    *previous_cr = c == '\r';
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
