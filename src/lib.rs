//! AttoLang browser compiler: `.atto` source -> WebAssembly, itself built for
//! `wasm32-unknown-unknown` so the playground compiles entirely client-side.
//!
//! Syntax follows `docs/grammar.ebnf` of the Java reference compiler; `int`
//! follows the LLVM backend and spec chapter 17 (signed 64-bit, checked).
//! This is a subset compiler: every construct outside the admitted subset is
//! rejected with a diagnostic and never produces an artifact. See README.md.

#[cfg(not(target_arch = "wasm32"))]
pub mod left_right_metadata;
pub mod ast;
pub mod nominal_enum_local_dispatch_v1;
pub mod escape_new_site_seed;
mod index_scalar_cfg;
mod gradual_scalar_audit;
pub mod allocation_census;
mod js_scalar;
pub mod sequence_index_plan;
mod sequence_index_guest;
pub mod collection_storage_placement;
pub mod task_turn_bound;
pub mod call_presence_v2;
pub mod index_export;
pub mod loan_binding_census;
mod implicit_local_loan_profile;
mod project_body_origin;
pub mod incremental_declaration_id;
pub mod channel_width;
pub mod browser_project_v1;
/// Versioned actor-owned scalar snapshot codec groundwork, not durable runtime.
pub mod actor_persistence;
/// Fixed-capacity host spawn quota and lease substrate; not guest execution.
pub mod actor_spawn_reservation;
/// Bounded static synchronous actor call graphs; not continuation lowering.
pub mod actor_stack_bound;
/// Recognize and reject unlowered named collection layouts before Wasm emission.
pub mod collection_layout;
/// Target-ABI-agnostic checked scalar layout planning; no guest allocation.
pub mod collection_layout_plan;
/// Executable Rust storage kernel only; source-compiled guest admission remains gated.
pub mod collection_layout_storage;
/// Narrow genuine source-compiled scalar collection guest profile; all else fails closed.
pub mod collection_layout_guest;
/// Shared canonical generic binding for production and guest collection parsers.
pub mod collection_layout_type;
/// Pinned canonical typed AOT copy-plan admission (borrow-checker.rs PR #32).
/// Source Git blob 3008a139cfba41131839de3567a263163152cf00.
// The canonical verifier is imported byte-identically from the independent
// checker. Do not edit its SHA-pinned body for Clippy-only style changes.
#[allow(clippy::needless_return)]
pub mod copy_graph_v1;
pub mod borrow_export;
/// Fail-closed compiler-core preflight for sealed Future-family ownership.
pub mod core_future_ownership;
pub mod check;
pub mod diag;
pub mod generator_cfg;
pub mod generator_frame;
pub mod lexer;
pub mod library;
pub mod io_shorthand;
pub mod detached_io;
pub mod parser;
/// Immutable profile-aware canonical names visible without explicit imports.
pub mod prelude;
/// Source-local scalar generic specialization before typed browser lowering.
pub mod scalar_generic;
/// Checked single-source module functions; external imports remain unlinked.
pub mod module_lower;
/// Bounded host-independent direct relative-file linker.
pub mod const_import_link;
pub mod import_link;
pub mod import_v2;
pub mod import_tree;
pub mod static_import_graph;
/// Checked physical layout metadata; does not admit guest reference operations.
pub mod ref_layout;
// Host-only substrates; no guest ownership or physical layout certification.
pub mod owner_arena;
pub mod actor_arena;
/// Bounded host-only select policy and advisory deadlines; no guest support.
pub mod ready_policy_state_v1;
pub mod layout_trace;
pub mod layout_plan;
/// Verified source-graph imports and canonical module identities.
pub mod linked_symbols;
pub mod linker;
pub mod package_resolver;
pub mod dependency_lock;
mod verified_quantities;
mod allocation_guarantees;
pub mod verified_bounds;
mod quantity_scale;
/// Lock-pinned registry namespaces and bounded offline direct-function guest linking.
pub mod registry_namespace;
#[cfg(target_os = "linux")]
mod secure_fs;
pub mod sha256;
/// Canonical cache-key envelope only; no artifact reuse authority.
pub mod compiler_cache_key;
pub mod incremental;
/// Fail-closed monomorphic scalar Any specialization; no dynamic Any ABI.
pub mod any_type_lower;
/// Source-local scalar products use the checked class/constructor guest ABI.
pub mod shape_lower;
/// Identity-free value classes cannot be compiled as identity-bearing browser classes.
pub mod value_class_admission;
/// Checked source-local trait and class composition.
pub mod nominal_lower;
/// Source-located actor/struct conformance admission; never an executable ABI.
pub mod nominal_contract_admission;
/// Checked actor-local interface receiver lowering; never external ActorRef dispatch.
pub mod actor_implements_lower;
/// Explicitly unlinked foreign prototypes and source-only exports.
pub mod visibility_lower;
/// Direct routine-only and statically specialized named callbacks.
pub mod routine_lower;
/// Bounded reference scheduler gate; not yet wired to guest Wasm execution.
pub mod state_admission;
pub mod target_syntax;
/// File-scoped namespace headers derived from a package-relative source path.
pub mod namespace;
pub mod tuple_binding_admission;
pub mod tuple_binding_lower;
/// Static, fail-closed typed tuple element loans; no object guest ABI yet.
pub mod tuple_ownership_ir;
pub mod target_typed;
/// Parse and reject unsupported top-level type declaration contracts before guest emission.
pub mod type_declarations;
pub mod wasm;
/// Restricted checked-i64 scalar status/output-slot recovery profile.
pub mod typed_overflow_wasm_v1;

// Re-register existing source modules retained in the recovery tree.
// Registration alone is not executable guest admission.
pub mod perf_probe_registry;
pub mod browser_http_abi_v1;
pub mod actor_slab_heap;
pub mod actor_slab_temporal_heap;
pub mod temporal_identity_plan_v2;
pub mod temporal_check_plan_v1;
pub mod collection_owner_arena;
pub mod list_pattern_guest;
pub mod sequence_pattern_fragments;
pub mod lifetime_regions_v1;
pub mod lsp_diagnostics;
mod raw_pointer_slot;
mod struct_value_guest;
mod bounded_set_guest;
mod contextual_ir;
mod contextual_specialization;
pub mod pointer_local;
pub mod control_ref32;
pub mod host_cooperation_gate;
pub mod actor_placement;
pub mod actor_protocol_typestate;
pub mod protocol_unary_plan_v1;
pub mod protocol_unary_cfg_v1;
pub mod buffered_stdio;
/// Owner-lane stdio continuation adapter; not a guest transport.
pub mod stdio_scheduler;
/// Owner-lane stdin descriptor lease; not guest lowering.
pub mod stdin_lease_host;
/// Owner-lane bounded byte framing; not guest lowering.
pub mod stdin_byte_framer;
mod static_stdio_display;
pub mod hosted_dual_stdio_v1;
pub mod hosted_stdin_match_v1;
pub mod runtime_parking_effects;
pub mod actor_scalar_signature;
pub mod v2;
pub mod phase_locked_release;
pub mod phase_locked_interval;
pub mod virtual_timer_host;
pub mod owner_lease_runtime_v1;

