//! Independent binding and direct referent-write permissions.
//! Only ordinary local class roots opt into separate referent permissions.
use crate::ast::BindKind;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BindingPermissions {
    rebind: bool,
    write_referent: bool,
}

impl BindingPermissions {
    const fn new(rebind: bool, write_referent: bool) -> Self {
        Self { rebind, write_referent }
    }

    pub(super) const fn local(kind: BindKind, class: bool) -> Self {
        let rebind = kind.can_rebind();
        if cfg!(feature = "local-owner-permissions") && class {
            // The parser already normalizes `const mut` and `val mut` to `val`.
            Self::new(rebind, matches!(kind, BindKind::Val | BindKind::LetMutOwner))
        } else if class {
            // `val` is `const mut`. Plain `let` keeps its older permission here.
            Self::new(rebind, rebind || matches!(kind, BindKind::Val))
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
