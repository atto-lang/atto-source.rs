//! Independent binding and direct referent-write permissions.
//! Only ordinary local class roots opt into separate referent permissions.
use crate::ast::BindKind;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BindingPermissions {
    rebind: bool,
    write_referent: bool,
    /// How an ordinary local was declared, for messages.
    declared: Option<BindKind>,
}

impl BindingPermissions {
    const fn new(rebind: bool, write_referent: bool) -> Self {
        Self { rebind, write_referent, declared: None }
    }

    pub(super) const fn local(kind: BindKind, class: bool) -> Self {
        let rebind = kind.can_rebind();
        if cfg!(feature = "local-owner-permissions") && class {
            // The parser already normalizes `const mut` and `val mut` to `val`.
            Self { declared: Some(kind), ..Self::new(rebind, matches!(kind, BindKind::Val | BindKind::LetMutOwner)) }
        } else if class {
            // `val` is `const mut`. Plain `let` keeps its older permission here.
            Self { declared: Some(kind), ..Self::new(rebind, rebind || matches!(kind, BindKind::Val)) }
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

    /// Why the object of the local `name` is read-only, if its declaration says so.
    pub(super) fn read_only_object(self, name: &str) -> Option<String> {
        self.declared.and_then(|kind| read_only_object(kind, name))
    }
}

/// Why an object declared with `kind` is read-only, and what to write instead.
pub(crate) fn read_only_object(kind: BindKind, name: &str) -> Option<String> {
    if BindingPermissions::local(kind, true).can_write_referent() { return None; }
    Some(if kind.can_rebind() {
        format!("'{name}' is declared with plain 'let', so its object is read-only; \
            write 'let mut {name}', or 'val {name}' if the name keeps this object")
    } else {
        format!("'{name}' is a constant, so its object is read-only; write 'val {name}' to change it")
    })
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