pub use diag::{Diagnostic, Pos};

pub const SOURCE_CAP: usize = 64 * 1024;
pub const ABI_VERSION: u32 = 2;
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn compile_owned_unwind_v1(source: &str) -> Result<Vec<u8>, Diagnostic> {
    lexer::reject_unsafe_guest_tokens(&lexer::lex(source)?)?;
    wasm::owned_unwind_v1::compile(source)
}

pub fn compile_sequence_heap32_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') {
        return Err(Diagnostic::new(Pos::default(), "E_SEQUENCE_SOURCE", "invalid bounded sequence source"));
    }
    let tokens=lexer::lex(source)?;
    sequence_index_guest::emit_heap32(&tokens)
}

pub fn compile_growing_array_heap32_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len()>SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0'){
        return Err(Diagnostic::new(Pos::default(),"E_SEQUENCE_SOURCE","invalid bounded sequence source"));
    }
    sequence_index_guest::emit_growing_heap32(&lexer::lex(source)?)
}

pub fn compile_growing_array_host_backed_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len()>SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0'){
        return Err(Diagnostic::new(Pos::default(),"E_SEQUENCE_SOURCE","invalid bounded sequence source"));
    }
    sequence_index_guest::emit_growing_heap32_with_backing(&lexer::lex(source)?,true)
}

pub fn compile_with_scalar_cfg(source: &str, unit: &str) -> Result<(Vec<u8>, String), Diagnostic> {
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') || !valid_index_unit(unit) {
        return Err(index_scalar_cfg::denied("invalid source or logical unit"));
    }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(index_scalar_cfg::denied("library-expanded units require dependency manifests")); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let program = typed.ok_or_else(|| index_scalar_cfg::denied("specialized lowering has no CFG receipt"))?;
    let receipt = index_scalar_cfg::emit(&program, source, unit)?;
    Ok((bytes, receipt))
}

pub fn compile_with_gradual_scalar_audit(source: &str, unit: &str, selected: &str) -> Result<(Vec<u8>, String), Diagnostic> {
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') || !valid_index_unit(unit) {
        return Err(index_scalar_cfg::denied("invalid source or logical unit"));
    }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(index_scalar_cfg::denied("library-expanded units require dependency manifests")); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let program = typed.ok_or_else(|| index_scalar_cfg::denied("specialized lowering has no CFG receipt"))?;
    let report = index_scalar_cfg::emit_audit(&program, source, unit, selected, &bytes)?;
    Ok((bytes, report))
}

pub fn compile_with_allocation_census(source:&str)->Result<(Vec<u8>,allocation_census::Census),Diagnostic>{
    let expanded=library::expand(source)?;
    if expanded!=source||source.len()>SOURCE_CAP{return Err(Diagnostic::new(Pos::default(),"E_ALLOC_CENSUS","closed source only"))}
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(||Diagnostic::new(Pos::default(),"E_ALLOC_CENSUS","specialized emission unavailable"))?;
    let census=allocation_census::from_checked(&p)?;
    Ok((bytes,census))
}

pub fn compile_with_scalar_frame_events(source: &str) -> Result<(Vec<u8>, check::scalar_frame_events::FrameGraph), Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_FRAME_EVENTS", "closed scalar frame profile only");
    if source.len() > SOURCE_CAP { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let graph = check::scalar_frame_events::derive(&typed.ok_or_else(deny)?)?;
    Ok((bytes, graph))
}

pub fn compile_with_task_turn_bound(source:&str)->Result<(Vec<u8>,Vec<task_turn_bound::TurnBound>),Diagnostic>{
    let expanded=library::expand(source)?;
    if expanded!=source||source.len()>SOURCE_CAP{return Err(Diagnostic::new(Pos::default(),"E_TASK_WORK_UNPROVEN","closed source only"));}
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(||Diagnostic::new(Pos::default(),"E_TASK_WORK_UNPROVEN","specialized emission unavailable"))?;
    let bounds=task_turn_bound::from_checked(&p)?;
    Ok((bytes,bounds))
}

pub fn compile_function_coverage(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let source = library::expand(source)?;
    compile_inner_mode(&source, None, false, true, None)
}

pub fn valid_index_unit(unit: &str) -> bool { index_scalar_cfg::valid_unit(unit) }

fn coverage_unsupported() -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_COVERAGE_UNSUPPORTED", "function coverage requires checked synchronous scalar IR")
}
fn projection_unsupported() -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_UNSUPPORTED", "specialized path has no checked projection in this profile")
}
pub fn compile_js(source: &str) -> Result<String, Diagnostic> {
    let source = library::expand(source)?;
    String::from_utf8(compile_inner_mode(&source, None, true, false, None)?)
        .map_err(|_| js_scalar::unsupported())
}
pub fn compile_namespace_file_v2(source: &str) -> Result<Vec<u8>, Diagnostic> {
    if source.len() > SOURCE_CAP { return Err(projection_unsupported()); }
    let prepared = namespace::prepare_file_v2(source)?;
    let tokens = lexer::lex(&prepared)?;
    lexer::reject_unsafe_guest_tokens(&tokens)?;
    if let Some(completed) = target_syntax::complete_file_classes_v2(&tokens)? {
        return compile_prelexed(completed, None);
    }
    compile(&prepared)
}
pub fn compile_js_namespace_file_v2(source: &str) -> Result<String, Diagnostic> {
    if source.len() > SOURCE_CAP { return Err(projection_unsupported()); }
    let prepared = namespace::prepare_file_v2(source)?;
    let tokens = lexer::lex(&prepared)?;
    lexer::reject_unsafe_guest_tokens(&tokens)?;
    if let Some(completed) = target_syntax::complete_file_classes_v2(&tokens)? {
        return String::from_utf8(compile_prelexed_mode(completed, None, true, false, None, None)?)
            .map_err(|_| js_scalar::unsupported());
    }
    compile_js(&prepared)
}

pub fn compile_host_backed_task_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    let deny=||Diagnostic::new(Pos::default(),"E_TASK_BACKING_PROFILE","closed bounded scalar root timer task only");
    if source.len()>SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){return Err(deny());}
    let expanded=library::expand(source)?;
    if expanded!=source{return Err(deny());}
    let mut typed=None;
    let _=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(deny)?;
    let bounds=task_turn_bound::from_checked(&p)?;
    if !p.task_main||p.tasks.len()!=1||!p.heap||p.strings||!p.data.is_empty()||!p.globals.is_empty()||p.raise_tag||p.catch_depth||!p.imports.is_empty()||!p.actors.is_empty()||!p.generators.is_empty()
        ||bounds.iter().any(|b|b.max_typed_node_visits>1_000_000)
        ||p.tasks.iter().flat_map(|t|&t.steps).any(|s|matches!(s,check::TTaskStep::Suspend(op) if !matches!(op,check::TSuspend::Sleep(_)))){
        return Err(deny());
    }
    let bytes=wasm::emit_host_backed_task(&p);
    if bytes.len()>wasm::MAX_OUTPUT{return Err(deny());}
    Ok(bytes)
}

