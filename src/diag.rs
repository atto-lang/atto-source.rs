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
    pub detail: Option<DiagnosticDetail>,
}

/// Optional checker-owned metadata; never inferred from the prose or code alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticDetail {
    TypeMismatch { expected: String, actual: String },
    MovedValueAccess,
    UnresolvedValue { subject: String },
}

impl Diagnostic {
    pub fn new(pos: Pos, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic {
            pos,
            code,
            message: message.into(),
            detail: None,
        }
    }

    pub(crate) fn type_mismatch(mut self, expected: String, actual: String) -> Self {
        if expected != actual {
            self.detail = Some(DiagnosticDetail::TypeMismatch { expected, actual });
        }
        self
    }

    pub(crate) fn moved_value_access(mut self) -> Self {
        self.detail = Some(DiagnosticDetail::MovedValueAccess);
        self
    }

    /// Only the bare value-resolution checker may attach this semantic fact.
    pub(crate) fn unresolved_value(mut self, subject: String) -> Self {
        self.detail = Some(DiagnosticDetail::UnresolvedValue { subject });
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
    report(source, unit, git, false)
}

pub fn report_v2(source: &str, unit: &str, git: &str) -> Result<(bool, String), &'static str> {
    report(source, unit, git, true)
}

fn report(source: &str, unit: &str, git: &str, typed: bool) -> Result<(bool, String), &'static str> {
    if source.len() > crate::SOURCE_CAP || unit.is_empty() || unit.len() > 512
        || unit.contains(':') || unit.contains('\\') || unit.chars().any(char::is_control)
        || unit.split('/').any(|p| p.is_empty() || p == "." || p == "..")
        || !matches!(git.len(), 40 | 64)
        || !git.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || git.bytes().all(|b| b == b'0')
    {
        return Err("invalid diagnostic receipt request");
    }
    let (result, unchanged) = match crate::library::expand(source) {
        Ok(expanded) => {
            let unchanged = expanded == source;
            (crate::compile_inner(&expanded, None), unchanged)
        }
        Err(d) => (Err(d), false),
    };
    let q = crate::lsp_diagnostics::json_string;
    let (accepted, items) = match result {
        Ok(_) => (true, String::new()),
        Err(d) => {
            if d.message.len() > 8192 || d.code.is_empty() || d.code.len() > 128
                || d.code.chars().any(char::is_control)
            {
                return Err("compiler diagnostic exceeds transport bounds");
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
            let (expected, actual, rule) = match (&d.detail, typed, d.code) {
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
    Ok((accepted, format!(r#"{{"schema":{},"unit":{},"source_sha256":"{}","compiler":"atto-source.rs","compiler_version":{},"compiler_git_sha":{},"backend":"wasm","target":"wasm32-browser","outcome":{},"diagnostics":[{}],"profile_compliance":"NOT_VERIFIED"}}"#,
        q(if typed { "atto-compiler-diagnostics-v2" } else { "atto-compiler-diagnostics-v1" }),
        q(unit), crate::sha256::hex_digest(source.as_bytes()), q(crate::COMPILER_VERSION),
        q(git), q(if accepted {"accepted"} else {"rejected"}), items)))
}


/// Compile the rejected original and proposed candidate in the same pinned mode.
/// The caller's plan digest is echoed, not independently verified. No file writes.
pub fn recheck_v1(original: &str, candidate: &str, unit: &str, git: &str, plan: &str)
    -> Result<(bool, String), &'static str>
{
    if original.len() > crate::SOURCE_CAP || candidate.len() > crate::SOURCE_CAP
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


/// Narrow report-only portable JSONL pilot (spec #598). A source rejection
/// outside the mapped bare-value case is incomplete evidence, not a pass.
/// Does not publish an artifact or change the existing v1/v2 receipt formats.
pub fn portable_name_v1(source: &str, unit: &str) -> Result<Option<String>, &'static str> {
    if source.len() > crate::SOURCE_CAP || unit.is_empty() || unit.len() > 512
        || unit.contains(':') || unit.contains('\\') || unit.chars().any(char::is_control)
        || unit.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err("invalid portable diagnostic input");
    }
    let expanded = crate::library::expand(source).map_err(|_| "unmapped expansion diagnostic")?;
    let d = match crate::compile_inner(&expanded, None) {
        Ok(_) => return Ok(None),
        Err(d) => d,
    };
    if expanded != source || d.code != "E_UNBOUND" || d.message.is_empty() || d.message.len() > 4096 {
        return Err("unmapped compiler diagnostic");
    }
    let Some(DiagnosticDetail::UnresolvedValue { subject }) = &d.detail else {
        return Err("unmapped compiler diagnostic");
    };
    let (start, end) = exact_name_span(source, d.pos, subject)
        .ok_or("unmapped compiler source span")?;
    // Independently confirm the checked subject is a complete source token,
    // not a prefix, a string/comment substring, or a normalized alias.
    let tokens = crate::lexer::lex(source).map_err(|_| "unmapped compiler token")?;
    if !tokens.iter().any(|t| t.pos == d.pos
        && matches!(&t.tok, crate::lexer::Tok::Ident(n) if n == subject)) {
        return Err("unmapped compiler token");
    }
    let q = crate::lsp_diagnostics::json_string;
    let record = format!(
        r#"{{"schemaVersion":1,"code":"ATTO-E-NAME-UNRESOLVED","severity":"error","phase":"resolve","message":{},"subject":{},"primary":{{"file":{},"startByte":{},"endByte":{}}},"related":[],"fixes":[]}}"#,
        q(&d.message), q(subject), q(unit), start, end
    );
    if record.len() + 1 > 64 * 1024 { return Err("portable diagnostic exceeds record cap"); }
    Ok(Some(record))
}

/// The compiler uses 1-based Unicode scalar columns, not UTF-8 or UTF-16.
/// Walk original bytes with no normalization or clamping; LF resets columns.
fn exact_name_span(source: &str, pos: Pos, subject: &str) -> Option<(usize, usize)> {
    if pos.line == 0 || pos.col == 0 || subject.is_empty() { return None; }
    let (mut line, mut col) = (1u32, 1u32);
    for (offset, ch) in source.char_indices() {
        if line == pos.line && col == pos.col {
            let end = offset.checked_add(subject.len())?;
            return (source.get(offset..end)? == subject).then_some((offset, end));
        }
        if ch == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    None
}
