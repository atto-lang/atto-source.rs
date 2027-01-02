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
    /// The file that `pos` is in, when a package linker knows it: a path inside
    /// the package, or `@org.project.package/path` in a dependency.
    pub file: Option<Box<str>>,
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
            file: None,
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

    /// Name the file of the position, unless a closer step already did.
    pub(crate) fn in_file(mut self, file: &str) -> Self {
        self.file.get_or_insert_with(|| file.into());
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
