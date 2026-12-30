//! Source positions and compiler diagnostics.

mod bank {
    include!("diagnostic_codes.rs");
}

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
    pub detail: Option<Box<DiagnosticDetail>>,
    /// Checker input coordinate only; never an original-source edit span.
    pub checked_move_origin: Option<Pos>,
}

/// Typed metadata supplied only at actual checker decision sites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticDetail {
    TypeMismatch { expected: String, actual: String },
    MovedValueAccess,
}

impl Diagnostic {
    pub fn new(pos: Pos, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic {
            pos,
            code,
            message: message.into(),
            unresolved_identifier: None,
            detail: None,
            checked_move_origin: None,
        }
    }

    pub(crate) fn unresolved_value(pos: Pos, name: &str) -> Self {
        let mut d = Self::new(pos, bank::E_RS_UNBOUND, format!("unknown name '{name}'"));
        d.unresolved_identifier = Some(name.to_owned());
        d
    }

    pub(crate) fn type_mismatch(mut self, expected: String, actual: String) -> Self {
        if expected != actual {
            self.detail = Some(Box::new(DiagnosticDetail::TypeMismatch { expected, actual }));
        }
        self
    }

    pub(crate) fn moved_value_access(mut self) -> Self {
        self.detail = Some(Box::new(DiagnosticDetail::MovedValueAccess));
        self
    }

    pub(crate) fn with_checked_move_origin(mut self, origin: Option<Pos>) -> Self {
        self.checked_move_origin = origin;
        self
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


/// Ordinary closed single-unit compiler diagnostic receipt. No edit or profile claim.
pub fn report_v1(source: &str, unit: &str, git: &str) -> Result<(bool, String), &'static str> {
    report(source, unit, git, 1)
}

pub fn report_v2(source: &str, unit: &str, git: &str) -> Result<(bool, String), &'static str> {
    report(source, unit, git, 2)
}

/// V3 retains selected parser warnings alongside the terminal verdict.
pub fn report_v3(source: &str, unit: &str, git: &str) -> Result<(bool, String), &'static str> {
    report(source, unit, git, 3)
}

// Match the diagnostic CLI's transport preflight, including direct library callers.
fn valid_report_source(source: &str) -> bool {
    source.len() <= crate::SOURCE_CAP && !source.starts_with('\u{feff}') && !source.contains('\0')
}

