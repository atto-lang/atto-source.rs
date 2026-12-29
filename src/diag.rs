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
        let mut d = Self::new(pos, bank::E_RS_UNBOUND, format!("unknown name '{name}'"));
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

#[test]
fn unresolved_preserves_wire_identity() {
    let d = Diagnostic::unresolved_value(Pos { line: 2, col: 3 }, "missing");
    assert_eq!(d.code, "E_UNBOUND");
    assert_eq!(d.unresolved_identifier.as_deref(), Some("missing"));
    assert_eq!(d.to_string(), "2:3: E_UNBOUND: unknown name 'missing'");
}
