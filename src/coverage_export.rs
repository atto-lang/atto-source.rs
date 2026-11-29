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
//! Semantic IDs: `<unit>::<qname>/<arity>@<line>:<col>#<kind>[.<n>]`, with
//! exact compiler-issued function and statement keys for linked sites. Other
//! semantic outcomes retain distinct synthetic keys and are not guessed.
//!
//! Not yet instrumented (reported as `gaps` in the map, never as covered):
//! implicit `?` propagation edges, short-circuit conditions (MC/DC), match
//! arms, loop-not-entered outcomes, closures and task bodies.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use crate::diag::Pos;

pub const MAX: i64 = u32::MAX as i64;

#[derive(Clone, Debug)]
pub struct Site {
    function_index: u32,
    pub func: String,
    pub kind: &'static str,
    pub detail: String,
    pub pos: Pos,
}

#[derive(Default)]
struct State {
    unit: String,
    base: u32,
    sites: Vec<Site>,
    emitted: Option<Vec<Site>>,
    by_key: BTreeMap<(u32, String, &'static str, String, u32, u32), u32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn begin(unit: &str) {
    STATE.with(|s| *s.borrow_mut() = Some(State { unit: unit.to_string(), ..State::default() }));
}

pub fn enabled() -> bool { STATE.with(|s| s.borrow().is_some()) }

/// Called once per check, after actor-state globals are allocated.
pub(crate) fn set_base(base: u32) {
    STATE.with(|s| if let Some(st) = s.borrow_mut().as_mut() {
        st.base = base;
        st.sites.clear();
        st.by_key.clear();
        st.emitted = None;
    });
}

/// Number of counter globals to append after the actor-state globals.
pub(crate) fn count() -> u32 { STATE.with(|s| s.borrow().as_ref().map_or(0, |st| st.sites.len() as u32)) }

fn static_key(s: &Site) -> Option<String> {
    if s.kind == "function" && s.detail.is_empty() {
        return Some(s.func.clone());
    }
    if matches!(s.kind, "region" | "error") {
        if let Some(ordinal) = s.detail.strip_prefix("site/").and_then(|n| n.parse::<usize>().ok()) {
            return Some(crate::index_export::site_key(&s.func, ordinal));
        }
    }
    // Branch arms whose guard exists in the index: `<fn>/g<n>`. The implicit
    // empty else has no static guard and keeps its positional id.
    if s.kind == "branch" {
        if let Some(n) = s.detail.strip_prefix("guard/").and_then(|n| n.parse::<usize>().ok()) {
            return Some(format!("{}/g{n}", s.func));
        }
    }
    None
}
fn semantic_id(unit: &str, s: &Site) -> String {
    if let Some(key) = static_key(s) { return format!("{unit}::{key}"); }
    let detail = if s.detail.is_empty() { String::new() } else { format!(".{}", s.detail) };
    format!("{unit}::{}@{}:{}#{}{}", s.func, s.pos.line, s.pos.col, s.kind, detail)
}
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

/// Map temporary checker ordinals to canonical physical global ordinals.
/// All coverage globals are identical zero-initialized i64 cells.
pub(crate) fn emission_plan(global_count: usize) -> Option<(u32, Vec<u32>)> {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        st.emitted = None;
        if st.sites.is_empty() || st.sites.len() > 1_000_000 ||
            (st.base as usize).checked_add(st.sites.len()) != Some(global_count) {
            return None;
        }
        let mut bodies = BTreeMap::<String, BTreeSet<u32>>::new();
        for site in &st.sites {
            bodies.entry(site.func.clone()).or_default().insert(site.function_index);
        }
        let mut resolved = st.sites.clone();
        for site in &mut resolved {
            site.func = crate::index_export::checked_function_key(
                &site.func, site.function_index, bodies[&site.func].len() > 1);
        }
        let ids: Vec<_> = resolved.iter().map(|s| semantic_id(&st.unit, s)).collect();
        if !valid_id(&st.unit) || resolved.iter().zip(&ids).any(|(s, id)|
            !valid_id(id) || !valid_id(&s.func) || s.pos.line == 0 || s.pos.col == 0 ||
            !matches!(s.kind, "function" | "region" | "branch" | "condition" | "error" |
                "cleanup" | "ownership" | "cancellation" | "actor" | "resource")) {
            return None;
        }
        let mut order: Vec<_> = (0..ids.len()).collect();
        order.sort_unstable_by(|&a, &b| ids[a].cmp(&ids[b]));
        if order.windows(2).any(|w| ids[w[0]] == ids[w[1]]) { return None; }
        let mut rank = vec![0; order.len()];
        for (i, &old) in order.iter().enumerate() { rank[old] = i as u32; }
        st.emitted = Some(order.into_iter().map(|i| resolved[i].clone()).collect());
        Some((st.base, rank))
    })
}

/// True for a coverage counter global (never observable program state).
pub(crate) fn is_counter(g: u32) -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| g >= st.base && g < st.base + st.sites.len() as u32))
}

/// Allocate (or reuse, when a body is re-checked) a site; returns its
/// `TProgram::globals` index.
pub(crate) fn site(function_index: u32, func: &str, kind: &'static str, detail: &str, pos: Pos) -> Option<u32> {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        let key = (function_index, func.to_string(), kind, detail.to_string(), pos.line, pos.col);
        if let Some(o) = st.by_key.get(&key) { return Some(st.base + o); }
        let o = st.sites.len() as u32;
        st.sites.push(Site { function_index, func: func.to_string(), kind, detail: detail.to_string(), pos });
        st.by_key.insert(key, o);
        Some(st.base + o)
    })
}