/// Opt-in checked wake epoch ABI for a closed, bounded scalar root timer task.
/// No actor, linked imports, host-backed memory, or specialized emission.
pub fn compile_checked_task_wakes(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_TASK_WAKE_PROFILE", "closed scalar root timer task required");
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let _ = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let p = typed.ok_or_else(deny)?;
    let bounds = task_turn_bound::from_checked(&p)?;
    if !p.task_main || p.tasks.len() != 1 || !p.heap || p.strings || !p.data.is_empty()
        || !p.globals.is_empty() || p.raise_tag || p.catch_depth || p.guest_eh
        || !p.imports.is_empty() || !p.actors.is_empty() || !p.generators.is_empty()
        || bounds.iter().any(|b| b.max_typed_node_visits > 1_000_000)
        || p.tasks.iter().flat_map(|t| &t.steps).any(|s| matches!(s, check::TTaskStep::Suspend(op) if !matches!(op, check::TSuspend::Sleep(_)))) {
        return Err(deny());
    }
    let bytes = wasm::emit_checked_task_wakes(&p);
    if bytes.len() > wasm::MAX_OUTPUT { return Err(deny()); }
    Ok(bytes)
}

/// Opt-in closed readonly class-local loan profile. Actual checked Wasm,
/// not a host evaluator. Ordinary compile/CLI behavior remains unchanged.
pub fn compile_implicit_local_loans_v1(source: &str) -> Result<Vec<u8>, Diagnostic> {
    if source.len() > SOURCE_CAP || source.contains('\0') || source.starts_with('\u{feff}') {
        return Err(Diagnostic::new(Pos::default(), "E_LOCAL_LOAN_PROFILE", "invalid bounded source"));
    }
    let tokens = lexer::lex(source)?;
    lexer::reject_unsafe_guest_tokens(&tokens)?;
    let program = implicit_local_loan_profile::elaborate(tokens)?;
    let typed = check::check(&program)?;
    actor_stack_bound::verify(&typed)?;
    let bytes = wasm::emit(&typed);
    if bytes.len() > wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(Pos::default(), "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
    }
    Ok(bytes)
}

/// Compile one `.atto` source file to a guest WebAssembly module.
pub fn compile(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let source = library::expand(source)?;
    compile_inner(&source, None)
}

/// Opt-in verified scalar profile. The ordinary compiler and linked-source
/// paths remain unchanged. Strict requests never fall back to ordinary emission.
pub fn compile_verified_strict(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let pos = Pos { line: 1, col: 1 };
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "source exceeds strict input cap"));
    }
    let tokens = lexer::lex(source)?;
    if allocation_guarantees::present(&tokens) {
        return Err(Diagnostic::new(pos, "E_VERIFY_UNSUPPORTED", "allocation guarantees use the ordinary checked AOT profile"));
    }
    match verified_quantities::lower_mode(source, &tokens, true)? {
        Some(verified_quantities::Lowered::Typed(program)) => {
            let bytes = wasm::emit_quantity_program(&program);
            if bytes.len() > wasm::MAX_OUTPUT {
                return Err(Diagnostic::new(pos, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
            }
            Ok(bytes)
        }
        _ => Err(Diagnostic::new(pos, "E_VERIFY_UNSUPPORTED",
            "strict verification currently supports only typed quantity programs")),
    }
}

/// Compile with a caller-supplied logical, package-relative source file path.
/// Required when the source declares `use default namespace[(N)];`.
pub fn compile_with_path(source: &str, logical_path: &std::path::Path)
    -> Result<Vec<u8>, Diagnostic> {
    let source = library::expand(source)?;
    compile_inner(&source, Some(logical_path))
}

/// Compile a project entry with trusted caller-supplied relative source loading.
pub fn compile_with_imports<F>(
    source: &str, logical_path: &std::path::Path, load: F,
) -> Result<Vec<u8>, Diagnostic>
where F: FnMut(&std::path::Path) -> std::io::Result<String> {
    compile_with_import_origin(source, logical_path, load, &mut None)
}

pub(crate) fn compile_with_import_origin<F>(
    source: &str, logical_path: &std::path::Path, mut load: F,
    origin: &mut Option<std::path::PathBuf>,
) -> Result<Vec<u8>, Diagnostic>
where F: FnMut(&std::path::Path) -> std::io::Result<String> {
    *origin = Some(logical_path.to_owned());
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_SOURCE_LIMIT",
            format!("source exceeds {SOURCE_CAP} UTF-8 bytes")));
    }
    let lexical = lexer::lex(source)?;
    lexer::reject_unsafe_guest_tokens(&lexical)?;
    reject_unlowered_ensemble_publication(&lexical)?;
    parser::Parser::check_named_stage_profile(&lexical)?;
    *origin = None;
    if parser::Parser::has_named_stage(&lexical) {
        return compile_inner(source, Some(logical_path));
    }
    if allocation_guarantees::present(&lexical) {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_ANNOTATION_LINK_UNVERIFIED",
            "annotated linked-source compilation requires a verified cross-file effect contract"));
    }
    // The CLI uses this entry even for files with no imports. Preserve the
    // same closed typed lane as the ordinary browser entry. Its complete
    // source grammar rejects imports before any loader can be invoked.
    // Do not restore the retired closed-expression evaluator.
    if verified_quantities::scalar_contract_header(&lexical) || typed_quantity_header(&lexical) {
        return compile_inner(source, Some(logical_path));
    }
    // The closed scoped-resource profile is compiler-owned, not a file or
    // external package link. Use the same strict admission and lowering as
    // the browser entry; never fall back on an arbitrary linker error.
    // Closed compiler-owned imports do not grant external loader authority.
    if is_scoped_span_guest(&lexical)? {
        return compile_with_path(source, logical_path);
    }
    let mut checked_load = |path: &std::path::Path| -> std::io::Result<String> {
        let loaded = load(path)?;
        if lexer::lex(&loaded).ok().is_some_and(|t| parser::Parser::has_named_stage(&t)) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData,
                "named pipeline stages require a closed single-file source"));
        }
        if lexer::lex(&loaded).ok().is_some_and(|t| allocation_guarantees::present(&t)) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData,
                "annotated dependency requires a verified cross-file effect contract"));
        }
        Ok(loaded)
    };
    let expanded = library::expand_for_file_linker(source)?;
    let unchanged = expanded == source;
    let source = expanded;
    // Bounded relative-file scalar `import const` can substitute only
    // verified literal values, before the existing checker and guest emitter.
    // Full package and environment-backed initialization still fail closed.
    if let Some(tokens) = const_import_link::lower(&source, logical_path, &mut checked_load)? {
        return compile_prelexed(tokens, Some(logical_path));
    }
    let mut return_origins = import_link::ReturnOrigins::new();
    let mut body_origins = project_body_origin::Bodies::new();
    let lowered = import_link::lower_with_origin(&source, logical_path, checked_load, origin, &mut return_origins, &mut body_origins);
    if !unchanged { *origin = None; return_origins.clear(); body_origins.clear(); }
    let tokens = lowered?;
    *origin = None;
    let mut checked_origin = None;
    let result = compile_prelexed_mode(tokens, Some(logical_path), false, false, None, Some((&body_origins, &mut checked_origin)));
    if let (Err(d), Some((name, pos, verified_body))) = (&result, checked_origin) {
        if d.pos == pos {
            if verified_body {
                if let Some((path, _, _)) = body_origins.get(&name) { *origin = Some(path.clone()); }
            } else if d.code == "E_TYPE" {
                if let Some((path, sites)) = return_origins.get(&name) {
                    if sites.contains(&pos) { *origin = Some(path.clone()); }
                }
            }
        }
    }
    result
}

