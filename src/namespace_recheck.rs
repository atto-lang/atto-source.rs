//! Explicit edition-tagged recheck planning over resolver/checked facts.
//! Not a checked-cache admission API. No lexer-only ABI inference: a missing
//! checked interface conservatively uses the entire source digest.
use crate::{Diagnostic, Pos, lexer, namespace::{self, NamespaceModeV2}};
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, path::Path};

const MAX_UNITS: usize = 1024;
const MAX_IMPORTS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edition { V2, ProposedV3 }
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnitId { package: String, path: String }
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope { File(String), Named(Vec<String>), Folder(Vec<String>) }
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ScopeKey { edition: Edition, package: String, scope: Scope }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitFacts {
    id: UnitId, scope: ScopeKey, source_digest: String, interface: Interface,
    imports: BTreeSet<UnitId>,
    binding_digest: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Interface { Checked(String), ConservativeSource(String) }
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub reparse: BTreeSet<UnitId>,
    pub recheck: BTreeSet<UnitId>,
    pub removed: BTreeSet<UnitId>,
    pub affected_scopes: BTreeSet<ScopeKey>,
}
fn bad(message: &str) -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_INCREMENTAL_FACTS", message)
}
impl UnitId {
    /// The package instance must be supplied by the trusted resolver.
    pub fn new(package: &str, path: &str) -> Result<Self, Diagnostic> {
        if package.is_empty() || package.len()>512 || package.chars().any(char::is_control)
            || !crate::linker::path_ok(path)
            || path.rsplit('/').next().is_none_or(|name| name.len() <= 5) {
            return Err(bad("invalid package instance or logical unit identity"));
        }
        Ok(Self { package: package.into(), path: path.into() })
    }
}
impl UnitFacts {
    /// checked_interface is a complete compiler-issued interface fingerprint
    /// including ABI, ownership/effects and public contracts. Imports are
    /// canonical resolved provider units (including negative lookups), NOT
    /// lexical paths. Caller is responsible for completeness and provenance.
    pub fn from_resolved(id: UnitId, source: &str, edition: Edition,
                         package_root: Option<&str>, checked_interface: Option<&str>,
                         imports: Vec<UnitId>) -> Result<Self, Diagnostic> {
        Self::from_resolved_with_bindings(id, source, edition, package_root,
            checked_interface, imports, None)
    }