fn report(source: &str, unit: &str, git: &str, version: u8) -> Result<(bool, String), &'static str> {
    if !valid_report_source(source) || unit.is_empty() || unit.len() > 512
        || unit.contains(':') || unit.contains('\\') || unit.chars().any(char::is_control)
        || unit.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        || !matches!(git.len(), 40 | 64)
        || !git.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || git.bytes().all(|b| b == b'0')
    {
        return Err("invalid diagnostic receipt request");
    }
    let typed = version >= 2;
    let mut warnings = Vec::new();
    let (result, unchanged) = match crate::library::expand(source) {
        Ok(expanded) => {
            let unchanged = expanded == source;
            let result = if version == 3 {
                crate::compile_collecting_warnings(&expanded, None, false, crate::WasmOutput::Plain,
                    None, None, None, Some(&mut warnings))
            } else {
                crate::compile_inner(&expanded, None)
            };
            (result, unchanged)
        }
        Err(d) => (Err(d), false),
    };
    let q = crate::lsp_diagnostics::json_string;
    if warnings.len() + usize::from(result.is_err()) > 128 {
        return Err("too many compiler diagnostics");
    }
    let (accepted, mut items) = match result {
        Ok(_) => (true, String::new()),
        Err(d) => {
            if d.message.len() > 8192 || d.code.is_empty() || d.code.len() > 128
                || d.code.chars().any(char::is_control)
            {
                return Err("compiler diagnostic exceeds transport bounds");
            }
            if version == 3 && (!d.code.starts_with("E_") || d.code.split('_').any(|part|
                part.is_empty() || !part.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))) {
                return Err("unsupported diagnostic code");
            }
            let line = d.pos.line;
            let col = d.pos.col;
            let valid = unchanged && line > 0 && col > 0
                && source.split('\n').nth((line - 1) as usize).is_some_and(|s| {
                    (col as usize) <= s.strip_suffix('\r').unwrap_or(s).chars().count() + 1
                });
            let (pos, precision) = if valid {
                (format!(r#"{{"line":{line},"col":{col}}}"#), "compiler_reported_start")
            } else {
                ("null".into(), "unknown")
            };
            let valid_type = |s: &str| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
            let (expected, actual, rule) = match (d.detail.as_deref(), typed, d.code) {
                (Some(DiagnosticDetail::TypeMismatch { expected, actual }), true, "E_TYPE")
                    if valid_type(expected) && valid_type(actual) && expected != actual =>
                    (q(expected), q(actual), "null".to_owned()),
                (Some(DiagnosticDetail::MovedValueAccess), true, "E_MOVED") =>
                    ("null".to_owned(), "null".to_owned(), q("strict_ownership")),
                _ => ("null".to_owned(), "null".to_owned(), "null".to_owned()),
            };
            (false, format!(r#"{{"code":{},"severity":"error","message":{},"position":{},"precision":{},"expected":{},"actual":{},"fixes":[],"rule":{}}}"#,
                q(d.code), q(&d.message), pos, q(precision), expected, actual, rule))
        }
    };
    if !warnings.is_empty() {
        let mut entries = Vec::new();
        for warning in warnings {
            if warning.code != "redundant_mut" {
                return Err("unmapped compiler warning");
            }
            let Pos { line, col } = warning.pos;
            let matches = unchanged && line > 0 && col > 0 &&
                source.split('\n').nth(line as usize - 1).is_some_and(|text|
                    text.chars().skip(col as usize - 1).take(3).eq("mut".chars()));
            let (pos, precision) = if matches {
                (format!(r#"{{"line":{line},"col":{col}}}"#), "compiler_reported_start")
            } else {
                ("null".into(), "unknown")
            };
            entries.push(format!(r#"{{"code":"W_REDUNDANT_VAL_MUT","severity":"warning","message":{},"position":{},"precision":{},"expected":null,"actual":null,"fixes":[],"rule":null}}"#,
                q(&warning.message), pos, q(precision)));
        }
        if !items.is_empty() { entries.push(items); }
        items = entries.join(",");
    }
    Ok((accepted, format!(r#"{{"schema":{},"unit":{},"source_sha256":"{}","compiler":"atto-source.rs","compiler_version":{},"compiler_git_sha":{},"backend":"wasm","target":"wasm32-browser","outcome":{},"diagnostics":[{}],"profile_compliance":"NOT_VERIFIED"}}"#,
        q(match version { 3 => "atto-compiler-diagnostics-v3", 2 => "atto-compiler-diagnostics-v2", _ => "atto-compiler-diagnostics-v1" }),
        q(unit), crate::sha256::hex_digest(source.as_bytes()), q(crate::COMPILER_VERSION),
        q(git), q(if accepted {"accepted"} else {"rejected"}), items)))
}


/// Compile the rejected original and proposed candidate in the same pinned mode.
/// The caller's plan digest is echoed, not independently verified. No file writes.
pub fn recheck_v1(original: &str, candidate: &str, unit: &str, git: &str, plan: &str)
    -> Result<(bool, String), &'static str>
{
    if !valid_report_source(original) || !valid_report_source(candidate)
        || original == candidate || plan.len() != 64
        || !plan.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || plan.bytes().all(|b| b == b'0')
    {
        return Err("invalid repair recheck request");
    }
    crate::library::with_target_os(crate::library::TargetOs::Posix, || {
        let (before_accepted, before) = report_v2(original, unit, git)?;
        if before_accepted {
            return Err("original must be rejected by the compiler");
        }
        let (after_accepted, after) = report_v2(candidate, unit, git)?;
        Ok((after_accepted, format!(r#"{{"schema":"atto-compiler-repair-recheck-v1","mode":"closed-browser-posix-v1","plan_sha256":"{plan}","before":{before},"after":{after},"profile_compliance":"NOT_VERIFIED"}}"#)))
    })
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
    if !valid_report_source(source) || crate::library::expand(source).ok()? != source {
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
    if d.code != "E_MOVED" || d.detail.as_deref() != Some(&DiagnosticDetail::MovedValueAccess)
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

#[test]
fn unresolved_preserves_wire_identity() {
    let d = Diagnostic::unresolved_value(Pos { line: 2, col: 3 }, "missing");
    assert_eq!(d.code, "E_UNBOUND");
    assert_eq!(d.unresolved_identifier.as_deref(), Some("missing"));
    assert_eq!(d.to_string(), "2:3: E_UNBOUND: unknown name 'missing'");
}
