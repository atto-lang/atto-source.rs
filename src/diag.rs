//! Source positions and compiler diagnostics.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

/// A single fail-closed compiler diagnostic. `code` is a stable machine
/// readable identifier (for example `E_IMMUTABLE`); `message` is prose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub pos: Pos,
    pub code: &'static str,
    pub message: String,
    // Typed provenance, never inferred from rendered diagnostic prose.
    pub unresolved_identifier: Option<String>,
    /// Exact checked move site only when every continuing path agrees.
    pub checked_move_origin: Option<Pos>,
}

impl Diagnostic {
    pub fn new(pos: Pos, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic {
            pos,
            code,
            message: message.into(),
            unresolved_identifier: None,
            checked_move_origin: None,
        }
    }

    pub(crate) fn unresolved_value(pos: Pos, name: &str) -> Self {
        let mut d = Self::new(pos, "E_UNBOUND", format!("unknown name '{name}'"));
        d.unresolved_identifier = Some(name.to_owned());
        d
    }

    /// `E_CODE: message`, the format the playground displays.
    pub fn render(&self) -> String {
        format!("{}: {}", self.code, self.message)
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.pos.line, self.pos.col, self.render())
    }
}

/// Original UTF-8 byte ranges for a deliberately closed explicit-move profile.
/// No repair authorization; no claim for transformed or unmatched source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableMoveSpans {
    pub access: std::ops::Range<usize>,
    pub origin: std::ops::Range<usize>,
    pub source_sha256: String,
}

fn original_token_start(source: &str, pos: Pos) -> Option<usize> {
    let row = pos.line.checked_sub(1)? as usize;
    let col = pos.col.checked_sub(1)? as usize;
    let mut lines = source.split_inclusive('\n');
    let prefix: usize = lines.by_ref().take(row).map(str::len).sum();
    let line = lines.next()?;
    let (offset, ch) = line.char_indices().nth(col)?;
    if ch == '\n' { return None; }
    prefix.checked_add(offset)
}

/// Source-bound projection for exactly a closed scalar main with one explicit
/// take! and a subsequent invalidated return access. Both positions must
/// come from the real checker and agree with original lexer tokens.
pub fn portable_move_spans_v1(source: &str) -> Option<PortableMoveSpans> {
    use crate::lexer::Tok;
    if source.len() > crate::SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') || crate::library::expand(source).ok()? != source {
        return None;
    }
    let tokens = crate::lexer::lex(source).ok()?;
    let ts: Vec<&Tok> = tokens.iter().map(|t| &t.tok).collect();
    let [Tok::Ident(pub_kw), Tok::Ident(fnc), Tok::Ident(main), Tok::LParen,
        Tok::RParen, Tok::Colon, Tok::Ident(ret_ty), Tok::LBrace,
        Tok::Ident(val_a), Tok::Ident(owner), Tok::Assign, Tok::Int(Some(_)), Tok::Semi,
        Tok::Ident(val_b), Tok::Ident(dest), Tok::Assign, Tok::Ident(take), Tok::Bang,
        Tok::Ident(moved), Tok::Semi, Tok::Ident(ret), Tok::Ident(access), Tok::Semi,
        Tok::RBrace, Tok::Eof] = ts.as_slice() else { return None; };
    if pub_kw != "pub" || fnc != "fnc" || main != "main" || ret_ty != "int"
        || val_a != "val" || val_b != "val" || take != "take" || ret != "return"
        || owner != moved || owner != access || owner == dest
        || ![owner, dest].iter().all(|s| {
            let mut bytes = s.bytes();
            s.len() <= 128 && bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    { return None; }
    let d = crate::compile_inner(source, None).err()?;
    if d.code != "E_MOVED"
        || d.pos != tokens[21].pos || d.checked_move_origin != Some(tokens[16].pos)
    { return None; }
    let start = original_token_start(source, tokens[21].pos)?;
    let end = start.checked_add(access.len())?;
    let origin = original_token_start(source, tokens[16].pos)?;
    let origin_end = origin.checked_add(5)?;
    if source.get(start..end) != Some(access.as_str())
        || source.get(origin..origin_end) != Some("take!")
        || original_token_start(source, tokens[17].pos)? != origin + 4
    { return None; }
    Some(PortableMoveSpans {
        access: start..end,
        origin: origin..origin_end,
        source_sha256: crate::sha256::hex_digest(source.as_bytes()),
    })
}
