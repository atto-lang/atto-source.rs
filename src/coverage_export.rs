//! Opt-in compiler-native coverage instrumentation (`attoc --coverage=full`).
//!
//! The checker allocates one *site* per coverage obligation it can see while
//! checking a body and inserts a saturating counter increment in the typed IR:
//!
//! ```text
//! g = g < 4294967295 ? g + 1 : g      // TStmt::GlobalSet over a private i64 global
//! ```
//!
//! Counters are ordinary mutable Wasm globals appended after the actor-state
//! globals and exported as `__atto_cov_<ordinal>`. No imports, no memory, no
//! allocation, no host calls on the hot path; a build without the flag
//! contains none of this. The host collector reads the exported globals after
//! the run (atto-coverage.rs `runner/`), and `u32::MAX` means saturated.
//!
//! Sites (map format `atto-coverage` v1, `docs/architecture.md` there):
//!
//! | kind       | obligation                                                  |
//! |------------|-------------------------------------------------------------|
//! | `function` | body entered                                                |
//! | `region`   | statement executed (same (fn, line, col) as AttoIndex sites) |
//! | `branch`   | each if/elif/else arm, including the implicit empty else    |
//! | `error`    | `throw` / `raise` executed; `catch` body entered; `recover` entered |
//! | `cleanup`  | `defer` / `finally` body entered                            |
//!
//! Semantic IDs: exact qualified function and statement keys for common
//! obligations; coverage-only events use a disjoint /coverage/ namespace.
//! Ordinals are exact-build identities, never cross-revision hit identities.
//!
//! An actor program runs one Wasm instance per actor, each with its own
//! counters: the host must add them up across all instances.
//!
//! Not instrumented, and not listed in the map: implicit `?` propagation edges,
//! short-circuit conditions (MC/DC) and loop-not-entered outcomes. Programs
//! with tasks are refused.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::diag::Pos;

pub const MAX: i64 = u32::MAX as i64;
const MAX_SITES: usize = 1_000_000;

// Reserve space for the physical global prefix as well as the logical slot.
fn reserved_slot(base: u32, ordinal: usize, limit: usize) -> Option<u32> {
    if ordinal >= limit { return None; }
    let slot = base.checked_add(u32::try_from(ordinal).ok()?)?;
    slot.checked_add(2)?;
    Some(slot)
}

#[derive(Clone, Debug)]
pub struct Site {
    pub func: String,
    pub function_index: u32,
    pub event: usize,
    pub statement: Option<usize>,
    /// Shared guard ordinal for branch-arm probes: semantic id `<fn>/g<n>`
    /// (atto.tool-hooks.v1, branch.arm). `None` for every other obligation.
    pub guard: Option<u32>,
    pub kind: &'static str,
    pub detail: String,
    pub pos: Pos,
}

#[derive(Default)]
struct State {
    unit: String,
    site_getters: bool,
    base: u32,
    sites: Vec<Site>,
    emitted: Option<Vec<usize>>,
    by_key: BTreeMap<(u32, String, usize), u32>,
    invalid: bool,
    /// Set only by the one emission path that keeps every probe.
    admitted: bool,
    body_event_counts: BTreeMap<(u32, String), usize>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn begin(unit: &str) {
    begin_with_site_getters(unit, false);
}

/// Experimental distinct read-only full-site profile; legacy is the default.
pub fn begin_with_site_getters(unit: &str, site_getters: bool) {
    STATE.with(|s| *s.borrow_mut() = Some(State { unit: unit.to_string(), site_getters, ..State::default() }));
}

pub(crate) fn site_getters() -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.site_getters))
}

pub fn enabled() -> bool { STATE.with(|s| s.borrow().is_some()) }

pub(crate) fn admit() { STATE.with(|s| if let Some(st) = s.borrow_mut().as_mut() { st.admitted = true; }); }

pub(crate) fn admitted() -> bool { STATE.with(|s| s.borrow().as_ref().is_some_and(|st| st.admitted)) }

/// Called once per check, after actor-state globals are allocated.
pub(crate) fn set_base(base: u32) {
    STATE.with(|s| if let Some(st) = s.borrow_mut().as_mut() {
        st.base = base;
        st.sites.clear();
        st.by_key.clear();
        st.invalid = false;
        st.admitted = false;
        st.body_event_counts.clear();
        st.emitted = None;
    });
}