// Only select the typed lane for a file-leading sequence of dimension/unit
// declarations followed by a scalar refinement alias. In particular, do not
// revive the retired closed-expression evaluator, scan inside function bodies,
// or hijack arbitrary type declarations. This is a routing predicate, not
// semantic admission: verified_quantities validates every declaration and body.
fn typed_quantity_header(tokens: &[lexer::Token]) -> bool {
    use lexer::Tok;
    let word = |i: usize, s: &str| tokens.get(i)
        .is_some_and(|t| matches!(&t.tok, Tok::Ident(n) if n == s));
    let mut i = 0;
    while word(i, "define") && (word(i + 1, "dimension") || word(i + 1, "unit")) {
        i += 2;
        while let Some(t) = tokens.get(i) {
            if t.tok == Tok::Semi { break; }
            if matches!(t.tok, Tok::Eof | Tok::LBrace | Tok::RBrace) { return false; }
            i += 1;
        }
        if !tokens.get(i).is_some_and(|t| t.tok == Tok::Semi) { return false; }
        i += 1;
    }
    word(i, "type") &&
        tokens.get(i + 1).is_some_and(|t| matches!(&t.tok, Tok::Ident(_))) &&
        tokens.get(i + 2).is_some_and(|t| t.tok == Tok::Assign) &&
        (word(i + 3, "int") || word(i + 3, "i64") || word(i + 3, "i32")) &&
        word(i + 4, "where")
}

fn reject_unlowered_ensemble_publication(tokens: &[lexer::Token]) -> Result<(), Diagnostic> {
    use lexer::Tok;
    for w in tokens.windows(5) {
        if w[0].tok == Tok::Dot
            && matches!(&w[1].tok, Tok::Ident(name) if name == "try_publish")
            && w[2].tok == Tok::LParen
            && matches!(&w[3].tok, Tok::Ident(name) if name == "share")
            && w[4].tok == Tok::Bang
        {
            return Err(Diagnostic::new(
                w[1].pos,
                "E_ACTOR_PUBSUB_UNSUPPORTED",
                "typed Ensemble Topic.try_publish(share! ...) requires verified guest lowering",
            ));
        }
    }
    Ok(())
}

fn compile_inner(source: &str, logical_path: Option<&std::path::Path>) -> Result<Vec<u8>, Diagnostic> {
    compile_inner_mode(source, logical_path, false, false, None)
}

fn compile_inner_mode(source: &str, logical_path: Option<&std::path::Path>,
    javascript: bool, coverage: bool, capture: Option<&mut Option<check::TProgram>>) -> Result<Vec<u8>, Diagnostic> {
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_SOURCE_LIMIT",
            format!("source exceeds {SOURCE_CAP} UTF-8 bytes"),
        ));
    }
    let tokens = lexer::lex(source)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    parser::Parser::check_named_stage_profile(&tokens)?;
    if allocation_guarantees::present(&tokens) {
        if javascript || coverage || capture.is_some() { return Err(projection_unsupported()); }
        return allocation_guarantees::compile(tokens);
    }
    // Admit bounded typed quantity/refinement sources and explicitly
    // contracted private scalar headers. The typed lowerer checks the entire
    // file; errors never fall back to the ordinary parser or host evaluation.
    if verified_quantities::scalar_contract_header(&tokens) || typed_quantity_header(&tokens) {
        if javascript || coverage || capture.is_some() { return Err(projection_unsupported()); }
        let pos = tokens[0].pos;
        match verified_quantities::lower(source, &tokens)? {
            Some(verified_quantities::Lowered::Typed(program)) => {
                let bytes = wasm::emit_quantity_program(&program);
                if bytes.len() > wasm::MAX_OUTPUT {
                    return Err(Diagnostic::new(pos, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
                }
                return Ok(bytes);
            }
            _ => return Err(Diagnostic::new(pos, "E_VERIFY_UNSUPPORTED", "scalar contract did not produce a typed program")),
        }
    }
    compile_prelexed_mode(tokens, logical_path, javascript, coverage, capture, None)
}

/// Never use the recovered v2 backend as a fallback for arbitrary errors.
/// Only a source explicitly requesting a suspending, imported using/timeout
/// profile is eligible. All modern preflight and lowering gates still run.
pub(crate) fn is_scoped_span_guest(tokens: &[lexer::Token]) -> Result<bool, Diagnostic> {
    use lexer::Tok;
    let word = |t: &lexer::Token, name: &str| matches!(&t.tok, Tok::Ident(s) if s == name);
    let at = |i: usize, name: &str| tokens.get(i).is_some_and(|t| word(t,name));
    let ident = |i: usize| match tokens.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s.as_str()), _ => None,
    };
    let has_main = tokens.windows(4).any(|w|
        word(&w[0], "pub") && word(&w[1], "suspends")
        && word(&w[2], "fnc") && word(&w[3], "main"));
    let has_package = tokens.windows(2).any(|w| word(&w[0], "from") && word(&w[1], "pkg"));
    let has_timeout = tokens.windows(2).any(|w| word(&w[0], "with") && word(&w[1], "timeout"));
    const BANNED: &[&str] = &[
        "task", "spawn", "actor", "supervisor", "channel", "rx", "Observable",
        "Future", "AsyncGenerator", "ActorRef", "define", "declare", "class",
        "struct", "interface", "trait", "module", "namespace", "new", "yield",
        "try", "catch", "throw", "raise", "panic", "trap", "defer", "recover",
        "readch", "writech", "nb", "cb", "critical", "pipe",
        "export", "external", "internal", "protected",
    ];

    if !has_main || !has_package || !has_timeout || !at(0,"import")
        || !tokens.iter().any(|t| word(t,"using"))
        || !tokens.iter().any(|t| word(t,"await"))
        || tokens.iter().filter(|t| word(t,"fnc")).count()!=1
        || tokens.iter().any(|t| matches!(&t.tok,Tok::Ident(s) if BANNED.contains(&s.as_str())))
    { return Ok(false); }
    // Only procedural sole-default select is admitted to the scoped lane.
    // The v2 parser independently requires exactly one braced default body.
    for (index, token) in tokens.iter().enumerate() {
        if word(token, "select") {
            if index == 0 || !at(index - 1, "do") { return Ok(false); }
            let mut j = index + 1;
            if ["first", "fair", "random"].iter().any(|p| at(j, p)) { j += 1; }
            if !at(j, "over") && !matches!(tokens.get(j).map(|t| &t.tok), Some(Tok::LBrace)) {
                return Ok(false);
            }
            if !at(j + 1, "default") { return Ok(false); }
        }
    }
    // Closed, compiler-owned imports only. Validate the entire leading
    // header before allowing either the library expander or the v2 emitter
    // to select this lane. Optional simple aliases cannot grant any extra
    // runtime export, namespace, filesystem or external-package authority.
    let mut i=0usize;
    let mut kinds=0u8;
    let mut bindings=["span","sleep"];
    let mut names=std::collections::BTreeSet::new();
    for _ in 0..2 {
        if !at(i,"import"){return Ok(false);}
        let pos=tokens[i].pos;
        i+=1;
        let mut selectors=Vec::new();
        loop {
            let Some(export)=ident(i) else{return Ok(false);};
            i+=1;
            let local=if at(i,"as"){
                i+=1;
                let Some(alias)=ident(i) else{return Ok(false);};
                i+=1;
                if parser::is_reserved(alias)||alias.starts_with("__"){
                    return Err(Diagnostic::new(pos,"E_RESERVED","invalid scoped import alias"));
                }
                alias
            }else{export};
            if matches!(local,"stdio"|"time"|"telemetry"|"timeout"|"main")||!names.insert(local){
                return Err(Diagnostic::new(pos,"E_DUPLICATE","conflicting scoped import binding"));
            }
            selectors.push((export,local));
            if selectors.len()>2{return Ok(false);}
            if !matches!(tokens.get(i).map(|t|&t.tok),Some(Tok::Comma)){break;}
            i+=1;
        }
        if !at(i,"from")||!at(i+1,"pkg"){return Ok(false);}
        let Some(Tok::Str(package))=tokens.get(i+2).map(|t|&t.tok) else{return Ok(false);};
        if !matches!(tokens.get(i+3).map(|t|&t.tok),Some(Tok::Semi)){return Ok(false);}
        i+=4;
        for (export,local) in &selectors{
            let kind=match (*export,package.as_str()){
                ("span","core.telemetry")=>1,
                ("sleep","std.time")=>2,
                _=>return Err(Diagnostic::new(pos,"E_MODULE","unknown closed scoped resource export")),
            };
            if kinds&kind!=0{return Err(Diagnostic::new(pos,"E_DUPLICATE","duplicate scoped resource export"));}
            kinds|=kind;
            bindings[if kind==1{0}else{1}]=local;
        }
        // Do not admit grouped or wildcard selectors to execution.
        if selectors.len()!=1{return Ok(false);}
    }
    let Some(body)=tokens.get(i..) else{return Ok(false);};
    // The closed lane admits an alias only when the corresponding resource
    // call is explicitly made through that alias, never via a bare original
    // name resolved by a legacy fallback. Unused aliases are outside this lane.
    for (index, (original,site)) in [("span","using"),("sleep","await")].into_iter().enumerate(){
        let local=bindings[index];
        if local!=original{
            let uses_alias=body.windows(3).any(|w|word(&w[0],site)&&word(&w[1],local)&&w[2].tok==Tok::LParen);
            let uses_old=body.windows(2).any(|w|word(&w[0],original)&&w[1].tok==Tok::LParen);
            if !uses_alias||uses_old{return Err(Diagnostic::new(tokens[0].pos,"E_UNBOUND","scoped import alias must be used at its resource call"));}
        }
    }
    Ok(kinds==3 && at(i,"pub")&&at(i+1,"suspends")&&at(i+2,"fnc")&&at(i+3,"main")
        && !body.iter().any(|t|word(t,"import")||word(t,"use")))
}

