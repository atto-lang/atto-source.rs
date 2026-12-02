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
}

impl Diagnostic {
    pub fn new(pos: Pos, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic {
            pos,
            code,
            message: message.into(),
        }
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
            (false, format!(r#"{{"code":{},"severity":"error","message":{},"position":{},"precision":{},"expected":null,"actual":null,"fixes":[],"rule":null}}"#,
                q(d.code), q(&d.message), pos, q(precision)))
        }
    };
    Ok((accepted, format!(r#"{{"schema":"atto-compiler-diagnostics-v1","unit":{},"source_sha256":"{}","compiler":"atto-source.rs","compiler_version":{},"compiler_git_sha":{},"backend":"wasm","target":"wasm32-browser","outcome":{},"diagnostics":[{}],"profile_compliance":"NOT_VERIFIED"}}"#,
        q(unit), crate::sha256::hex_digest(source.as_bytes()), q(crate::COMPILER_VERSION),
        q(git), q(if accepted {"accepted"} else {"rejected"}), items)))
}