/// Number of counter globals to append after the actor-state globals.
pub(crate) fn count() -> u32 { STATE.with(|s| s.borrow().as_ref().map_or(0, |st| st.sites.len() as u32)) }

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

/// Region probes must name a static statement; coverage-only events have
/// a separate identity domain. Error probes may represent either form.
fn valid_site_kind(kind: &str, statement: Option<usize>) -> bool {
    match kind {
        "function" | "branch" | "cleanup" => statement.is_none(),
        "region" => statement.is_some(),
        "error" => true,
        _ => false,
    }
}

/// The final successful visit of a checked body must have the same event
/// inventory length as an earlier visit. A shorter retry may otherwise retain
/// orphaned counters; a longer retry may silently change the map.
pub(crate) fn finish_body(index: u32, func: &str, event_count: usize) {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        if let Some(st) = b.as_mut() {
            st.emitted = None;
            let key = (index, func.to_string());
            if let Some(old) = st.body_event_counts.insert(key, event_count) {
                if old != event_count { st.invalid = true; }
            }
        }
    });
}

fn semantic_id(unit: &str, s: &Site) -> String {
    if s.kind == "function" { return format!("{unit}::{}", s.func); }
    if let Some(ordinal) = s.statement {
        return format!("{unit}::{}", crate::index_export::site_key(&s.func, ordinal));
    }
    if let Some(g) = s.guard { return format!("{unit}::{}/g{g}", s.func); }
    format!("{unit}::{}/coverage/{}", s.func, s.event)
}

fn canonical_functions(sites: &[Site]) -> BTreeMap<(u32, String), String> {
    let mut counts = BTreeMap::<String, usize>::new();
    let mut names = BTreeMap::new();
    for s in sites {
        if names.insert((s.function_index, s.func.clone()), s.func.clone()).is_none() {
            *counts.entry(s.func.clone()).or_default() += 1;
        }
    }
    for ((index, base), name) in names.iter_mut() {
        *name = crate::index_export::checked_function_key(base, *index, counts[base] > 1);
    }
    names
}

/// Map temporary checker ordinals to canonical physical global ordinals.
/// All coverage globals are identical zero-initialized i64 cells.
pub(crate) fn emission_plan(global_count: usize) -> Option<(u32, Vec<u32>)> {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        st.emitted = None;
        if st.invalid || st.sites.is_empty() || st.sites.len() > MAX_SITES ||
            reserved_slot(st.base, st.sites.len()-1, MAX_SITES).is_none() ||
            (st.base as usize).checked_add(st.sites.len()) != Some(global_count) {
            return None;
        }
        let names = canonical_functions(&st.sites);
        let ids: Vec<_> = st.sites.iter().map(|s| {
            let mut resolved = s.clone();
            resolved.func = names[&(s.function_index, s.func.clone())].clone();
            semantic_id(&st.unit, &resolved)
        }).collect();
        if !valid_id(&st.unit) || ids.iter().any(|id| !valid_id(id)) || st.sites.iter().any(|s| !valid_id(&s.func) || !valid_site_kind(s.kind, s.statement) || s.pos.line == 0 || s.pos.col == 0) { return None; }
        let mut order: Vec<_> = (0..ids.len()).collect();
        order.sort_unstable_by(|&a, &b| ids[a].cmp(&ids[b]));
        if order.windows(2).any(|w| ids[w[0]] == ids[w[1]]) { return None; }
        let mut rank = vec![0; order.len()];
        for (i, &old) in order.iter().enumerate() { rank[old] = i as u32; }
        st.emitted = Some(order);
        Some((st.base, rank))
    })
}

/// True for a coverage counter global (never observable program state).
pub(crate) fn is_counter(g: u32) -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| g.checked_sub(st.base).is_some_and(|i| (i as usize) < st.sites.len())))
}