type ReturnOrigin<'a> = (&'a project_body_origin::Bodies, &'a mut Option<(String, Pos, bool)>);

fn compile_prelexed(tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>)
    -> Result<Vec<u8>, Diagnostic> {
    compile_prelexed_mode(tokens, logical_path, false, false, None, None)
}

fn compile_prelexed_mode(mut tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>,
    javascript: bool, coverage: bool, capture: Option<&mut Option<check::TProgram>>,
    return_origin: Option<ReturnOrigin<'_>>) -> Result<Vec<u8>, Diagnostic> {
    if javascript && coverage { return Err(projection_unsupported()); }
    lexer::reject_unsafe_guest_tokens(&tokens)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    parser::Parser::check_named_stage_profile(&tokens)?;
    // Preserve the existing preflight/lowering grammar for public classes.
    // Do not normalize actor/enum declarations or duplicate visibility.
    let is_word = |token: &lexer::Token, word: &str| {
        matches!(&token.tok, lexer::Tok::Ident(value) if value == word)
    };
    for i in 0..tokens.len().saturating_sub(2) {
        if is_word(&tokens[i], "define") && is_word(&tokens[i + 1], "pub")
            && is_word(&tokens[i + 2], "class")
        {
            if i > 0 && is_word(&tokens[i - 1], "pub") {
                return Err(Diagnostic::new(tokens[i].pos, "E_SYNTAX", "duplicate public class visibility"));
            }
            tokens[i].tok = lexer::Tok::Ident("pub".into());
            tokens[i + 1].tok = lexer::Tok::Ident("define".into());
        }
    }
    // Restore the existing closed scalar specialization without publishing a
    // receipt for a specialized or project-origin program.
    if contextual_specialization::present(&tokens) {
        if coverage || capture.is_some() || return_origin.is_some() {
            return Err(projection_unsupported());
        }
        let typed = contextual_specialization::checked_program(tokens)?;
        actor_stack_bound::verify(&typed)?;
        if javascript { return js_scalar::emit(&typed).map(String::into_bytes); }
        let bytes = wasm::emit(&typed);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 },
                "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    if allocation_guarantees::present(&tokens) {
        if javascript || coverage || capture.is_some() { return Err(projection_unsupported()); }
        return allocation_guarantees::compile(tokens);
    }
    let original_tokens = namespace::normalize(&tokens, logical_path)?;
    // Affine Future-family violations are diagnosed before any lowerer/emitter.
    // Valid candidates still fail closed until typed await/actor runtime exists.
    core_future_ownership::preflight(&original_tokens)?;
    // A type-declaration syntax preflight must not publish a fake guest artifact.
    if type_declarations::contains_type_declaration(&original_tokens) {
        type_declarations::parse_tokens(&original_tokens)?;
        return Err(Diagnostic::new(original_tokens[0].pos, "E_UNSUPPORTED",
            "type declarations require verified union layout and nominal linking before browser Wasm emission"));
    }
    // Only fully validated actor-local interface methods are attached to
    // an existing actor receive. No generic ActorRef or struct shortcut.
    let source_tokens = if let Some(lowered) =
        actor_implements_lower::lower(&original_tokens)? {
        lowered
    } else {
        nominal_contract_admission::preflight(&original_tokens)?;
        original_tokens
    };
    // Bounded, source-compiled scalar layout specialization: complete grammar
    // and checked nominal field offsets are required before any Wasm bytes.
    if let Some(program) = collection_layout_guest::try_lower(&source_tokens)? {
        if javascript || coverage || capture.is_some() { return Err(projection_unsupported()); }
        actor_stack_bound::verify(&program)?;
        let bytes = wasm::emit(&program);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 },
                "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    // Nested generic Array graphs require a distinct owned allocation, indexing
    // and deep-copy ABI. Never misclassify their missing runtime as malformed
    // named layout syntax, or silently reinterpret copy!! graph requirements.
    for tokens in source_tokens.windows(4) {
        if matches!(
            (&tokens[0].tok, &tokens[1].tok, &tokens[2].tok, &tokens[3].tok),
            (lexer::Tok::Ident(outer), lexer::Tok::Lt,
             lexer::Tok::Ident(inner), lexer::Tok::Lt)
                if outer == "Array" && inner == "Array"
        ) {
            return Err(Diagnostic::new(tokens[0].pos, "E_UNSUPPORTED_TYPE",
                "nested Array<T> requires verified owned allocation, indexing and copy!! graph lowering"));
        }
    }
    // Nominal Array generic syntax goes through the production AST/checker.
    // General-purpose allocation remains fail-closed until fully checked.
    if source_tokens.windows(2).any(|pair| matches!(
        (&pair[0].tok, &pair[1].tok),
        (lexer::Tok::Ident(name), lexer::Tok::Lt) if name == "Array"
    )) {
        // Tuple destructuring owns its element-annotation diagnostics.
        // Parse its header before the general Array<T> probe attempts to
        // interpret an incomplete tuple declaration as a normal statement.
        // In particular, let (a: Array<int>, b) must fail as an unsupported
        // tuple-element type, not a misleading generic E_SYNTAX.
        let _ = tuple_binding_admission::inspect(&source_tokens)?;
        let mut parser = parser::Parser::new(source_tokens.clone());
        let parsed = parser.parse_program()?;
        if parsed.array_types.is_empty() {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 },
                "E_UNSUPPORTED", "Array generic source has no validated collection type"));
        }
        let _ = check::check(&parsed)?;
        return Err(Diagnostic::new(Pos { line: 1, col: 1 },
            "E_UNSUPPORTED", "general-purpose collection execution is not enabled"));
    }
    // A nominal struct is a value; never accidentally dispatch a new
    // out-of-line struct receiver through shape_lower's identity-bearing
    // scalar-class preview ABI. Gate it until a true value ABI is verified.
    let mut structs = Vec::new();
    for w in source_tokens.windows(3) {
        if let [lexer::Token { tok: lexer::Tok::Ident(verb), .. },
                lexer::Token { tok: lexer::Tok::Ident(kind), .. },
                lexer::Token { tok: lexer::Tok::Ident(name), .. }] = w {
            if (verb == "define" || verb == "declare") && kind == "struct" {
                structs.push(name.as_str());
            }
        }
    }
    for (i, tok) in source_tokens.iter().enumerate() {
        if !matches!(&tok.tok, lexer::Tok::Ident(word) if word == "mtd" || word == "constructor") {
            continue;
        }
        let at = |j: usize| source_tokens.get(j).map(|t| &t.tok);
        let owner = match (at(i+1), at(i+2), at(i+3), at(i+4), at(i+5)) {
            (Some(lexer::Tok::LParen), Some(lexer::Tok::Ident(s)), Some(lexer::Tok::Colon),
                Some(lexer::Tok::Ident(n)), _) if s == "self" => Some(n.as_str()),
            (Some(lexer::Tok::LParen), Some(lexer::Tok::Ident(m)),
                Some(lexer::Tok::Ident(s)), Some(lexer::Tok::Colon),
                Some(lexer::Tok::Ident(n))) if m == "mut" && s == "self" => Some(n.as_str()),
            (Some(lexer::Tok::LParen), Some(lexer::Tok::Ident(n)),
                Some(lexer::Tok::RParen), _, _) => Some(n.as_str()),
            (Some(lexer::Tok::LParen), Some(lexer::Tok::Ident(n)),
                Some(lexer::Tok::Ident(s)), _, _) if s == "self" || s == "_" => Some(n.as_str()),
            _ => None,
        };
        if owner.is_some_and(|name| structs.contains(&name)) {
            return Err(Diagnostic::new(tok.pos, "E_UNSUPPORTED",
                "struct receiver/constructor needs a real value ABI; identity-bearing class fallback is forbidden"));
        }
    }
    // The expanded syntax is recognized before normal lowering so that
    // 'declare class' and out-of-line constructors can attach to a concrete
    // local class. Protected state may be parsed but MUST NOT be translated
    // into unlocked ordinary fields on this backend.
    let has_proposal = source_tokens.windows(2).any(|w|
        matches!((&w[0].tok, &w[1].tok),
            (lexer::Tok::Ident(a), lexer::Tok::Ident(b))
                if a == "declare" && (b == "class" || b == "struct")))
        || source_tokens.windows(4).any(|w|
            matches!((&w[0].tok, &w[1].tok, &w[2].tok, &w[3].tok),
                (lexer::Tok::Ident(a), lexer::Tok::Ident(b),
                 lexer::Tok::Ident(c), lexer::Tok::Ident(d))
                    if a == "define" && b == "state" && c == "on" && d == "class"))
        || source_tokens.windows(5).any(|w|
            matches!((&w[0].tok, &w[1].tok, &w[2].tok, &w[3].tok, &w[4].tok),
                (lexer::Tok::Ident(c), lexer::Tok::LParen, lexer::Tok::Ident(_),
                    lexer::Tok::RParen, lexer::Tok::LParen) if c == "constructor"));
    let source_tokens = if has_proposal {
        let headers = target_syntax::parse_target_declarations(&source_tokens)?;
        target_syntax::lower_class_receivers(&source_tokens, &headers)?
    } else {
        source_tokens
    };
    // Do not silently erase the 'value' modifier and emit identity-bearing objects.
    value_class_admission::preflight(&source_tokens)?;
    // Generic instantiation must precede visibility/export discovery: generated
    // functions are private checked specializations, never ambient exports.
    let source_tokens = scalar_generic::lower(source_tokens)?;
    let mut visibility = visibility_lower::lower(source_tokens)?;
    collection_layout::reject_unlowered(&visibility.tokens)?;
    let lowered_modules = module_lower::lower_with_manifest(visibility.tokens)?;
    let toks = any_type_lower::lower(routine_lower::lower(shape_lower::lower(
        nominal_lower::lower(lowered_modules.tokens)?)?)?)?;
    // Only the checked, bounded Copy-scalar Tuple profile can reach guest
    // lowering. Non-scalar tuple graphs/borrows fail closed before parser.
    let toks = tuple_binding_lower::lower(toks)?;
    // Detached tasks require ownership, completion callbacks and supervisor
    // error routing. Parse-check early; NEVER execute them as synchronous I/O.
    if let Some(detached) = detached_io::inspect(&toks)?.first() {
        return Err(Diagnostic::new(detached.pos, "E_UNSUPPORTED",
            "supervised do readch/writech syntax recognized, but detached I/O scheduling and completion callbacks are not implemented"));
    }
    // The browser guest already has a typed stdio.print output import.
    // Permit the exact stdio.out << value statement form to lower through
    // that existing checked path. All other channels, streams, read
    // directions and select registrations fail closed until implemented.
    for io in io_shorthand::inspect(&toks)? {
        if io.source_or_sink == "stdio.out"
            && io.direction == io_shorthand::Direction::Write
            && io.context == io_shorthand::Context::Standalone
            && io.mode == io_shorthand::Mode::Direct
            && !io.read_binder_on_left
        {
            continue;
        }
        return Err(Diagnostic::new(io.pos, "E_UNSUPPORTED",
            "I/O direction shorthand recognized, but this capability is not supported by the browser compiler; only standalone stdio.out writes are executable"));
    }
    // Restore the bounded, authenticated scoped coroutine lane after current
    // safety and lowering checks; never use it as a fallback for errors.
    if is_scoped_span_guest(&toks)? {
        if javascript || coverage || capture.is_some() || return_origin.is_some() {
            return Err(projection_unsupported());
        }
        let bytes = v2::compile(toks)?;
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    // Detect target declarations at any file-scope position, not only at
    // source byte zero. Ignore comments/strings (the lexer already tokenizes
    // them) and ignore nested brace bodies so a string or local expression
    // cannot accidentally switch the compiler into the target grammar.
    let mut braces = 0usize;
    let mut target = false;
    for i in 0..toks.len() {
        match &toks[i].tok {
            lexer::Tok::LBrace => braces = braces.saturating_add(1),
            lexer::Tok::RBrace => braces = braces.saturating_sub(1),
            lexer::Tok::Ident(word) if braces == 0 => {
                let next = toks.get(i + 1).map(|token| &token.tok);
                // Inline mtd receive occurs at brace depth zero in an
                // end-delimited actor, but is not an attached receiver.
                // The production actor member parser authenticates its owner.
                let attached_mtd = word == "mtd" && !matches!(next,
                    Some(lexer::Tok::Ident(name)) if name == "receive");
                if word == "declare" || attached_mtd ||
                    (word == "use" && matches!(next,
                        Some(lexer::Tok::Ident(name)) if name == "namespace")) {
                    target = true;
                    break;
                }
            }
            _ => {}
        }
    }
    let mut program = if target {
        let headers = target_syntax::parse_target_declarations(&toks)?;
        if !headers.classes.is_empty() {
            // Out-of-line *immutable class* mtd is executable: translate the
            // receiver headers into equivalent in-class method tokens, then
            // reuse the full production parser, checker and guest Wasm emitter.
            // Namespace, imports, actor receivers and mutable-self are gated
            // inside the lowering helper, never silently compiled as classes.
            let lowered = target_syntax::lower_class_receivers(&toks, &headers)?;
            parser::Parser::new(lowered).parse_program()?
        } else if headers.namespace.is_some()
            && headers.imports.is_empty()
            && headers.actors.is_empty()
            && headers.class_forwards.is_empty()
            && headers.state_owners.is_empty()
            && headers.struct_forwards.is_empty()
            && headers.constructors.is_empty()
            && headers.definitions.is_empty()
            && headers.receivers.is_empty()
            && headers.receiver_sites.is_empty()
        {
            // A source namespace is pure file identity, not an implicit import.
            // The target declaration parser has already validated the header
            // and admitted only directly declared ordinary functions here.
            // Strip only that verified leading header and send the remaining
            // source through the normal compiler, checker and Wasm emitter.
            // This never lowers actor/receiver/runtime capability syntax.
            let end = toks.iter().position(|t| t.tok == lexer::Tok::Semi)
                .ok_or_else(|| Diagnostic::new(toks[0].pos, "E_SYNTAX",
                    "unterminated file namespace"))?;
            parser::Parser::new(toks[end + 1..].to_vec()).parse_program()?
        } else {
            // Actor mtd stays strictly syntax/type preflight only. An ActorRef
            // must never acquire unverified synchronous method dispatch.
            let typed = target_typed::lower_target_signatures(&headers)?;
            let actor_ast = target_typed::build_actor_program(&headers, &typed);
            check::check_target_actor_interface(&actor_ast)?;
            return Err(Diagnostic::new(toks[0].pos, "E_UNSUPPORTED",
                "namespace-scoped actor declarations and mtd methods are syntax-only, not browser-lowered"));
        }
    } else {
        parser::Parser::new(toks).parse_program()?
    };
    // Validate exports against the parsed top-level symbol table, never a
    // lexical occurrence inside a class, nested method or foreign prototype.
    visibility_lower::resolve_exports_with_modules(&mut visibility.exports, &program, &lowered_modules.modules)?;
    // Only the existing closed collection profile may rewrite the checked AST.
    // Do not alter source-origin or export-bearing programs.
    if visibility.exports.is_empty() && return_origin.is_none() && !coverage && capture.is_none() {
        bounded_set_guest::lower(&mut program);
        bounded_set_guest::lower_map(&mut program);
    }
    let typed = match return_origin {
        Some((bodies, origin)) => check::check_with_return_origin(&program, bodies, origin)?,
        None => check::check(&program)?,
    };
    actor_stack_bound::verify(&typed)?;
    if javascript { return js_scalar::emit(&typed).map(String::into_bytes); }
    let mut bytes = if coverage {
        wasm::emit_function_coverage(&typed).map_err(|_| coverage_unsupported())?
    } else { wasm::emit(&typed) };
    if let Some(out) = capture { *out = Some(typed); }
    visibility_lower::metadata(&mut bytes, &visibility.exports);
    if bytes.len() > wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_OUTPUT_LIMIT",
            "generated module exceeds 1 MiB",
        ));
    }
    Ok(bytes)
}

