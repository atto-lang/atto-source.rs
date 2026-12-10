//! Selected-callable bounds admission for the closed fixed-array profile.
use crate::{Diagnostic, Pos};

#[derive(Clone, Copy, Debug)]
pub enum BoundsPolicy {
    Report,
    Require,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundsSite {
    pub pos: Pos,
    pub receiver: String,
    pub index_lo: i64,
    pub index_hi: i64,
    pub length: i64,
}

impl BoundsSite {
    pub fn proved(&self) -> bool {
        self.index_lo >= 0 && self.index_hi < self.length
    }
}

pub(crate) struct Selection {
    pub selected: String,
    pub active: bool,
    pub found: bool,
    pub sites: Vec<BoundsSite>,
}

pub(crate) fn compile(
    source: &str,
    selected: &str,
    policy: BoundsPolicy,
) -> Result<(Vec<u8>, Vec<BoundsSite>), Diagnostic> {
    let pos = Pos { line: 1, col: 1 };
    if source.len() > crate::SOURCE_CAP {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "source exceeds bounds input cap"));
    }
    let tokens = crate::lexer::lex(source)?;
    let (program, sites) = crate::verified_quantities::lower_bounds(source, &tokens, selected)?;
    if matches!(policy, BoundsPolicy::Require) {
        if sites.is_empty() {
            return Err(Diagnostic::new(pos, "E_VERIFY_BOUNDS_EMPTY", "selected callable has no fixed-array bounds obligations"));
        }
        if let Some(site) = sites.iter().find(|site| !site.proved()) {
            return Err(Diagnostic::new(site.pos, "E_VERIFY_BOUNDS_UNPROVEN", format!(
                "read of `{}` requires proof that 0 <= index < {} (index interval {}..={})",
                site.receiver, site.length, site.index_lo, site.index_hi,
            )));
        }
    }
    let bytes = crate::wasm::emit_quantity_program(&program);
    if bytes.len() > crate::wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(pos, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
    }
    Ok((bytes, sites))
}