/// Allocate (or reuse, when a body is re-checked) a site; returns its
/// `TProgram::globals` index.
#[allow(clippy::too_many_arguments)]
pub(crate) fn site(index: u32, func: &str, event: usize, statement: Option<usize>, guard: Option<u32>, kind: &'static str, detail: &str, pos: Pos) -> Option<u32> {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        // Any visit after planning invalidates the old snapshot.
        st.emitted = None;
        if st.invalid { return None; }
        let key = (index, func.to_string(), event);
        if let Some(&o) = st.by_key.get(&key) {
            let old = &st.sites[o as usize];
            // Rechecked bodies must not silently alias different obligations.
            if old.kind != kind || old.detail != detail || old.pos != pos || old.statement != statement || old.guard != guard {
                st.invalid = true;
                return None;
            }
            return st.base.checked_add(o);
        }
        let Some(slot) = reserved_slot(st.base, st.sites.len(), MAX_SITES) else {
            st.invalid = true;
            return None;
        };
        let o = st.sites.len() as u32;
        st.sites.push(Site { func: func.to_string(), function_index: index, event, statement, guard, kind, detail: detail.to_string(), pos });
        st.by_key.insert(key, o);
        Some(slot)
    })
}

pub fn finish() -> (String, Vec<Site>) {
    STATE.with(|s| {
        let Some(st) = s.borrow_mut().take() else { return Default::default(); };
        if st.invalid { return (st.unit, Vec::new()); }
        let names = canonical_functions(&st.sites);
        let sites = st.emitted.unwrap_or_default().into_iter().map(|i| {
            let mut site = st.sites[i].clone();
            site.func = names[&(site.function_index, site.func.clone())].clone();
            site
        }).collect();
        (st.unit, sites)
    })
}

/// Check linked coverage claims against the separately collected static facts.
/// This proves metadata consistency of the declared subset, not completeness
/// of the typed obligation inventory or retention of probes in the executable.
pub fn verify_index_sites(unit: &str, sites: &[Site], records: &[crate::index_export::FnRecord]) -> Result<(), &'static str> {
    use std::collections::BTreeSet;
    if !valid_id(unit) || sites.is_empty() { return Err("invalid unit or empty coverage inventory"); }
    let mut counts = BTreeMap::<String, usize>::new();
    let mut bodies = BTreeMap::new();
    for r in records {
        if r.rejected.is_some() || bodies.insert(r.index, r).is_some() {
            return Err("rejected or ambiguous static body");
        }
        *counts.entry(format!("{}/{}", r.qname, r.arity)).or_default() += 1;
    }
    let mut entries = BTreeSet::new();
    let mut referenced = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut statements = BTreeMap::<u32, usize>::new();
    for s in sites {
        let r = bodies.get(&s.function_index).ok_or("coverage body absent from static inventory")?;
        let base = format!("{}/{}", r.qname, r.arity);
        let expected = crate::index_export::checked_function_key(&base, r.index, counts[&base] > 1);
        if s.func != expected || !valid_id(&s.func) {
            return Err("coverage body identity differs from static inventory");
        }
        if !valid_site_kind(s.kind, s.statement) {
            return Err("invalid coverage obligation kind or statement identity");
        }
        referenced.insert(s.function_index);
        if s.kind == "function" {
            if s.statement.is_some() || s.pos != r.pos || !entries.insert(s.function_index) {
                return Err("invalid or duplicate function entry");
            }
        } else if let Some(ordinal) = s.statement {
            if !matches!(s.kind, "region" | "error") ||
                r.ix.sites.get(ordinal).map(|(p, _)| *p) != Some(s.pos) {
                return Err("coverage statement differs from static inventory");
            }
            *statements.entry(s.function_index).or_default() += 1;
        } else if let Some(g) = s.guard {
            // Branch-arm probe keyed by the index guard: same ordinal, same position.
            if s.kind != "branch" || r.ix.guards.get(g as usize).map(|x| x.pos) != Some(s.pos) {
                return Err("coverage branch guard differs from static inventory");
            }
        }
        let id = semantic_id(unit, s);
        if !valid_id(&id) || !ids.insert(id) { return Err("invalid or duplicate semantic identity"); }
    }
    if !referenced.is_subset(&entries) { return Err("instrumented body has no function entry"); }
    // Completeness: semantic ids are unique, so equal counts mean every indexed
    // statement has its probe. A missing one must fail, not read as covered.
    for (index, r) in &bodies {
        if !entries.contains(index) { return Err("static body has no function entry probe"); }
        if statements.get(index).copied().unwrap_or(0) != r.ix.sites.len() {
            return Err("static statement has no coverage probe");
        }
    }
    Ok(())
}

fn esc(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub struct MapContext<'a> {
    pub source_tree: &'a str,
    pub artifact_sha256: &'a str,
    pub compiler_sha256: &'a str,
    pub config_sha256: &'a str,
    pub static_manifest_sha256: Option<&'a str>,
    pub target: &'a str,
}