/// Browser host ABI (`atto-playground` compiler contract v2). One instance is
/// owned by one worker; callers copy results out before compiling again.
#[cfg(target_arch = "wasm32")]
mod abi {
    use super::*;
    use std::cell::RefCell;

    const ERROR_CAP: usize = 512;

    struct State {
        bytes: Vec<u8>,
        error: [u8; ERROR_CAP],
        line: u32,
        col: u32,
        project_file: u32,
    }

    thread_local! {
        static STATE: RefCell<State> = const { RefCell::new(State { bytes: Vec::new(), error: [0; ERROR_CAP], line: 0, col: 0, project_file: 0 }) };
    }
    static mut INPUT: [u8; SOURCE_CAP] = [0; SOURCE_CAP];

    #[no_mangle]
    pub extern "C" fn abi_version() -> u32 {
        ABI_VERSION
    }
    #[no_mangle]
    pub extern "C" fn input_ptr() -> u32 {
        std::ptr::addr_of_mut!(INPUT) as *mut u8 as usize as u32
    }
    #[no_mangle]
    pub extern "C" fn input_capacity() -> u32 {
        SOURCE_CAP as u32
    }
    #[no_mangle]
    pub extern "C" fn result_ptr() -> u32 {
        STATE.with(|s| s.borrow().bytes.as_ptr() as usize as u32)
    }
    #[no_mangle]
    pub extern "C" fn result_length() -> u32 {
        STATE.with(|s| s.borrow().bytes.len() as u32)
    }
    #[no_mangle]
    pub extern "C" fn error_ptr() -> u32 {
        STATE.with(|s| s.borrow().error.as_ptr() as usize as u32)
    }
    #[no_mangle]
    pub extern "C" fn error_line_number() -> u32 {
        STATE.with(|s| s.borrow().line)
    }
    #[no_mangle]
    pub extern "C" fn error_column_number() -> u32 {
        STATE.with(|s| s.borrow().col)
    }

