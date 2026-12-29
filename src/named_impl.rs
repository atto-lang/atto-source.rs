//! Host-side selection over authenticated exports and already checked,
//! concrete trait obligations. Never derive authority from an import.
//! Generic inference and proof checking must precede this pass.
use crate::import_v2::{Kind, MixedImport};
use crate::lexer::{Tok, Token};
use crate::static_import_graph::{ExportView, Origin, Scope, Target};
use crate::{Diagnostic, Pos};
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, Diagnostic>;
const LIMIT: usize = 256;
fn error(code: &'static str, message: &str) -> Diagnostic {
    Diagnostic::new(Pos::default(), code, message)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Obligation {
    pub trait_id: Target,
    pub receiver: Target,
    /// Ordered, canonical concrete type arguments, including their package pins.
    pub arguments: Vec<Target>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    /// Canonical fingerprints supplied by the checker, never source identifiers.
    pub signature: [u8; 32],
    pub effects: [u8; 32],
    pub ownership: [u8; 32],
    pub invocation: [u8; 32],
    pub capabilities: [u8; 32],
    pub isolation: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Policy {
    CanonicalOnly,
    /// Defined by the verified trait/type authority, never by the importer.
    Extensible(Vec<Target>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Specialization {
    pub abi: [u8; 32],
    pub artifact: [u8; 32],
    pub proof: [u8; 32],
    pub symbol: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub implementation: Target,
    pub contract: Contract,
    pub code: Specialization,
}

/// Equality includes every applicable active candidate, even when explicitly
/// selecting one. Re-run selection before reusing a cached decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    obligation: Obligation,
    chosen: Candidate,
    dependencies: Vec<Candidate>,
}
impl Evidence {
    pub fn selected(&self) -> &Target {
        &self.chosen.implementation
    }

    /// The caller must supply independently verified artifact metadata.
    pub fn direct_symbol(&self, pinned: &Specialization) -> Result<&str> {
        if &self.chosen.code != pinned {
            return Err(error("E_IMPL_ABI", "specialization, proof or artifact mismatch"));
        }
        Ok(&self.chosen.code.symbol)
    }

    pub fn same_instance(&self, other: &Self) -> bool {
        self.obligation == other.obligation && self.chosen == other.chosen
    }
}

fn validate_target(target: &Target, views: &[&ExportView]) -> Result<()> {
    if !matches!(target.origin, Origin::External(_)) {
        return Err(error("E_IMPL_ID", "expected a pinned package identity"));
    }
    let mut matches = views.iter().filter(|v| v.origin() == &target.origin);
    let view = matches
        .next()
        .ok_or_else(|| error("E_UNBOUND", "missing implementation export view"))?;
    if matches.next().is_some() || &view.lookup(&target.declaration)? != target {
        return Err(error("E_IMPL_ID", "ambiguous or noncanonical declaration"));
    }
    Ok(())
}

/// One checked specialization per registry. Distinct generic substitutions
/// cannot share a registry or accidentally inherit an unrelated fallback.
pub struct Registry {
    obligation: Obligation,
    required: Contract,
    policy: Policy,
    canonical: Option<Candidate>,
    alternatives: Vec<Candidate>,
}

impl Registry {
    pub fn new(obligation: Obligation, required: Contract, policy: Policy, views: &[&ExportView]) -> Result<Self> {
        if views.len() > LIMIT || obligation.arguments.len() > 32 || obligation.trait_id.kind != Kind::Trait {
            return Err(error("E_IMPL_ID", "invalid trait obligation or budget"));
        }
        validate_target(&obligation.trait_id, views)?;
        if let Policy::Extensible(grants) = &policy {
            if grants.len() > LIMIT {
                return Err(error("E_SOURCE_LIMIT", "too many extension grants"));
            }
            for grant in grants {
                if grant.kind != Kind::Impl {
                    return Err(error("E_IMPL_ID", "expected named impl grant"));
                }
                validate_target(grant, views)?;
            }
        }
        for ty in std::iter::once(&obligation.receiver).chain(&obligation.arguments) {
            if !matches!(ty.kind, Kind::Struct | Kind::Class | Kind::Enum | Kind::Actor) {
                return Err(error("E_IMPL_ID", "expected a concrete nominal type"));
            }
            validate_target(ty, views)?;
        }
        Ok(Self {
            obligation,
            required,
            policy,
            canonical: None,
            alternatives: Vec::new(),
        })
    }

    /// Only checked, authority-approved records may cross this API. A
    /// declaration may provide evidence only for its checked substitution.
    pub fn register_checked(&mut self, for_type: &Obligation, candidate: Candidate, canonical: bool, views: &[&ExportView]) -> Result<()> {
        if views.len() > LIMIT || self.alternatives.len() >= LIMIT {
            return Err(error("E_SOURCE_LIMIT", "implementation inventory limit"));
        }
        if for_type != &self.obligation || candidate.implementation.kind != Kind::Impl {
            return Err(error("E_IMPL_ID", "implementation does not match obligation"));
        }
        validate_target(&candidate.implementation, views)?;
        if !canonical && self.policy == Policy::CanonicalOnly {
            return Err(error("E_IMPL_PROTECTED", "this trait requires canonical evidence"));
        }
        let origin = &candidate.implementation.origin;
        let owns = origin == &for_type.trait_id.origin || origin == &for_type.receiver.origin;
        if !owns && (canonical || !matches!(&self.policy, Policy::Extensible(grants) if grants.contains(&candidate.implementation))) {
            return Err(error(
                "E_IMPL_AUTHORITY",
                "foreign implementation has no applicable extension grant",
            ));
        }
        let code = &candidate.code;
        if code.symbol.is_empty()
            || code.symbol.len() > 512
            || !code.symbol.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || [code.abi, code.artifact, code.proof].contains(&[0; 32])
        {
            return Err(error("E_IMPL_ABI", "missing or malformed concrete specialization"));
        }
        if self
            .canonical
            .iter()
            .chain(&self.alternatives)
            .any(|c| c.implementation == candidate.implementation)
            || (canonical && self.canonical.is_some())
        {
            return Err(error("E_IMPL_COHERENCE", "duplicate implementation or canonical overlap"));
        }
        if canonical {
            self.canonical = Some(candidate);
        } else {
            self.alternatives.push(candidate);
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct LexicalScope {
    bindings: BTreeMap<String, Target>,
    active: Vec<Target>,
}

impl LexicalScope {
    /// Bind only explicit named imports after validating the entire group.
    /// Wildcard views and unrelated selectors never populate the impl table.
    pub fn import(&mut self, source: &MixedImport, view: &ExportView) -> Result<()> {
        let mut checked = Scope::new();
        checked.bind_mixed(view, source)?;
        let mut next = self.bindings.clone();
        for item in source.selectors.iter().filter(|s| s.kind == Kind::Impl) {
            if !crate::static_import_graph::valid_component(&item.binding) {
                return Err(error("E_IMPL_ID", "expected a simple implementation binding"));
            }
            let target = checked.resolve_export(&item.binding, view)?;
            validate_target(&target, &[view])?;
            if next.insert(item.binding.clone(), target).is_some() {
                return Err(error("E_DUPLICATE", "duplicate implementation alias"));
            }
        }
        if next.len() > LIMIT {
            return Err(error("E_SOURCE_LIMIT", "too many implementation names"));
        }
        self.bindings = next;
        Ok(())
    }

    /// Called at a statement boundary inside an admitted executable scope.
    /// The returned environment is persistent. Discard it at block/init exit.
    pub fn activate(&self, statement: &[Token]) -> Result<Self> {
        let pos = statement.first().map(|t| t.pos).unwrap_or_default();
        if let [a, b, c, d] = statement {
            if matches!(&a.tok, Tok::Ident(w) if w == "use") && matches!(&b.tok, Tok::Ident(w) if w == "impl") && d.tok == Tok::Semi {
                if let Tok::Ident(name) = &c.tok {
                    let id = self
                        .bindings
                        .get(name)
                        .ok_or_else(|| Diagnostic::new(c.pos, "E_UNBOUND", "implementation was not explicitly imported"))?;
                    let mut child = self.clone();
                    if !child.active.contains(id) {
                        child.active.push(id.clone());
                    }
                    return Ok(child);
                }
            }
        }
        Err(Diagnostic::new(pos, "E_SYNTAX", "expected use impl Name;"))
    }

    pub fn select(&self, registry: &Registry, explicit: Option<&str>) -> Result<Evidence> {
        let mut applicable: Vec<_> = registry
            .alternatives
            .iter()
            .filter(|c| self.active.contains(&c.implementation))
            .cloned()
            .collect();
        // Sort by stable package and declaration, independent of import order.
        applicable.sort_by(|a, b| {
            let key = |c: &Candidate| match &c.implementation.origin {
                Origin::External(p) => (p.clone(), c.implementation.declaration.clone()),
                _ => unreachable!("validated registry"),
            };
            key(a).cmp(&key(b))
        });
        let chosen = if let Some(name) = explicit {
            let id = self
                .bindings
                .get(name)
                .ok_or_else(|| error("E_UNBOUND", "unknown explicit implementation"))?;
            registry
                .alternatives
                .iter()
                .chain(&registry.canonical)
                .find(|c| &c.implementation == id)
                .ok_or_else(|| error("E_IMPL_ID", "explicit implementation is inapplicable"))?
        } else {
            match applicable.as_slice() {
                [] => registry
                    .canonical
                    .as_ref()
                    .ok_or_else(|| error("E_UNBOUND", "no applicable implementation"))?,
                [one] => one,
                _ => return Err(error("E_AMBIGUOUS", "multiple active implementations require explicit selection")),
            }
        };
        if chosen.contract != registry.required {
            return Err(error("E_IMPL_CONTRACT", "selected implementation violates a required contract"));
        }
        Ok(Evidence {
            obligation: registry.obligation.clone(),
            chosen: chosen.clone(),
            dependencies: applicable,
        })
    }
}
