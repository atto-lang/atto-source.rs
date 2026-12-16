//! Incremental compilation v1: content-addressed build keys, a bounded
//! in-memory artifact cache, and reverse-dependency invalidation.
//!
//! Soundness rule: a cache hit is allowed only when every input that can
//! influence the guest artifact is byte-identical. The key therefore covers
//! the compiler version, ABI version, entry path, and for every *supplied*
//! unit its path, package identity and SHA-256 source digest. Every supplied
//! unit counts, not only reachable ones, because `compile_linked` rejects an
//! unreachable unit (E_UNBOUND), so its result depends on the whole input
//! set. Key order is canonical (sorted by path), so the caller's unit order
//! never matters. There are no timestamps, no mtime heuristics and no
//! interface-only early cutoff yet (see docs/incremental-compilation-v1.md).
//!
//! Diagnostics are cached too, so an editor re-checking an unchanged broken
//! graph gets the identical diagnostic without re-running the compiler.
use crate::diag::{Diagnostic, Pos};
use crate::linker::{self, LinkUnit};
use crate::sha256;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type R<T> = Result<T, Diagnostic>;

const KEY_DOMAIN: &[u8] = b"atto-incremental-build-key-v2\0";
const MAX_UNITS: usize = 64;
pub const DEFAULT_CAPACITY: usize = 64;
pub const MAX_CAPACITY: usize = 4096;
/// Limits retained artifact/diagnostic/path payload, not allocator overhead.
pub const DEFAULT_BYTE_BUDGET: usize = 16 * 1024 * 1024;
pub const MAX_BYTE_BUDGET: usize = 64 * 1024 * 1024;

fn err(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Pos::default(), code, message)
}

/// 32-byte content-addressed identity of one build request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BuildKey(pub [u8; 32]);

impl BuildKey {
    pub fn hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for &b in &self.0 {
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
        out
    }
}

/// Import graph of the supplied units, keyed by canonical path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportGraph {
    pub edges: BTreeMap<String, Vec<String>>,
}

