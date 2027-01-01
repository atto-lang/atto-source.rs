//! Pinned source lexer helpers needed by the nominal frontend and module linker.
pub(crate) mod quoted_source;
pub(crate) mod nominal;
#[allow(dead_code)]
#[path = "../../../src/primitive_spelling.rs"]
pub(crate) mod primitive_spelling;

pub(crate) const DEFAULT_NAMESPACE: &str = "default";

pub(crate) const INT_DIVISION: &str = "E_INT_DIVISION: '/' on two integers gives a double, which this compiler does not support yet; use Integer.div_trunc(a, b) for whole-number division";

pub(crate) fn line_break_width(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at).copied() {
        Some(b'\r' | b'\n') => 1,
        Some(0xc2) if bytes.get(at + 1) == Some(&0x85) => 2,
        Some(0xe2)
            if bytes.get(at + 1) == Some(&0x80)
                && matches!(bytes.get(at + 2).copied(), Some(0xa8 | 0xa9)) =>
        {
            3
        }
        _ => 0,
    }
}

pub(crate) fn integer_digits(token: &str) -> Result<String, String> {
    let bytes = token.as_bytes();
    for (i, byte) in bytes.iter().enumerate() {
        if *byte == b'_'
            && (i == 0
                || i + 1 == bytes.len()
                || !bytes[i - 1].is_ascii_digit()
                || !bytes[i + 1].is_ascii_digit())
        {
            return Err("invalid i64 digit separator".into());
        }
    }
    Ok(token.replace('_', ""))
}

pub(crate) fn skip_block_comment(bytes: &[u8], start: usize) -> Result<usize, String> {
    if bytes.get(start..start.saturating_add(2)) != Some(&b"/*"[..]) {
        return Err("expected block comment".into());
    }
    let mut index = start + 2;
    let mut depth = 1usize;
    while index < bytes.len() {
        if bytes.get(index..index.saturating_add(2)) == Some(&b"/*"[..]) {
            depth += 1;
            if depth > 128 {
                return Err(format!("block comment nesting limit at byte {index}"));
            }
            index += 2;
        } else if bytes.get(index..index.saturating_add(2)) == Some(&b"*/"[..]) {
            depth -= 1;
            index += 2;
            if depth == 0 {
                return Ok(index);
            }
        } else {
            index += 1;
        }
    }
    Err(format!("unterminated block comment at byte {start}"))
}

pub(crate) fn reject_source_unicode_controls(text: &str) -> Result<(), String> {
    for (offset, ch) in text.char_indices() {
        let cp = ch as u32;
        // Check the original UTF-8 source in byte order. Neither quotes nor
        // comments may conceal control bytes before compiler admission.
        if cp == 0 {
            return Err(format!("source_nul at byte {offset}"));
        }
        if matches!(cp, 0x001b | 0x007f) {
            return Err(format!(
                "source_terminal_control at byte {offset}; source contains terminal control"
            ));
        }
        if matches!(cp, 0x0085 | 0x061c | 0x200e | 0x200f | 0x2028 | 0x2029)
            || (0x202a..=0x202e).contains(&cp)
            || (0x2066..=0x2069).contains(&cp)
        {
            return Err(format!(
                "source contains bidirectional Unicode control; source_unicode_control at byte {offset}: U+{cp:04X}"
            ));
        }
    }
    Ok(())
}