/// atto-coverage map v1 JSON (dense site order = counter ordinal).
pub fn map_json(unit: &str, sites: &[Site], ctx: &MapContext<'_>) -> String {
    let mut out = String::new();
    out.push_str("{\"version\":1,\"build\":{");
    out.push_str(&format!("\"source_tree\":{},\"artifact_sha256\":{},\"compiler_sha256\":{},\"config_sha256\":{},",
        esc(ctx.source_tree), esc(ctx.artifact_sha256), esc(ctx.compiler_sha256), esc(ctx.config_sha256)));
    if let Some(m) = ctx.static_manifest_sha256 { out.push_str(&format!("\"static_manifest_sha256\":{},", esc(m))); }
    out.push_str(&format!("\"backend\":\"atto-source.rs\",\"target\":{}}},\"sites\":[", esc(ctx.target)));
    for (i, s) in sites.iter().enumerate() {
        if i > 0 { out.push(','); }
        let id = semantic_id(unit, s);
        out.push_str(&format!("{{\"semantic_id\":{},\"kind\":{},\"symbol\":{},\"file\":{},\"line\":{},\"column\":{}}}",
            esc(&id), esc(s.kind), esc(&s.func), esc(unit), s.pos.line.max(1), s.pos.col.max(1)));
    }
    out.push_str("]}\n");
    out
}