impl ImportGraph {
    pub fn build(units: &[LinkUnit<'_>]) -> R<Self> {
        if units.is_empty() || units.len() > MAX_UNITS {
            return Err(err("E_SOURCE_LIMIT", "invalid incremental source-unit count"));
        }
        let mut edges = BTreeMap::new();
        for unit in units {
            if unit.source.len() > crate::SOURCE_CAP {
                return Err(err("E_SOURCE_LIMIT", "source unit exceeds browser source limit"));
            }
            let imports = linker::import_paths(unit.source, unit.path)?;
            if edges.insert(unit.path.to_string(), imports).is_some() {
                return Err(err("E_DUPLICATE", "duplicate canonical source file path"));
            }
        }
        Ok(ImportGraph { edges })
    }

    /// Units reachable from `entry` (inclusive), in sorted order.
    pub fn reachable(&self, entry: &str) -> R<BTreeSet<String>> {
        if !self.edges.contains_key(entry) {
            return Err(err("E_UNBOUND", "entry file does not exist in the supplied source graph"));
        }
        let mut seen = BTreeSet::new();
        let mut pending = vec![entry.to_string()];
        while let Some(path) = pending.pop() {
            if !seen.insert(path.clone()) {
                continue;
            }
            if let Some(next) = self.edges.get(&path) {
                pending.extend(next.iter().cloned());
            }
        }
        Ok(seen)
    }

    /// `changed` plus every unit that transitively imports a changed unit.
    /// This is the set whose diagnostics/artifacts an editor must refresh.
    pub fn affected_by(&self, changed: &BTreeSet<String>) -> BTreeSet<String> {
        let mut reverse: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (from, tos) in &self.edges {
            for to in tos {
                reverse.entry(to.as_str()).or_default().push(from.as_str());
            }
        }
        let mut out = BTreeSet::new();
        let mut pending: Vec<String> = changed.iter().cloned().collect();
        while let Some(path) = pending.pop() {
            if !out.insert(path.clone()) {
                continue;
            }
            if let Some(importers) = reverse.get(path.as_str()) {
                pending.extend(importers.iter().map(|s| s.to_string()));
            }
        }
        out
    }
}

/// Editor-only refresh planning. Retains both old and new graph edges across
/// an edit, including removed and rebound dependencies. Not a semantic cache
/// authorization: compile_linked still validates the entire supplied graph.
#[cfg(not(target_arch = "wasm32"))]
use crate::left_right_metadata::{Store, Snapshot, Publish, Step};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

/// Read-only receipt of the last admitted editor inventory. Not a semantic
/// cache authorization; failed parsing can still increase parsed_units().
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshMetadata {
    pub generation: u64,
    pub units: u64,
    pub changed: u64,
    pub affected: u64,
    pub edges: u64,
}
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct RefreshObservation(Arc<Store<3>>);
#[cfg(not(target_arch = "wasm32"))]
impl RefreshObservation {
    /// Slots 0/1 are reader slots; slot 2 is private to the planner.
    pub fn read(&self, slot: usize) -> Option<RefreshMetadata> {
        if slot >= 2 { return None; }
        let token = self.0.read(slot)?;
        Some(RefreshMetadata {
            generation: token.revision(), units: token.lookup(1).unwrap_or(0),
            changed: token.lookup(2).unwrap_or(0), affected: token.lookup(3).unwrap_or(0),
            edges: token.lookup(4).unwrap_or(0),
        })
    }
    fn prepare(&self) -> R<Snapshot> {
        if !matches!(self.0.step(), Step::Idle | Step::Repaired) {
            return Err(err("E_CACHE", "refresh observation repair pending"));
        }
        let token = self.0.read(2).ok_or_else(||err("E_CACHE","refresh observation ticket exhausted"))?;
        if token.revision() == u64::MAX { return Err(err("E_CACHE","refresh observation revision exhausted")); }
        Ok(token)
    }
}
#[derive(Default)]
pub struct RefreshPlanner {
    graph: ImportGraph,
    digests: BTreeMap<String, [u8; 32]>,
    parsed_units: u64,
    #[cfg(not(target_arch = "wasm32"))]
    observation: Option<RefreshObservation>,
}

impl RefreshPlanner {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn observed() -> (Self, RefreshObservation) {
        let reader = RefreshObservation(Arc::new(Store::new(0, [(0,0);4]).expect("valid initial table")));
        (Self { observation: Some(reader.clone()), ..Self::default() }, reader)
    }
    /// A failed graph admission does not commit the next snapshot. Missing
    /// dependencies are retained as edges for negative-lookup refresh.
    pub fn update(&mut self, units: &[LinkUnit<'_>]) -> R<BTreeSet<String>> {
        // An empty editor inventory is a valid deletion, not a compile request.
        // Stage every edge and digest before publishing the next snapshot.
        if units.len() > MAX_UNITS {
            return Err(err("E_SOURCE_LIMIT", "invalid incremental source-unit count"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let token = self.observation.as_ref().map(RefreshObservation::prepare).transpose()?;
        let mut next = ImportGraph::default();
        let mut digests = BTreeMap::new();
        for unit in units {
            if unit.source.len() > crate::SOURCE_CAP {
                return Err(err("E_SOURCE_LIMIT", "source unit exceeds browser source limit"));
            }
            let mut identity = Vec::new();
            push_field(&mut identity, unit.package.as_bytes());
            push_field(&mut identity, &sha256::sha256(unit.source.as_bytes()));
            let digest = sha256::sha256(&identity);
            let path = unit.path.to_string();
            // Duplicate admission remains mandatory even for a warm inventory.
            // Parse first, as the existing graph builder does, to preserve errors.
            let imports = match (self.digests.get(&path), self.graph.edges.get(&path)) {
                (Some(old), Some(edges)) if old == &digest => edges.clone(),
                _ => {
                    self.parsed_units = self.parsed_units.saturating_add(1);
                    linker::import_paths(unit.source, unit.path)?
                }
            };
            if next.edges.insert(path.clone(), imports).is_some() {
                return Err(err("E_DUPLICATE", "duplicate canonical source file path"));
            }
            digests.insert(path, digest);
        }
        let mut changed = BTreeSet::new();
        for (path, digest) in &digests {
            if self.digests.get(path) != Some(digest) {
                changed.insert(path.clone());
            }
        }
        for path in self.digests.keys() {
            if !digests.contains_key(path) {
                changed.insert(path.clone());
            }
        }
        let mut union = self.graph.clone();
        for (path, deps) in &next.edges {
            let edges = union.edges.entry(path.clone()).or_default();
            edges.extend(deps.iter().cloned());
            edges.sort();
            edges.dedup();
        }
        let affected = union.affected_by(&changed);
        #[cfg(not(target_arch = "wasm32"))]
        let table = [(1,next.edges.len() as u64),(2,changed.len() as u64),
            (3,affected.len() as u64),(4,next.edges.values().map(Vec::len).sum::<usize>() as u64)];
        self.graph = next;
        self.digests = digests;
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(reader),Some(token)) = (&self.observation,token) {
            // One exclusive planner writer; prepare completed prior repair.
            assert_eq!(reader.0.publish(&token,table),Publish::Published);
        }
        Ok(affected)
    }

    /// Actual import parser calls, including failed staged refresh attempts.
    pub fn parsed_units(&self) -> u64 { self.parsed_units }
}

fn push_field(buf: &mut Vec<u8>, bytes: &[u8]) {
    buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    buf.extend_from_slice(bytes);
}

/// Compute the build key for `entry` over `units`. Length-prefixed fields
/// make the encoding injective (no path/source concatenation ambiguity).
pub fn build_key(entry: &str, units: &[LinkUnit<'_>]) -> R<BuildKey> {
    let graph = ImportGraph::build(units)?;
    graph.reachable(entry)?;
    Ok(encode_build_key(entry, units))
}

// Only called with a unique, bounded inventory containing the entry.
// The public API and cache misses still run the original graph validator.
fn encode_build_key(entry: &str, units: &[LinkUnit<'_>]) -> BuildKey {
    let by_path: BTreeMap<&str, &LinkUnit<'_>> = units.iter().map(|u| (u.path, u)).collect();
    let mut buf = Vec::with_capacity(256);
    buf.extend_from_slice(KEY_DOMAIN);
    push_field(&mut buf, crate::COMPILER_VERSION.as_bytes());
    push_field(&mut buf, &crate::ABI_VERSION.to_le_bytes());
    push_field(&mut buf, match crate::library::target_os() {
        crate::library::TargetOs::Posix => b"posix",
        crate::library::TargetOs::Windows => b"windows",
    });
    push_field(&mut buf, entry.as_bytes());
    push_field(&mut buf, &(by_path.len() as u64).to_le_bytes());
    for (path, unit) in &by_path {
        push_field(&mut buf, path.as_bytes());
        push_field(&mut buf, unit.package.as_bytes());
        push_field(&mut buf, &sha256::sha256(unit.source.as_bytes()));
    }
    BuildKey(sha256::sha256(&buf))
}

// Reject ambiguous inventories before constructing the canonical key.
// On invalid shape, bypass the cache and use cold linker diagnostic precedence.
fn has_keyable_inventory(entry: &str, units: &[LinkUnit<'_>]) -> bool {
    if units.is_empty() || units.len() > MAX_UNITS {
        return false;
    }
    let mut paths = BTreeSet::new();
    units.iter().all(|unit| {
        unit.source.len() <= crate::SOURCE_CAP && paths.insert(unit.path)
    }) && paths.contains(entry)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

type CachedBuild = (Vec<String>, R<Vec<u8>>, usize);

/// Bounded FIFO cache of compiled guest artifacts and diagnostics.
pub struct IncrementalCompiler {
    capacity: usize,
    byte_budget: usize,
    retained_bytes: usize,
    entries: BTreeMap<BuildKey, CachedBuild>,
    order: VecDeque<BuildKey>,
    last_digests: BTreeMap<String, [u8; 32]>,
    stats: CacheStats,
    graph_validations: u64,
}

impl Default for IncrementalCompiler {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY).expect("default capacity is valid")
    }
}

impl IncrementalCompiler {
    pub fn with_capacity(capacity: usize) -> R<Self> {
        Self::with_limits(capacity, DEFAULT_BYTE_BUDGET)
    }

    pub fn with_limits(capacity: usize, byte_budget: usize) -> R<Self> {
        if byte_budget == 0 || byte_budget > MAX_BYTE_BUDGET {
            return Err(err("E_CACHE", "invalid incremental cache byte budget"));
        }
        if capacity == 0 || capacity > MAX_CAPACITY {
            return Err(err("E_CACHE", "incremental cache capacity must be in [1, 4096]"));
        }
        Ok(IncrementalCompiler {
            capacity,
            byte_budget,
            retained_bytes: 0,
            entries: BTreeMap::new(),
            order: VecDeque::new(),
            last_digests: BTreeMap::new(),
            stats: CacheStats::default(),
            graph_validations: 0,
        })
    }

    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// Count cache inventory/graph admission attempts (not linker-internal parsing).
    pub fn graph_validations(&self) -> u64 {
        self.graph_validations
    }

    /// Accounted retained payload, excluding container/allocator overhead.
    pub fn retained_bytes(&self) -> usize { self.retained_bytes }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Compile through the cache. A hit returns a byte-identical artifact
    /// (or the identical diagnostic) without invoking the compiler.
    pub fn compile(&mut self, entry: &str, units: &[LinkUnit<'_>]) -> R<Vec<u8>> {
        // Snapshot platform configuration once, including concurrent changes
        // to the host's default. Never publish an artifact under a different
        // OS key than the compiler actually used.
        let target = crate::library::target_os();
        crate::library::with_target_os(target, || self.compile_scoped(entry, units))
    }

    fn compile_scoped(&mut self, entry: &str, units: &[LinkUnit<'_>]) -> R<Vec<u8>> {
        // A cached artifact cannot recreate ownership evidence side effects.
        if crate::borrow_export::enabled() {
            return linker::compile_linked(entry, units);
        }
        if !has_keyable_inventory(entry, units) {
            self.graph_validations += 1;
            // The editor graph/key validator is not the semantic compiler.
            // Invalid inventory never gets a cache key or retained result; the
            // cold linker owns exact diagnostic ordering, positions and text.
            return linker::compile_linked(entry, units);
        }
        let key = encode_build_key(entry, units);
        let paths: Vec<String> = units.iter().map(|u| u.path.to_string()).collect();
        if let Some((prior_order, found, _)) = self.entries.get(&key) {
            // The linker may report the first invalid supplied input in
            // caller order. Never serve a diagnostic from another ordering.
            if found.is_ok() || prior_order == &paths {
                self.stats.hits += 1;
                return found.clone();
            }
        }
        // An exact hit is backed by prior full graph admission. A miss,
        // including an order-sensitive diagnostic miss, must validate anew.
        self.graph_validations += 1;
        if ImportGraph::build(units).and_then(|graph| graph.reachable(entry)).is_err() {
            // A graph-only rejection is not a substitute for the canonical
            // linked compiler result. Do not insert an unadmitted cache entry.
            return linker::compile_linked(entry, units);
        }
        if let Some((_, _, bytes)) = self.entries.remove(&key) {
            self.retained_bytes -= bytes;
            self.order.retain(|old| old != &key);
        }
        self.stats.misses += 1;
        let result = linker::compile_linked(entry, units);
        let payload = match &result {
            Ok(artifact) => artifact.len(),
            Err(diagnostic) => diagnostic.message.len().saturating_add(diagnostic.code.len()),
        };
        let cost = paths.iter().fold(payload.saturating_add(32), |total, path| total.saturating_add(path.len()));
        // A valid result larger than the retention budget is still returned;
        // cache admission must not change cold compiler semantics.
        if cost > self.byte_budget { return result; }
        while self.entries.len() >= self.capacity || cost > self.byte_budget - self.retained_bytes {
            let oldest = self.order.pop_front().expect("cache order is nonempty");
            let (_, _, bytes) = self.entries.remove(&oldest).expect("cache order invariant");
            self.retained_bytes -= bytes;
            self.stats.evictions += 1;
        }
        self.entries.insert(key, (paths, result.clone(), cost));
        self.retained_bytes += cost;
        self.order.push_back(key);
        result
    }

    /// Paths whose content differs from the previous call (added files
    /// count as changed; removed files are reported too), then records the
    /// new digests. Pair with `ImportGraph::affected_by` for editor refresh.
    pub fn changed_since_last(&mut self, units: &[LinkUnit<'_>]) -> BTreeSet<String> {
        let now: BTreeMap<String, [u8; 32]> = units
            .iter()
            .map(|u| {
                let mut identity = Vec::new();
                push_field(&mut identity, u.package.as_bytes());
                push_field(&mut identity, u.source.as_bytes());
                (u.path.to_string(), sha256::sha256(&identity))
            })
            .collect();
        let mut changed = BTreeSet::new();
        for (path, digest) in &now {
            if self.last_digests.get(path) != Some(digest) {
                changed.insert(path.clone());
            }
        }
        for path in self.last_digests.keys() {
            if !now.contains_key(path) {
                changed.insert(path.clone());
            }
        }
        self.last_digests = now;
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{with_target_os, TargetOs};
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn observed_refresh_union_rollback_and_detached_lifetime() {
        let (mut planner,reader)=RefreshPlanner::observed();
        let initial=RefreshMetadata{generation:0,units:0,changed:0,affected:0,edges:0};
        assert_eq!(reader.read(0),Some(initial));
        assert!(reader.read(2).is_none());
        let a=LinkUnit{path:"main.atto",package:"p@1",source:"use namespace app; import module Math from \"+math.atto\"; pub fnc main(): int { return Math.double(21); }"};
        let b=LinkUnit{path:"math.atto",package:"p@1",source:"use namespace maths; export pub module Math; define module Math as pub fnc double(int x): int { return x*2; } end"};
        assert_eq!(planner.update(&[a.clone(),b.clone()]).unwrap().len(),2);
        let first=RefreshMetadata{generation:1,units:2,changed:2,affected:2,edges:1};
        assert_eq!(reader.read(0),Some(first));
        let other=reader.clone();
        std::thread::spawn(move||assert_eq!(other.read(1),Some(first))).join().unwrap();
        assert!(planner.update(&[a.clone(),a.clone()]).is_err());
        assert_eq!(reader.read(0),Some(first));
        assert!(planner.update(&[a.clone(),b.clone()]).unwrap().is_empty());
        assert_eq!(reader.read(0),Some(RefreshMetadata{generation:2,units:2,changed:0,affected:0,edges:1}));
        let removed=planner.update(&[a]).unwrap();
        assert_eq!(removed,BTreeSet::from(["math.atto".into(),"main.atto".into()]));
        let last=RefreshMetadata{generation:3,units:1,changed:1,affected:2,edges:1};
        drop(planner);
        assert_eq!(reader.read(1),Some(last));
        println!("RUST_REFRESH_OBSERVATION_PASS");
    }
    #[test]
    fn platform_is_part_of_key_and_scope_restores() {
        let units = [LinkUnit { path: "main.atto", package: "a@1.0.0", source: "pub fnc main(): int { return 42; }" }];
        let a = with_target_os(TargetOs::Posix, || build_key("main.atto", &units).unwrap());
        let b = with_target_os(TargetOs::Windows, || {
            assert_eq!(crate::library::target_os(), TargetOs::Windows);
            assert_eq!(with_target_os(TargetOs::Posix, crate::library::target_os), TargetOs::Posix);
            assert_eq!(crate::library::target_os(), TargetOs::Windows);
            build_key("main.atto", &units).unwrap()
        });
        assert_ne!(a,b);
    }

    #[test]
    fn target_specific_cache_hits_execute_current_target_guest() {
        let units = [LinkUnit { path: "main.atto", package: "a@1.0.0", source: "pub fnc main(): int { return 42; }" }];
        let mut c = IncrementalCompiler::default();
        let a = with_target_os(TargetOs::Posix, || c.compile("main.atto", &units)).unwrap();
        let b = with_target_os(TargetOs::Windows, || c.compile("main.atto", &units)).unwrap();
        // Identical scalar behavior may produce identical bytes, but the target
        // keys must still be distinct and each profile must miss once.
        assert_eq!(a, with_target_os(TargetOs::Posix, || linker::compile_linked("main.atto", &units)).unwrap());
        assert_eq!(b, with_target_os(TargetOs::Windows, || linker::compile_linked("main.atto", &units)).unwrap());
        assert_eq!(with_target_os(TargetOs::Posix, || c.compile("main.atto", &units)).unwrap(),a);
        assert_eq!(with_target_os(TargetOs::Windows, || c.compile("main.atto", &units)).unwrap(),b);
        assert_eq!((c.stats().hits,c.stats().misses),(2,2));
        use std::io::Write;
        use std::process::{Command,Stdio};
        for (bytes,expected) in [(&a,"42"),(&b,"42")] {
            let script="const fs=require('node:fs'),assert=require('node:assert/strict');const b=fs.readFileSync(0);assert.ok(WebAssembly.validate(b));const m=new WebAssembly.Module(b);assert.deepEqual(WebAssembly.Module.imports(m),[]);const i=new WebAssembly.Instance(m,{});assert.equal(i.exports.main(),BigInt(process.argv[1]));console.log('INCREMENTAL_TARGET_GUEST|result='+process.argv[1])";
            let mut child=Command::new("node").args(["-e",script,expected]).stdin(Stdio::piped()).spawn().unwrap();
            child.stdin.take().unwrap().write_all(bytes).unwrap();
            assert!(child.wait().unwrap().success());
        }
    }

    #[test]
    fn target_scoped_edit_and_revert_cache_hits_execute_guests() {
        use crate::linker::compile_linked;
        use std::io::Write;
        use std::process::{Command, Stdio};

        const MAIN: &str = r#"
        use namespace web;
        import module Orders from "+lib/orders.atto";
        pub fnc main(): int { return Orders.total(21); }
        "#;
        const ORDERS: &str = r#"
        use namespace sales;
        import module Math from "./math.atto";
        export pub module Orders;
        define module Orders as
            pub fnc total(int x): int { return Math.double(x); }
        end
        "#;
        const MATH: &str = r#"
        use namespace maths;
        export pub module Math;
        define module Math as
            pub fnc double(int x): int { return x * 2; }
        end
        "#;
        const MATH_TRIPLE: &str = r#"
        use namespace maths;
        export pub module Math;
        define module Math as
            pub fnc double(int x): int { return x * 3; }
        end
        "#;
        fn graph3(math: &str) -> [LinkUnit<'_>; 3] {
            [
                LinkUnit { path: "src/main.atto", package: "acme@1.0.0", source: MAIN },
                LinkUnit { path: "lib/orders.atto", package: "acme@1.0.0", source: ORDERS },
                LinkUnit { path: "lib/math.atto", package: "acme@1.0.0", source: math },
            ]
        }

        fn execute(bytes: &[u8], expected: &str) {
            let script = r#"const fs=require('node:fs'),assert=require('node:assert/strict');
    const bytes=fs.readFileSync(0);
    assert.ok(WebAssembly.validate(bytes));
    const module=new WebAssembly.Module(bytes);
    assert.deepEqual(WebAssembly.Module.imports(module),[]);
    const instance=new WebAssembly.Instance(module,{});
    assert.equal(instance.exports.main(),BigInt(process.argv[1]));"#;
            let mut child = Command::new("node")
                .args(["-e", script, expected])
                .stdin(Stdio::piped())
                .spawn()
                .expect("Node is required for real Wasm guest execution");
            child.stdin.take().unwrap().write_all(bytes).unwrap();
            assert!(child.wait().unwrap().success());
        }

        let mut cache = IncrementalCompiler::with_capacity(8).unwrap();
        let mut keys = BTreeSet::new();
        // Cold build and immediate warm hit for each of four distinct keys.
        // Revisit the original source after an edit without discarding the cache.
        for (source, expected, is_revisit) in [
            (MATH, "42", false),
            (MATH_TRIPLE, "63", false),
            (MATH, "42", true),
        ] {
            let units = graph3(source);
            for target in [TargetOs::Posix, TargetOs::Windows] {
                with_target_os(target, || {
                    let key = build_key("src/main.atto", &units).unwrap();
                    assert_eq!(keys.insert(key), !is_revisit);
                    let direct = compile_linked("src/main.atto", &units).unwrap();
                    let before = cache.stats();
                    let first = cache.compile("src/main.atto", &units).unwrap();
                    let second = cache.compile("src/main.atto", &units).unwrap();
                    assert_eq!(first, direct);
                    assert_eq!(second, direct);
                    let after = cache.stats();
                    assert_eq!(after.misses - before.misses, if is_revisit { 0 } else { 1 });
                    assert_eq!(after.hits - before.hits, if is_revisit { 2 } else { 1 });
                    execute(&first, expected);
                    execute(&second, expected);
                });
            }
        }
        assert_eq!(keys.len(), 4);
        assert_eq!((cache.stats().hits, cache.stats().misses, cache.stats().evictions), (8, 4, 0));
        assert_eq!(cache.graph_validations(), 4);
        println!("INCREMENTAL_TARGET_EDIT_PASS hits=8 misses=4 guests=12");
    }
}