    /// One-based request-local ATP1 record ordinal, zero if unattributed.
    #[no_mangle]
    pub extern "C" fn project_error_file_v1() -> u32 {
        STATE.with(|s| s.borrow().project_file)
    }

    #[derive(Clone, Copy)]
    enum ProjectMode { OneHop, Transitive, Package }

    #[no_mangle]
    pub extern "C" fn compile_project_v1(length: i32) -> i32 {
        compile_mode(length, false, false, None, Some(ProjectMode::OneHop))
    }

    #[no_mangle]
    pub extern "C" fn compile_project_transitive_v1(length: i32) -> i32 {
        compile_mode(length, false, false, None, Some(ProjectMode::Transitive))
    }

    #[no_mangle]
    pub extern "C" fn compile_project_package_v1(length: i32) -> i32 {
        compile_mode(length, false, false, None, Some(ProjectMode::Package))
    }

    /// Returns 0 on success, 1 on a diagnostic. On error `result_length` is 0.
    #[no_mangle]
    pub extern "C" fn compile(length: i32) -> i32 {
        compile_mode(length, false, false, None, None)
    }

    #[no_mangle]
    pub extern "C" fn compile_strict_i64(length: i32) -> i32 {
        compile_mode(length, true, false, None, None)
    }

    /// Restore the existing ABI v2 checked ESM target. No source rewriting or JS fallback.
    #[no_mangle]
    pub extern "C" fn compile_js(length: i32) -> i32 {
        compile_mode(length, false, true, None, None)
    }