/// AttoIndex facts-v1 single-unit manifest, not a digest of the JSONL file.
/// Matches the collector's compact JSON unit fingerprint and manifest shape.
/// The caller must use the same logical path and facts header values.
pub fn single_unit_manifest_sha256(unit: &str, source: &str, version: &str, git: Option<&str>) -> Option<String> {
    // Match AttoIndex's canonical, workspace-relative facts-v1 unit grammar.
    // The standalone coverage map need not bind a static manifest.
    if unit.is_empty() || unit.contains(':') || unit.contains('\\') ||
        unit.chars().any(char::is_control) ||
        unit.split('/').any(|p| p.is_empty() || p == "." || p == "..") ||
        source.len() != 64 || !source.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) ||
        version.trim().is_empty() || version.chars().any(char::is_control) ||
        git.is_some_and(|g| g.len() != 40 || !g.bytes().all(|b| b.is_ascii_hexdigit())) {
        return None;
    }
    let fields = format!("[{},\"atto-source.rs\",{},{},\"atto-index-facts-v1\",\"accepted\"]",
        esc(source), esc(version), git.map(esc).unwrap_or_else(|| "null".into()));
    let fingerprint = crate::sha256::hex_digest(fields.as_bytes());
    let manifest = format!("{{\"config\":\"atto-index-facts-v1\",\"units\":[[{},{}]]}}",
        esc(unit), esc(&fingerprint));
    Some(crate::sha256::hex_digest(manifest.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn getter_mode_does_not_leak_across_builds() {
        begin_with_site_getters("src/test.atto", true);
        assert!(site_getters());
        set_base(0);
        assert!(site_getters());
        finish();
        assert!(!site_getters());
        begin("src/test.atto");
        assert!(!site_getters());
        finish();
    }
    #[test]
    fn canonical_rank_and_map_order_agree() {
        begin("src/test.atto");
        set_base(2);
        let pos = |line| Pos { line, col: 1 };
        assert_eq!(site(0, "f/0", 1, Some(0), None, "region", "", pos(2)), Some(2));
        assert_eq!(site(0, "f/0", 2, None, None, "branch", "", pos(10)), Some(3));
        assert_eq!(site(0, "f/0", 0, None, None, "function", "", pos(1)), Some(4));
        assert!(emission_plan(4).is_none());
        assert_eq!(emission_plan(5), Some((2, vec![2, 1, 0])));
        let (unit, sites) = finish();
        let ids: Vec<_> = sites.iter().map(|s| semantic_id(&unit, s)).collect();
        assert_eq!(ids, vec!["src/test.atto::f/0", "src/test.atto::f/0/coverage/2", "src/test.atto::f/0/site/0"]);
    }
    #[test]
    fn same_span_and_overloads_do_not_alias() {
        begin("src/x.atto");
        set_base(0);
        let p = Pos { line: 1, col: 1 };
        for index in [0, 1] {
            site(index, "f/1", 0, None, None, "function", "", p);
            site(index, "f/1", 1, Some(0), None, "region", "", p);
            site(index, "f/1", 2, Some(1), None, "error", "", p);
            site(index, "f/1", 3, None, None, "cleanup", "defer", p);
        }
        assert!(emission_plan(8).is_some());
        let (unit, sites) = finish();
        let ids: Vec<_> = sites.iter().map(|s| semantic_id(&unit, s)).collect();
        assert_eq!(ids.len(), 8);
        for i in [0, 1] {
            for suffix in ["", "/site/0", "/site/1", "/coverage/3"] {
                assert!(ids.contains(&format!("src/x.atto::f/1~{i}{suffix}")));
            }
        }
    }
    #[test]
    fn inconsistent_recheck_fails_closed() {
        begin("src/x.atto");
        set_base(0);
        let p = Pos { line: 1, col: 1 };
        site(0, "f/0", 0, None, None, "function", "", p);
        site(0, "f/0", 0, Some(0), None, "region", "", p);
        assert!(emission_plan(1).is_none());
        assert!(finish().1.is_empty());
    }
    #[test]
    fn changed_recheck_length_fails_closed() {
        for count in [1, 3] {
            begin("src/x.atto");
            set_base(0);
            let p = Pos { line: 1, col: 1 };
            site(0, "f/0", 0, None, None, "function", "", p);
            site(0, "f/0", 1, Some(0), None, "region", "", p);
            finish_body(0, "f/0", 2);
            finish_body(0, "f/0", count);
            assert!(emission_plan(2).is_none());
            assert!(finish().1.is_empty());
        }
    }
    #[test]
    fn equal_recheck_length_retains_counter_order() {
        begin("src/x.atto");
        set_base(0);
        let p = Pos { line: 1, col: 1 };
        for _ in 0..2 {
            assert_eq!(site(0, "f/0", 0, None, None, "function", "", p), Some(0));
            assert_eq!(site(0, "f/0", 1, Some(0), None, "region", "", p), Some(1));
            finish_body(0, "f/0", 2);
        }
        assert_eq!(emission_plan(2), Some((0, vec![0, 1])));
        assert_eq!(finish().1.len(), 2);
    }
    #[test]
    fn invalid_standalone_identity_does_not_emit_map() {
        for unit in ["", "bad\nunit"] {
            begin(unit);
            set_base(0);
            site(0, "f/0", 0, None, None, "function", "", Pos { line: 1, col: 1 });
            assert!(emission_plan(1).is_none());
            assert!(finish().1.is_empty());
        }
        begin("src/x.atto");
        set_base(0);
        site(0, "f/0", 0, None, None, "function", "", Pos { line: 0, col: 0 });
        assert!(emission_plan(1).is_none());
        assert!(finish().1.is_empty());
    }
    #[test]
    fn invalid_site_kind_or_statement_rejects_standalone_map() {
        let p = Pos { line: 1, col: 1 };
        for (kind, statement) in [("region", None), ("unknown", None), ("cleanup", Some(0)), ("branch", Some(0))] {
            begin("src/x.atto");
            set_base(0);
            site(0, "f/0", 0, None, None, "function", "", p);
            site(0, "f/0", 1, statement, None, kind, "", p);
            assert!(emission_plan(2).is_none());
            assert!(finish().1.is_empty());
        }
    }
    #[test]
    fn no_emission_no_map() {
        begin("src/test.atto");
        set_base(0);
        site(0, "f/0", 0, None, None, "function", "", Pos { line: 1, col: 1 });
        assert!(finish().1.is_empty());
        assert!(emission_plan(0).is_none());
    }
    #[test]
    fn paired_index_records_reject_misattribution() {
        use crate::index_export::{FnIx, FnRecord};
        let entry = Pos { line: 1, col: 1 };
        let stmt = Pos { line: 2, col: 3 };
        let record = |index| {
            let mut ix = FnIx::new();
            ix.site(stmt);
            FnRecord { index, qname: "f".into(), arity: 1, owner: "top".into(), pos: entry,
                ret: "int".into(), suspends: false, rejected: None, ix }
        };
        let records = vec![record(0), record(1)];
        begin("src/x.atto");
        set_base(0);
        for index in [0, 1] {
            site(index, "f/1", 0, None, None, "function", "", entry);
            site(index, "f/1", 1, Some(0), None, "region", "", stmt);
        }
        assert!(emission_plan(4).is_some());
        let (unit, sites) = finish();
        assert!(verify_index_sites(&unit, &sites, &records).is_ok());
        assert!(verify_index_sites(&unit, &sites, &records[..1]).is_err());
        assert!(verify_index_sites(&unit, &sites[1..], &records).is_err());
        let mut wrong = sites.clone();
        wrong[1].statement = Some(1);
        assert!(verify_index_sites(&unit, &wrong, &records).is_err());
        wrong = sites.clone();
        wrong[1].pos = entry;
        assert!(verify_index_sites(&unit, &wrong, &records).is_err());
        wrong = sites.clone();
        wrong[1].kind = "cleanup";
        assert!(verify_index_sites(&unit, &wrong, &records).is_err());
        wrong = sites.clone();
        wrong[1].statement = None;
        assert!(verify_index_sites(&unit, &wrong, &records).is_err());
        wrong = sites.clone();
        wrong[1].kind = "unknown";
        wrong[1].statement = None;
        assert!(verify_index_sites(&unit, &wrong, &records).is_err());
        wrong = sites.clone();
        wrong.push(sites[1].clone());
        assert!(verify_index_sites(&unit, &wrong, &records).is_err());
        let mut duplicate = records.clone();
        duplicate.push(records[0].clone());
        assert!(verify_index_sites(&unit, &sites, &duplicate).is_err());
    }
    #[test]
    fn manifest_matches_independent_vectors() {
        let source = "b".repeat(64);
        assert_eq!(single_unit_manifest_sha256("src/é.atto", &source, "0.2.0", None).unwrap(),
            "f755e9037cddcd21096365c3abdf6acf2beaffd4bca3c7e4d0054ecad744c5ac");
        assert_eq!(single_unit_manifest_sha256("src/é.atto", &source, "0.2.0", Some(&"a".repeat(40))).unwrap(),
            "5679aa7d6db7d3e2a274880738214b9eed3f2de1847f73c5b746f40284a78e3f");
        assert!(single_unit_manifest_sha256("src/\n.atto", &source, "0.2.0", None).is_none());
        for unit in ["", "/a.atto", "./a.atto", "src/../a.atto", "src//a.atto",
            "src/a.atto/", "C:/a.atto", "src\\a.atto", "src/a::b.atto"] {
            assert!(single_unit_manifest_sha256(unit, &source, "0.2.0", None).is_none(), "{unit:?}");
        }
        assert!(single_unit_manifest_sha256("src/a.atto", &source, " ", None).is_none());
    }
}

#[cfg(test)]
mod bounded_reservation_tests {
    use super::*;
    #[test]
    fn slot_reservation_obeys_budget_and_physical_prefix() {
        for base in [0,1,2,u32::MAX-3,u32::MAX-2,u32::MAX-1,u32::MAX] {
            for ordinal in 0usize..5 {
                for limit in 0usize..5 {
                    let wide = u64::from(base) + ordinal as u64;
                    let expected = if ordinal < limit && wide+2 <= u64::from(u32::MAX) { Some(wide as u32) } else { None };
                    assert_eq!(reserved_slot(base,ordinal,limit),expected);
                }
            }
        }
        assert_eq!(reserved_slot(0,MAX_SITES-1,MAX_SITES),Some((MAX_SITES-1) as u32));
        assert_eq!(reserved_slot(0,MAX_SITES,MAX_SITES),None);
    }

    #[test]
    fn rejected_or_stale_plan_never_publishes_sites() {
        let p = Pos {line:1,col:1};
        begin("src/x.atto");
        set_base(u32::MAX);
        assert_eq!(site(0,"f/0",0,None, None, "function","",p),None);
        assert_eq!(count(),0);
        assert!(!is_counter(u32::MAX));
        assert!(emission_plan(0).is_none());
        assert!(finish().1.is_empty());
        for case in 0..3 {
            begin("src/x.atto");
            set_base(0);
            assert_eq!(site(0,"f/0",0,None, None, "function","",p),Some(0));
            assert!(emission_plan(1).is_some());
            match case {
                0 => { assert_eq!(site(0,"f/0",1,Some(0), None, "region","",p),Some(1)); }
                1 => { assert_eq!(site(0,"f/0",0,None, None, "branch","",p),None); }
                _ => { finish_body(0,"f/0",1); }
            }
            assert!(finish().1.is_empty(),"case {case} published stale map");
        }
    }
}