pub fn finish() -> (String, Vec<Site>) {
    STATE.with(|s| {
        let Some(st) = s.borrow_mut().take() else { return Default::default(); };
        let sites = st.emitted.unwrap_or_default();
        (st.unit, sites)
    })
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
            esc(&id), esc(s.kind), esc(&s.func), esc(unit), s.pos.line, s.pos.col));
    }
    out.push_str("]}\n");
    out
}

/// Validate compiler-issued function and statement keys against actual index
/// records from the same invocation. Synthetic branch/cleanup keys remain
/// explicitly unlinked; matching source coordinates alone never establishes a link.
pub fn validate_index_links(sites: &[Site], records: &[crate::index_export::FnRecord]) -> bool {
    let mut counts = BTreeMap::<String, usize>::new();
    for r in records { *counts.entry(format!("{}/{}", r.qname, r.arity)).or_default() += 1; }
    let mut expected = BTreeMap::new();
    for r in records {
        let base = format!("{}/{}", r.qname, r.arity);
        let key = crate::index_export::checked_function_key(&base, r.index, counts[&base] > 1);
        if expected.insert(key.clone(), r.pos).is_some() { return false; }
        for (ordinal, (pos, _)) in r.ix.sites.iter().enumerate() {
            if expected.insert(crate::index_export::site_key(&key, ordinal), *pos).is_some() { return false; }
        }
        for (i, g) in r.ix.guards.iter().enumerate() {
            if expected.insert(format!("{key}/g{i}"), g.pos).is_some() { return false; }
        }
    }
    sites.iter().all(|site| match static_key(site) {
        Some(key) => expected.get(&key) == Some(&site.pos),
        None => true,
    })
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
    fn canonical_rank_and_map_order_agree() {
        begin("src/test.atto");
        set_base(2);
        let pos = |line| Pos { line, col: 1 };
        assert_eq!(site(0, "f/0", "region", "", pos(2)), Some(2));
        assert_eq!(site(0, "f/0", "branch", "", pos(10)), Some(3));
        assert_eq!(site(0, "f/0", "function", "", pos(1)), Some(4));
        assert!(emission_plan(4).is_none());
        assert_eq!(emission_plan(5), Some((2, vec![2, 1, 0])));
        let (unit, sites) = finish();
        let ids: Vec<_> = sites.iter().map(|s| semantic_id(&unit, s)).collect();
        assert_eq!(ids, vec!["src/test.atto::f/0", "src/test.atto::f/0@10:1#branch", "src/test.atto::f/0@2:1#region"]);
    }
    #[test]
    fn no_emission_no_map() {
        begin("src/test.atto");
        set_base(0);
        site(0, "f/0", "function", "", Pos { line: 1, col: 1 });
        assert!(finish().1.is_empty());
        assert!(emission_plan(0).is_none());
    }
    #[test]
    fn distinct_overloads_and_same_position_statements_never_alias() {
        begin("src/test.atto");
        set_base(3);
        let pos = Pos { line: 7, col: 3 };
        assert_eq!(site(1, "f/1", "function", "", pos), Some(3));
        assert_eq!(site(2, "f/1", "function", "", pos), Some(4));
        assert_eq!(site(1, "f/1", "region", "site/0", pos), Some(5));
        assert_eq!(site(1, "f/1", "region", "site/1", pos), Some(6));
        assert_eq!(site(1, "f/1", "region", "site/1", pos), Some(6));
        assert!(emission_plan(7).is_some());
        let (unit, sites) = finish();
        let ids: Vec<_> = sites.iter().map(|s| semantic_id(&unit, s)).collect();
        assert_eq!(ids, ["src/test.atto::f/1~1", "src/test.atto::f/1~1/site/0",
            "src/test.atto::f/1~1/site/1", "src/test.atto::f/1~2"]);
    }
    #[test]
    fn linked_keys_must_match_actual_index_records_and_positions() {
        use crate::index_export::{FnIx, FnRecord};
        let p = Pos { line: 7, col: 3 };
        let record = |index| {
            let mut ix = FnIx::new();
            ix.site(p);
            ix.site(p);
            FnRecord { index, qname: "f".into(), arity: 1, owner: "top".into(),
                pos: p, ret: "int".into(), suspends: false, rejected: None, ix }
        };
        let records = vec![record(1), record(2)];
        begin("src/test.atto");
        set_base(0);
        site(1, "f/1", "function", "", p);
        site(2, "f/1", "function", "", p);
        site(1, "f/1", "region", "site/0", p);
        site(1, "f/1", "region", "site/1", p);
        site(1, "f/1", "cleanup", "defer", p);
        assert!(emission_plan(5).is_some());
        let (_, sites) = finish();
        assert!(validate_index_links(&sites, &records));
        assert!(!validate_index_links(&sites, &records[..1]));
        let mut wrong = sites.clone();
        wrong[0].pos.line += 1;
        assert!(!validate_index_links(&wrong, &records));
        let mut wrong = sites.clone();
        let linked = wrong.iter_mut().find(|s| s.kind == "region").unwrap();
        linked.detail = "site/99".into();
        assert!(!validate_index_links(&wrong, &records));
    }
    #[test]
    fn bad_metadata_and_conflicting_statement_positions_fail() {
        begin("src/test.atto");
        set_base(0);
        site(0, "f/0", "region", "site/0", Pos { line: 1, col: 1 });
        site(0, "f/0", "region", "site/0", Pos { line: 2, col: 1 });
        assert!(emission_plan(2).is_none());
        finish();
        begin("src/test.atto");
        set_base(0);
        site(0, "f/0", "function", "", Pos { line: 0, col: 1 });
        assert!(emission_plan(1).is_none());
        finish();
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