    /// Optional checked source-index ABI. Input is source bytes followed by
    /// logical-unit bytes, both bounded by the existing shared input capacity.
    #[no_mangle]
    pub extern "C" fn compile_index_facts_v1(length: i32, unit_length: i32) -> i32 {
        compile_mode(length, false, false, Some(unit_length), None)
    }

    fn index_facts(source: &str, unit: &str) -> Result<Vec<u8>, Diagnostic> {
        use crate::index_export::{self, FactsContext};
        let pos = Pos { line: 1, col: 1 };
        if !super::valid_index_unit(unit) {
            return Err(Diagnostic::new(pos, "E_INDEX_UNIT_ID", "invalid logical unit path"));
        }
        if source.starts_with('\u{feff}') || source.contains('\0') {
            return Err(Diagnostic::new(pos, "E_INDEX_SOURCE", "malformed source identity"));
        }
        if super::library::expand(source)? != source {
            return Err(Diagnostic::new(pos, "E_INDEX_PROFILE", "library-expanded units require dependency manifests"));
        }
        index_export::begin();
        let result = super::compile_inner(source, None);
        let records = index_export::finish();
        result?;
        if records.is_empty() {
            return Err(Diagnostic::new(pos, "E_INDEX_PROFILE", "compiler path has no recorded checked functions"));
        }
        let digest = crate::sha256::hex_digest(source.as_bytes());
        let ctx = FactsContext { unit, source, source_sha256: &digest,
            compiler: "atto-source.rs", compiler_version: super::COMPILER_VERSION,
            compiler_git_sha: None, rejected: None };
        let bytes = index_export::facts_lines(&records, &ctx).into_bytes();
        if bytes.len() > 1 << 20 {
            return Err(Diagnostic::new(pos, "E_INDEX_OUTPUT_LIMIT", "index receipt exceeds 1 MiB"));
        }
        Ok(bytes)
    }

    fn compile_mode(length: i32, strict: bool, javascript: bool, index_unit_length: Option<i32>, project_mode: Option<ProjectMode>) -> i32 {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.bytes = Vec::new();
            st.error = [0; ERROR_CAP];
            st.line = 0;
            st.col = 0;
            st.project_file = 0;
            let fail = |st: &mut State, d: Diagnostic| {
                let msg = d.render();
                let mut n = msg.len().min(ERROR_CAP - 1);
                while !msg.is_char_boundary(n) {
                    n -= 1;
                }
                st.error[..n].copy_from_slice(&msg.as_bytes()[..n]);
                st.line = d.pos.line;
                st.col = d.pos.col;
                1
            };
            let unit_length = index_unit_length.unwrap_or(0);
            if length < 0 || unit_length < 0 || length as usize > SOURCE_CAP
                || unit_length as usize > SOURCE_CAP - length as usize {
                return fail(
                    &mut st,
                    Diagnostic::new(
                        Pos { line: 1, col: 1 },
                        "E_SOURCE_LIMIT",
                        format!("source exceeds {SOURCE_CAP} UTF-8 bytes"),
                    ),
                );
            }
            // SAFETY: single-threaded wasm; the host wrote `length` bytes before calling.
            let input: &[u8] = unsafe {
                std::slice::from_raw_parts(std::ptr::addr_of!(INPUT).cast::<u8>(), length as usize)
            };
            // Project transport is binary; do not pass it to the single-source decoder.
            if let Some(mode) = project_mode {
                let result = match mode {
                    ProjectMode::OneHop => super::browser_project_v1::compile_request_located(input),
                    ProjectMode::Transitive => super::browser_project_v1::compile_request_transitive_located(input),
                    ProjectMode::Package => super::browser_project_v1::compile_package_request(input).map_err(
                        super::browser_project_v1::ProjectDiagnostic::from),
                };
                return match result {
                    Ok(bytes) => { st.bytes = bytes; 0 }
                    Err(d) => {
                        st.project_file = d.file_index.map_or(0, |i| u32::from(i) + 1);
                        fail(&mut st, d.diagnostic)
                    }
                };
            }
            let source = match std::str::from_utf8(input) {
                Ok(s) => s,
                Err(_) => {
                    return fail(
                        &mut st,
                        Diagnostic::new(Pos { line: 1, col: 1 }, "E_UTF8", "source is not valid UTF-8"),
                    )
                }
            };
            let result = if index_unit_length.is_some() {
                // SAFETY: the combined input lengths were checked before reading.
                let raw = unsafe { std::slice::from_raw_parts(
                    std::ptr::addr_of!(INPUT).cast::<u8>().add(length as usize), unit_length as usize) };
                match std::str::from_utf8(raw) {
                    Ok(unit) => index_facts(source, unit),
                    Err(_) => Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_INDEX_UNIT_ID", "logical unit is not UTF-8")),
                }
            } else if javascript { super::compile_js(source).map(String::into_bytes) }
              else if strict { super::compile_verified_strict(source) } else { super::compile(source) };
            match result {
                Ok(bytes) => {
                    if javascript && (bytes.is_empty() || bytes.len() > wasm::MAX_OUTPUT) {
                        return fail(&mut st, Diagnostic::new(Pos {line:1,col:1}, "E_OUTPUT_LIMIT", "generated ESM exceeds output budget or is empty"));
                    }
                    st.bytes = bytes;
                    0
                }
                Err(d) => fail(&mut st, d),
            }
        })
    }
}

/// Advisory carrier locality ranking; not guest placement.
pub mod carrier_topology;

/// Trusted host-only CPU execution credit prototype.
pub mod execution_credit_broker;

#[cfg(test)]
mod stdin_lease_trace_tests;
/// Serialized descriptor-local stdin broker, not guest lowering.
pub mod stdin_descriptor_broker;
