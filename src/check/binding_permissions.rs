//! Independent binding and direct referent-write permissions.
//! Only ordinary local class roots opt into separate referent permissions.
use crate::ast::BindKind;
use crate::diag::{Diagnostic, Pos};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BindingPermissions {
    rebind: bool,
    write_referent: bool,
    /// The qualifier of an ordinary local declaration, for messages.
    declared: Option<BindKind>,
}

impl BindingPermissions {
    const fn new(rebind: bool, write_referent: bool) -> Self {
        Self { rebind, write_referent, declared: None }
    }

    pub(super) const fn local(kind: BindKind, class: bool) -> Self {
        let rebind = kind.can_rebind();
        if class {
            // The table "local bindings v2" in chapter 27 of atto-spec. The parser
            // already turns `const mut` and `val mut` into `val`.
            Self { rebind, write_referent: matches!(kind, BindKind::Val | BindKind::LetMut), declared: Some(kind) }
        } else {
            Self::legacy(rebind)
        }
    }

    // A method may write through its receiver, never rebind self.
    pub(super) const fn receiver(writable: bool) -> Self {
        Self::new(false, writable)
    }

    pub(super) const fn legacy(mutable: bool) -> Self {
        Self::new(mutable, mutable)
    }

    pub(super) const fn can_rebind(self) -> bool {
        self.rebind
    }

    // Permission request only. The checker still validates root provenance,
    // move state, field visibility, final fields, state leases and live loans.
    pub(super) const fn can_write_referent(self) -> bool {
        self.write_referent
    }

    /// The error for changing the object of the local `name`, if its
    /// declaration makes that object read-only.
    pub(super) fn read_only_object(self, name: &str, pos: Pos) -> Option<Diagnostic> {
        self.declared.and_then(|kind| read_only_object(kind, name, pos))
    }
}

/// See `BindingPermissions::read_only_object`.
pub(crate) fn read_only_object(kind: BindKind, name: &str, pos: Pos) -> Option<Diagnostic> {
    let why = match kind {
        BindKind::Let => format!("'{name}' is declared with plain 'let', so its object is read-only; \
            write 'let mut {name}', or 'val {name}' if the name keeps this object"),
        BindKind::Const => format!("'{name}' is a constant, so its object is read-only; write 'val {name}' to change it"),
        BindKind::Val | BindKind::LetMut => return None,
    };
    Some(Diagnostic::new(pos, "E_IMMUTABLE", why))
}

#[cfg(test)]
mod tests {
    use super::BindingPermissions;

    #[test]
    fn all_four_permission_pairs_remain_independent() {
        for rebind in [false, true] {
            for write_referent in [false, true] {
                let permissions = BindingPermissions::new(rebind, write_referent);
                assert_eq!(permissions.can_rebind(), rebind);
                assert_eq!(permissions.can_write_referent(), write_referent);
            }
        }
    }

    #[test]
    fn legacy_mapping_preserves_existing_behavior() {
        for mutable in [false, true] {
            let permissions = BindingPermissions::legacy(mutable);
            assert_eq!(permissions.can_rebind(), mutable);
            assert_eq!(permissions.can_write_referent(), mutable);
        }
    }
}