    /// A checked binding digest covers canonical selector-to-declaration
    /// mappings, visibility/negative lookup facts and resolver/profile context,
    /// not merely the set of provider files. It is supplied by the trusted
    /// resolver; this planner does not authenticate it or authorize reuse.
    /// Without a digest, units with provider edges conservatively recheck
    /// on every plan, including exact source hits.
    pub fn from_resolved_with_bindings(id: UnitId, source: &str, edition: Edition,
                         package_root: Option<&str>, checked_interface: Option<&str>,
                         imports: Vec<UnitId>, binding_digest: Option<&str>) -> Result<Self, Diagnostic> {
        if source.len()>crate::SOURCE_CAP || imports.len()>MAX_IMPORTS {
            return Err(bad("incremental facts exceed bound"));
        }
        if checked_interface.is_some_and(|s| s.len()!=64 ||
            !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
            return Err(bad("invalid checked interface digest"));
        }
        if binding_digest.is_some_and(|s| s.len()!=64 ||
            !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
            return Err(bad("invalid checked binding digest"));
        }
        let tokens = lexer::lex(source)?;
        let path = Some(Path::new(&id.path));
        let mode = match edition {
            Edition::V2 => namespace::resolve_mode_v2(&tokens, path)?,
            Edition::ProposedV3 => namespace::resolve_mode_v3(&tokens, path, package_root)?,
        };
        let scope = match mode {
            NamespaceModeV2::File => Scope::File(id.path.clone()),
            NamespaceModeV2::Named(n) => Scope::Named(n),
            NamespaceModeV2::Folder(n) => Scope::Folder(n),
        };
        let scope = ScopeKey { edition, package: id.package.clone(), scope };
        let source_digest = crate::sha256::hex_digest(source.as_bytes());
        let interface = match checked_interface {
            Some(s) => Interface::Checked(s.into()),
            None => Interface::ConservativeSource(source_digest.clone()),
        };
        Ok(Self { id, scope, source_digest, interface, imports: imports.into_iter().collect(), binding_digest: binding_digest.map(str::to_owned) })
    }
    pub fn id(&self) -> &UnitId { &self.id }
    pub fn scope(&self) -> &ScopeKey { &self.scope }
}
fn index(units: &[UnitFacts]) -> Result<BTreeMap<&UnitId,&UnitFacts>, Diagnostic> {
    if units.len()>MAX_UNITS { return Err(bad("too many units")); }
    let mut out=BTreeMap::new();
    for u in units {
        if out.insert(&u.id,u).is_some() { return Err(bad("duplicate unit identity")); }
    }
    Ok(out)
}
/// Conservative transitive closure over old AND new resolved edges and shared
/// scope memberships. A source-only edit with an unchanged checked interface
/// does not fan out. Affected peers/importers are propagated conservatively;
/// portable-public-surface early cutoff needs independently checked facts.
pub fn plan(previous: &[UnitFacts], current: &[UnitFacts]) -> Result<Plan, Diagnostic> {
    let before=index(previous)?;
    let after=index(current)?;
    let mut result=Plan::default();
    let mut roots=BTreeSet::new();
    let mut reverse:BTreeMap<UnitId,BTreeSet<UnitId>>=BTreeMap::new();
    let mut members:BTreeMap<ScopeKey,BTreeSet<UnitId>>=BTreeMap::new();
    let mut scopes:BTreeMap<UnitId,BTreeSet<ScopeKey>>=BTreeMap::new();
    for u in previous.iter().chain(current) {
        for dep in &u.imports { reverse.entry(dep.clone()).or_default().insert(u.id.clone()); }
        members.entry(u.scope.clone()).or_default().insert(u.id.clone());
        scopes.entry(u.id.clone()).or_default().insert(u.scope.clone());
    }
    for (id,u) in &after {
        match before.get(id) {
            None => { result.reparse.insert((*id).clone()); roots.insert((*id).clone()); }
            Some(old) => {
                if old.source_digest!=u.source_digest { result.reparse.insert((*id).clone()); }
                if old.scope!=u.scope || old.interface!=u.interface || old.imports!=u.imports
                    || old.binding_digest!=u.binding_digest
                    || (u.binding_digest.is_none() && !u.imports.is_empty()) {
                    roots.insert((*id).clone());
                }
            }
        }
    }
    for id in before.keys() {
        if !after.contains_key(id) { result.removed.insert((*id).clone()); roots.insert((*id).clone()); }
    }
    let mut seen=roots.clone();
    let mut queue:VecDeque<_>=roots.into_iter().collect();
    let mut expanded=BTreeSet::new();
    while let Some(id)=queue.pop_front() {
        for consumer in reverse.get(&id).into_iter().flatten() {
            if seen.insert(consumer.clone()) { queue.push_back(consumer.clone()); }
        }
        for scope in scopes.get(&id).into_iter().flatten() {
            if expanded.insert(scope.clone()) {
                result.affected_scopes.insert(scope.clone());
                for peer in members.get(scope).into_iter().flatten() {
                    if seen.insert(peer.clone()) { queue.push_back(peer.clone()); }
                }
            }
        }
    }
    result.recheck.extend(result.reparse.iter().cloned());
    result.recheck.extend(seen.into_iter().filter(|id| after.contains_key(id)));
    for id in &result.recheck {
        result.affected_scopes.insert(after[id].scope.clone());
    }
    Ok(result)
}
