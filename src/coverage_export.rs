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
//! Semantic IDs: `<unit>::<qname>/<arity>@<line>:<col>#<kind>[.<n>]`, using
//! the AttoIndex function key, so AttoIndex can join runtime evidence to static
//! facts without a separate mapping.
//!
//! Not yet instrumented (reported as `gaps` in the map, never as covered):
//! implicit `?` propagation edges, short-circuit conditions (MC/DC), match
//! arms, loop-not-entered outcomes, closures and task bodies.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::diag::Pos;

pub const MAX: i64 = u32::MAX as i64;

#[derive(Clone, Debug)]
pub struct Site {
    pub func: String,
    pub kind: &'static str,
    pub detail: String,
    pub pos: Pos,
    /// AttoIndex checked-body site key (`<fn>/site/<n>`) for statement sites.
    pub key: Option<String>,
}

#[derive(Default)]
struct State {
    unit: String,
    base: u32,
    sites: Vec<Site>,
    by_key: BTreeMap<(String, &'static str, String, u32, u32), u32>,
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
    STATE.with(|s| if let Some(st) = s.borrow_mut().as_mut() { st.base = base; });
}

/// Number of counter globals to append after the actor-state globals.
pub(crate) fn count() -> u32 { STATE.with(|s| s.borrow().as_ref().map_or(0, |st| st.sites.len() as u32)) }

/// (first global index into `TProgram::globals`, count) for the exporter.
pub(crate) fn export_range() -> Option<(u32, u32)> {
    STATE.with(|s| s.borrow().as_ref().filter(|st| !st.sites.is_empty()).map(|st| (st.base, st.sites.len() as u32)))
}

/// True for a coverage counter global (never observable program state).
pub(crate) fn is_counter(g: u32) -> bool {
    STATE.with(|s| s.borrow().as_ref().is_some_and(|st| g >= st.base && g < st.base + st.sites.len() as u32))
}

/// Allocate (or reuse, when a body is re-checked) a site; returns its
/// `TProgram::globals` index.
pub(crate) fn site(func: &str, kind: &'static str, detail: &str, pos: Pos) -> Option<u32> {
    site_keyed(func, kind, detail, pos, None)
}

/// Like `site`, but the semantic id is the AttoIndex site key.
pub(crate) fn site_keyed(func: &str, kind: &'static str, detail: &str, pos: Pos, site_key: Option<String>) -> Option<u32> {
    STATE.with(|s| {
        let mut b = s.borrow_mut();
        let st = b.as_mut()?;
        let key = (func.to_string(), kind, detail.to_string(), pos.line, pos.col);
        if let Some(o) = st.by_key.get(&key) { return Some(st.base + o); }
        let o = st.sites.len() as u32;
        st.sites.push(Site { func: func.to_string(), kind, detail: detail.to_string(), pos, key: site_key });
        st.by_key.insert(key, o);
        Some(st.base + o)
    })
}

pub fn finish() -> (String, Vec<Site>) {
    STATE.with(|s| s.borrow_mut().take().map(|st| (st.unit, st.sites)).unwrap_or_default())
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
        let detail = if s.detail.is_empty() { String::new() } else { format!(".{}", s.detail) };
        // Statement sites use the AttoIndex site key so the two stores join
        // exactly; other obligations keep the positional semantic id.
        let id = match &s.key {
            Some(k) => format!("{unit}::{k}"),
            None => format!("{unit}::{}@{}:{}#{}{}", s.func, s.pos.line, s.pos.col, s.kind, detail),
        };
        out.push_str(&format!("{{\"semantic_id\":{},\"kind\":{},\"symbol\":{},\"file\":{},\"line\":{},\"column\":{}}}",
            esc(&id), esc(s.kind), esc(&s.func), esc(unit), s.pos.line.max(1), s.pos.col.max(1)));
    }
    out.push_str("]}\n");
    out
}
