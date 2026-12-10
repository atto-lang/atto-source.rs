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
    pub detail: Option<DiagnosticDetail>,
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
        let mut d = Self::new(pos, "E_UNBOUND", format!("unknown name '{name}'"));
        d.unresolved_identifier = Some(name.to_owned());
        d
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
    report(source, unit, git, false)
}

pub fn report_v2(source: &str, unit: &str, git: &str) -> Result<(bool, String), &'static str> {
    report(source, unit, git, true)
}

// Match the diagnostic CLI's transport preflight, including direct library callers.
fn valid_report_source(source: &str) -> bool {
    source.len() <= crate::SOURCE_CAP && !source.starts_with('\u{feff}') && !source.contains('\0')
}

fn report(source: &str, unit: &str, git: &str, typed: bool) -> Result<(bool, String), &'static str> {
    if !valid_report_source(source) || unit.is_empty() || unit.len() > 512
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
