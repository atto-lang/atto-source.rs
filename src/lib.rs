//! AttoLang browser compiler: `.atto` source -> WebAssembly, itself built for
//! `wasm32-unknown-unknown` so the playground compiles entirely client-side.
//!
//! Syntax follows `docs/grammar.ebnf` of the Java reference compiler; `int`
//! follows the LLVM backend and spec chapter 17 (signed 64-bit, checked).
//! This is a subset compiler: every construct outside the admitted subset is
//! rejected with a diagnostic and never produces an artifact. See README.md.

#[cfg(not(target_arch = "wasm32"))]
pub mod left_right_metadata;
/// Proposed browser filesystem ABI gate; emits no Wasm guest imports.
pub mod browser_fs_abi_v1;
mod actor_init;
pub mod ast;
mod attributes;
pub mod atto_test;
pub mod build_config;
mod scalar_array;
mod pair_value;
/// Bounded cooperative receive profile with its own single-frame Wasm API.
pub mod actor_cooperate;
pub mod callback_contract;
/// Opt-in bounded typed recovery compiler; distinct from the browser panic ABI.
pub mod typed_overflow_wasm_v1;
/// Bounded actor DATA transport codec, not guest lowering.
pub mod actor_adt_data_wire_v1;
/// Serialized validated DATA copy-admission host mailbox.
pub mod actor_adt_mailbox_v1;
/// Bounded typed-IR application DATA effect closure.
pub mod actor_send_effect_graph;
/// Host-only bounded e-graph and equality-saturation reference; not lowerings.
pub mod egraph_reference;
/// Fixed AOT numeric performance probe registry and no-allocation counter reference.
pub mod perf_probe_registry;
#[cfg(not(target_arch = "wasm32"))]
pub mod index_facts;
/// Candidate HTTP async request/resume ABI; no guest imports until verified lowering.
pub mod browser_http_abi_v1;
// Internal runtime foundation only; no Atto source/guest ByteBuffer lowering yet.
mod owned_bytes_v1;
/// Versioned actor-owned scalar snapshot codec groundwork, not durable runtime.
pub mod actor_persistence;
pub mod durable_counter_actor;
/// Host-only SQLite ownership and completion admission; no guest imports enabled.
pub mod sqlite_owned_gate_v1;
#[cfg(all(feature = "sqlite-native-host-v1", target_os = "linux", target_pointer_width = "64"))]
pub mod sqlite_fenced_host_v1;
/// Bounded 32-bit actor slab heap (Offset32/Handle32), C++/wasm32 parity.
pub mod actor_slab_heap;
mod slab_owned_bytes;
/// Trusted synchronized host temporal slab adapter; not guest lowering.
pub mod actor_slab_temporal_heap;
/// Trusted logical host escrow ledger; not guest lowering or physical allocation.
pub mod mailbox_receipt_ledger_v1;
/// Restricted compiler-host identity-aware temporal CFG analysis.
pub mod temporal_identity_plan_v2;
/// Conservative compiler-host exclusive lexical candidate planner; no codegen authority.
pub mod exclusive_lexical_plan_v1;
/// Restricted compiler-host temporal CFG analysis, not guest lowering.
pub mod temporal_check_plan_v1;
/// Bounded static synchronous actor call graphs; not continuation lowering.
pub mod actor_stack_bound;
/// Opt-in checked scalar task work bounds, not physical execution time.
pub mod task_turn_bound;
pub mod actor_bounded_checkpoint_v2;
/// Pure typed scheduling policy planning; no guest or OS placement admission.
pub mod task_actor_scheduling_policy_v1;
/// Recognize and reject unlowered named collection layouts before Wasm emission.
pub mod collection_layout;
/// Target-ABI-agnostic checked scalar layout planning; no guest allocation.
pub mod collection_layout_plan;
/// Executable Rust storage kernel only; source-compiled guest admission remains gated.
pub mod collection_layout_storage;
pub mod collection_storage_placement;
pub mod collection_owner_arena;
/// Narrow genuine source-compiled scalar collection guest profile; all else fails closed.
pub mod collection_layout_guest;
pub mod layout_array_lower;
/// Bounded source-compiled immutable List<int> pattern guest.
pub mod list_pattern_guest;
/// Compile-time typed pattern fragment reference; not general guest lowering.
pub mod sequence_pattern_fragments;
/// Shared canonical generic binding for production and guest collection parsers.
pub mod collection_layout_type;
pub mod channel_width;
/// Staged compile-time bundle resolution; no guest admission.
pub mod parametric_bundle;
/// Pinned canonical typed AOT copy-plan admission (borrow-checker.rs PR #32).
/// Upstream candidate commit 8b4d90f6b31b6c11483b9025a5055d91079ce220.
/// Source Git blob c167fe483abed0d38d5c8a25777e529d705ba48c.
// The canonical verifier is imported byte-identically from the independent
// checker. Do not edit its SHA-pinned body for Clippy-only style changes.
#[allow(clippy::needless_return)]
pub mod copy_graph_v1;
pub mod borrow_export;
pub mod index_export;
pub mod interface_header;
pub mod coverage_export;
/// Compile-time admission of actor hot upgrades (CBC21 HU02, HU03).
pub mod actor_state_manifest_v1;
pub mod escape_new_site_seed;
mod index_scalar_cfg;
mod enum_scope;
mod extension_methods;
pub use index_scalar_cfg::compare_rewrite_v1 as compare_scalar_rewrite_v1;
/// Bounded single-root partial AttoIndex interchange.
pub mod error_root_wire;
mod gradual_scalar_audit;
pub mod allocation_census;
/// Partial diagnostic graph of checked IR, never a proof receipt.
pub mod error_path_census;
pub mod error_census_wire_v1;
pub mod loan_binding_census;
/// Checks that loan evidence and Wasm belong to one chosen source.
pub mod loan_output_check;
mod file_constants;
mod implicit_local_loan_profile;
/// Bounded compiler-host lifetime region solver; not guest admission.
pub mod lifetime_regions_v1;
/// Fail-closed compiler-core preflight for sealed Future-family ownership.
pub mod core_future_ownership;
mod checked_const_i64;
pub mod check;
/// Staged typed V2 call planning; not yet connected to executable lowering.
pub mod call_presence_v2;
/// Shape-only callable metadata plan; never authorizes guest lowering.
pub mod callable_metadata_plan_v1;
/// Opt-in literal-only metadata and restricted scalar source lowering.
pub mod callable_metadata_syntax_v1;
pub mod diag;
pub mod lsp_diagnostics;
pub mod generator_cfg;
pub mod generator_frame;
/// Typed stage-plan admission for lazy iterator/stream APIs (no executable ABI).
pub mod iterator_stream_admission;
pub mod lexer;
/// Declaration-only architecture metadata preview; not executable admission.
pub mod architecture_metadata_v1;
mod js_scalar;
pub mod library;
mod unpack;
mod shared_units;
pub mod io_shorthand;
pub mod detached_io;
pub mod parser;
/// Typed AI contract descriptors; host-only.
pub mod typed_ai;
mod raw_pointer_slot;
mod constructor_delegation_rank;
mod struct_value_guest;
mod bounded_set_guest;
mod bounded_sequence_guest;
/// Immutable profile-aware canonical names visible without explicit imports.
pub mod prelude;
/// Source-local scalar generic specialization before typed browser lowering.
pub mod scalar_generic;
/// Source-local coherent typeclasses: erase associated types and static method witnesses.
pub mod typeclass_witness;
mod contextual_ir;
mod contextual_specialization;
/// Closed-world, nonescaping Pointer<int> lexical read loan; general pointers remain gated.
pub mod pointer_local;
/// Checked single-source module functions; external imports remain unlinked.
pub mod module_lower;
mod module_names;
/// Bounded host-independent direct relative-file linker.
pub mod const_import_link;
pub mod import_link;
pub mod index_link;
/// Bounded in-memory project compiler transport; no filesystem or network access.
pub mod browser_project_v1;
mod project_body_origin;
pub mod import_v2;
pub mod import_tree;
pub mod static_import_graph;
/// Canonical bounded declaration identity v1 for incremental compiler metadata.
/// This identity is not itself cache admission or artifact reuse authority.
pub mod incremental_declaration_id;
mod direct_census_identity;
/// Checked physical layout metadata; does not admit guest reference operations.
pub mod ref_layout;
/// Four-byte CONTROL-plane generation12/slot20 codec; not an actor reference or guest heap.
pub mod control_ref32;
// Host-only substrates; no guest ownership or physical layout certification.
pub mod owner_arena;
/// Fixed-capacity Error root arena candidate; no guest or message-lifetime admission.
pub mod error_root_arena_v1;
pub mod actor_arena;
pub mod actor_terminal_drain;
/// Host-only serialized task polling meter; no guest checkpoint lowering.
pub mod host_cooperation_gate;
/// Native host-only ownership transfer; not guest or actor lowering.
#[cfg(not(target_arch = "wasm32"))]
pub mod supervisor_handoff_v1;
/// Native host-only retained error anchor; no guest lowering.
#[cfg(not(target_arch = "wasm32"))]
pub mod supervisor_anchor_v1;
pub mod actor_placement;
/// Bounded host-only select policy and advisory deadlines; no guest support.
pub mod ready_policy_state_v1;
pub mod layout_trace;
pub mod layout_plan;
/// Verified source-graph imports and canonical module identities.
pub mod linked_symbols;
pub mod linker;
pub mod package_graph;
mod package_imports;
pub mod package_resolver;
pub mod project_root_import;
mod verified_quantities;
mod measure_prelude;
mod allocation_guarantees;
pub mod verified_bounds;
pub mod units;
mod quantity_scale;
/// Lock-pinned registry namespaces and bounded offline direct-function guest linking.
pub mod registry_namespace;
#[cfg(target_os = "linux")]
mod secure_fs;
pub mod sha256;
/// Canonical cache-key envelope only; no artifact reuse authority.
pub mod compiler_cache_key;
pub mod incremental;
/// Version-pinned std.buffer candidate sources and fail-closed package admission.
pub mod std_buffer_gate;
/// Fail-closed monomorphic scalar Any specialization; no dynamic Any ABI.
pub mod any_type_lower;
/// Source-local scalar products use the checked class/constructor guest ABI.
pub mod shape_lower;
/// Bounded named immutable scalar aggregate type binding lowering.
mod named_aggregate_lower;
/// Identity-free value classes cannot be compiled as identity-bearing browser classes.
pub mod value_class_admission;
/// Compiler-only, non-emitting read-only projection witness preparation.
pub mod shape_witness;
/// Non-emitting all-member structural witness, including checked method signatures.
pub mod structural_member_witness;
/// Compiler-only static marker/brand constraints; no guest ABI.
pub mod structural_tags;
/// Checked source-local trait and class composition.
pub mod nominal_lower;
/// Fail-closed owned Dyn<I> monomorphic specialization; no polymorphic ABI.
pub mod dyn_lower;
/// Source-located actor/struct conformance admission; never an executable ABI.
pub mod nominal_contract_admission;
/// Checked actor-local interface receiver lowering; never external ActorRef dispatch.
pub mod actor_implements_lower;
/// Bounded actor protocol source analysis; no guest transition runtime yet.
pub mod actor_protocol_typestate;
/// Restricted source-derived protocol outcome metadata; no executable lowering.
pub mod protocol_unary_plan_v1;
/// Restricted protocol outcome CFG; no executable lowering.
pub mod protocol_unary_cfg_v1;
/// Logical protocol settlement instructions; not production MIR.
pub mod protocol_settlement_ir_v1;
/// Explicitly unlinked foreign prototypes and source-only exports.
pub mod visibility_lower;
/// Direct routine-only and statically specialized named callbacks.
pub mod routine_lower;
/// Bounded reference scheduler gate; not yet wired to guest Wasm execution.
pub mod state_admission;
/// Owner-thread-only bounded stdio admission; not a guest transport.
pub mod buffered_stdio;
/// Bounded host-locality selection and diagnostic counters.
pub mod locality_budget;
/// Fixed-capacity ready-slot list for serialized owner-lane dispatch.
pub mod ready_slots;
mod static_stdio_display;
/// Internal resolved-call effect closure; not guest continuation lowering.
pub mod runtime_parking_effects;
/// Opt-in native literal output qualification backend.
pub mod ordered_output;
pub mod target_syntax;
pub mod mutex_fast_guest;
pub mod mutex_using_preview_gate;
pub(crate) mod mutex_lease_hir_v1;
/// Bounded TaskScope and mutex waiter model for the host. Not connected to
/// guest imports or the active scheduler, and never part of the browser build.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
mod mutex_wait_queue_v1;
/// One token spelling for every function type.
mod function_type_spelling;
/// File-scoped namespace headers derived from a package-relative source path.
pub mod namespace;
pub(crate) mod namespace_units;
/// Opt-in tagged namespace recheck planning over checked interface facts.
pub mod namespace_recheck;
pub mod tuple_binding_admission;
pub mod tuple_binding_lower;
/// Static, fail-closed typed tuple element loans; no object guest ABI yet.
pub mod tuple_ownership_ir;
/// Bounded scalar slot admission; not yet wired to executable indexing.
pub mod sequence_index_plan;
mod sequence_index_guest;
/// Bounded scalar slot admission; not yet wired to executable indexing.
pub mod target_typed;
/// Restricted lexer-backed actor contract header witness; no execution authority.
pub mod actor_scalar_signature;
/// Isolated coroutine codegen; only the narrow scoped-resource profile is gated in.
pub mod v2;
/// Parse and reject unsupported top-level type declaration contracts before guest emission.
pub mod type_declarations;
/// Exact-i64 nominal interval and fixed-array dimension admission; no guest ABI yet.
pub mod newtype_const_generic_admission;
/// A closed, nominally checked source-local scalar i64 guest profile.
pub mod newtype_scalar_guest;
/// Bounded private Result<newtype,RangeError> runtime check guest lowering.
pub mod newtype_typed_ir;
pub mod newtype_runtime_guest;

pub mod wasm;
pub mod mobile_counter_abi_v1;
/// Opt-in closed two-argument mobile scalar guest profile.
pub mod mobile_step_v1;
mod counted_ready;
mod select_arms_v1;
/// Check the portable static select arms of a closed `main` and compile the result.
/// Contract: atto-spec/language/select-arms-portable-v1.md.
///
/// # Errors
/// The shared `E_SELECT_ARMS_*` line, or an ordinary compiler diagnostic.
pub fn compile_select_arms_v1(source: &str) -> Result<Vec<u8>, String> {
    compile(&select_arms_v1::lower(source)?).map_err(|d| d.to_string())
}
/// Explicit closed-world ready-only counted selection, no actor/worker scheduler.
pub fn compile_counted_ready_v1(source: &str) -> Result<Vec<u8>, Diagnostic> { counted_ready::compile(source) }
pub mod browser_worker;
mod bend_checked_sum;

pub use diag::{Diagnostic, Pos};
mod gradual_bounds;
pub use gradual_bounds::{BoundsPolicy, BoundsSite};

/// Verify fixed-array bounds in one callable while preserving checked Wasm.
pub fn compile_with_gradual_bounds(
    source: &str,
    selected: &str,
    policy: BoundsPolicy,
) -> Result<(Vec<u8>, Vec<BoundsSite>), Diagnostic> {
    gradual_bounds::compile(source, selected, policy)
}

pub const SOURCE_CAP: usize = 64 * 1024;

/// Host front end for closed struct values. No Wasm or JS artifact is emitted.
/// The native adapter still has to admit the typed IR to its own MIR subset.
pub fn check_closed_struct(source: &str) -> Result<check::TProgram, Diagnostic> {
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT", "struct source exceeds 64 KiB"));
    }
    let tokens = lexer::lex(source)?;
    if !matches!(tokens.first().map(|t| &t.tok), Some(lexer::Tok::Ident(s)) if s == "define") {
        return Err(Diagnostic::new(Pos::default(), "E_SYNTAX", "expected a struct declaration"));
    }
    check_struct_tokens(tokens)
}

fn check_struct_tokens(tokens: Vec<lexer::Token>) -> Result<check::TProgram, Diagnostic> {
    let pos = tokens[0].pos;
    let program = struct_value_guest::lower(tokens)?;
    let typed = check::check(&program)?;
    actor_stack_bound::verify(&typed)?;
    if typed.heap || typed.strings || !typed.actors.is_empty() {
        return Err(Diagnostic::new(pos, "E_UNSUPPORTED",
            "scalar struct lowering must not allocate a class, heap, string or actor"));
    }
    Ok(typed)
}

pub const ABI_VERSION: u32 = 2;
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Compile the opt-in owned Future cleanup/recovery continuation profile.
pub fn compile_owned_unwind_v1(source: &str) -> Result<Vec<u8>, Diagnostic> {
    wasm::owned_unwind_v1::compile(source)
}

/// Experimental bounded, synchronous sequence profile with one private Wasm
/// linear-memory slot. No library expansion, generic MIR or exported memory.
pub fn compile_sequence_heap32_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') {
        return Err(Diagnostic::new(Pos::default(), "E_SEQUENCE_SOURCE", "invalid bounded sequence source"));
    }
    let tokens=lexer::lex(source)?;
    sequence_index_guest::emit_heap32(&tokens)
}

/// Opt-in bounded growable Array guest using private bump storage within one page.
/// Returns status 0, 10 (index), or 12 (budget/reentry). No default ABI change.
pub fn compile_growing_array_heap32_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len()>SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0'){
        return Err(Diagnostic::new(Pos::default(),"E_SEQUENCE_SOURCE","invalid bounded sequence source"));
    }
    sequence_index_guest::emit_growing_heap32(&lexer::lex(source)?)
}

/// Opt-in bounded guest with one imported fixed page; trusted host owns backing.
pub fn compile_growing_array_host_backed_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    if source.len()>SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0'){
        return Err(Diagnostic::new(Pos::default(),"E_SEQUENCE_SOURCE","invalid bounded sequence source"));
    }
    sequence_index_guest::emit_growing_heap32_with_backing(&lexer::lex(source)?,true)
}

/// Compile a closed scalar task and return an opt-in typed-node work bound.
// Rejects unproven synchronous work; ordinary compile remains unchanged.
pub fn compile_with_task_turn_bound(source:&str)->Result<(Vec<u8>,Vec<task_turn_bound::TurnBound>),Diagnostic>{
    let expanded=library::expand(source)?;
    if expanded!=source||source.len()>SOURCE_CAP{return Err(Diagnostic::new(Pos::default(),"E_TASK_WORK_UNPROVEN","closed source only"));}
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(||Diagnostic::new(Pos::default(),"E_TASK_WORK_UNPROVEN","specialized emission unavailable"))?;
    let bounds=task_turn_bound::from_checked(&p)?;
    Ok((bytes,bounds))
}

/// Opt-in checked scalar root task with one imported fixed 16-page memory.
pub fn compile_host_backed_task_v1(source:&str)->Result<Vec<u8>,Diagnostic>{
    let deny=||Diagnostic::new(Pos::default(),"E_TASK_BACKING_PROFILE","closed bounded scalar root timer task only");
    if source.len()>SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){return Err(deny());}
    let expanded=library::expand(source)?;
    if expanded!=source{return Err(deny());}
    let mut typed=None;
    let _=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(deny)?;
    let bounds=task_turn_bound::from_checked(&p)?;
    if p.tasks.len()!=1||!p.heap||p.strings||!p.data.is_empty()||!p.globals.is_empty()||p.raise_tag||p.catch_depth
        ||bounds.iter().any(|b|b.max_typed_node_visits>1_000_000)
        ||p.tasks.iter().flat_map(|t|&t.steps).any(|s|matches!(s,check::TTaskStep::Suspend(op) if !matches!(op,check::TSuspend::Sleep(_)))){
        return Err(deny());
    }
    let bytes=wasm::emit_host_backed_task(&p);
    if bytes.len()>wasm::MAX_OUTPUT{return Err(deny());}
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
    let _session = crate::attributes::session();
    // Library expansion reports any unknown package generically. Give the
    // pinned std.buffer candidate its own precise diagnostic first.
    if source.len() <= SOURCE_CAP && source.contains("std.buffer") {
        std_buffer_gate::preflight(&lexer::lex(source)?)?;
    }
    let source = library::expand(source)?;
    compile_inner(&source, None)
}

/// Compile a suspending Wasm entry point with checked per-turn wake epochs.
/// The ordinary browser compiler keeps the original export surface.
pub fn compile_checked_task_wakes(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_TASK_WAKE_PROFILE", "closed scalar root timer task required");
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let _ = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let p = typed.ok_or_else(deny)?;
    if !p.task_main || p.tasks.len() != 1 || !p.heap || p.strings || !p.data.is_empty()
        || !p.globals.is_empty() || p.raise_tag || p.catch_depth || p.guest_eh
        || !p.imports.is_empty() || !p.actors.is_empty() || !p.generators.is_empty()
        || p.tasks.iter().flat_map(|t| &t.steps).any(|s| matches!(s, check::TTaskStep::Suspend(op) if !matches!(op, check::TSuspend::Sleep(_)))) {
        return Err(deny());
    }
    let bounds = task_turn_bound::from_checked(&p)?;
    if bounds.iter().any(|b| b.max_typed_node_visits > 1_000_000) { return Err(deny()); }
    let bytes = wasm::emit_checked_task_wakes(&p);
    if bytes.len() > wasm::MAX_OUTPUT { return Err(deny()); }
    Ok(bytes)
}

/// Opt-in closed scalar target for isolated hosts requiring one fixed private
/// memory. Ordinary compilation and all other output profiles remain unchanged.
pub fn compile_private_scalar_memory_v1(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let denied = |message: &str| Diagnostic::new(Pos { line: 1, col: 1 },
        "E_PRIVATE_SCALAR_MEMORY", message);
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') {
        return Err(denied("invalid closed source"));
    }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(denied("library expansion unsupported")); }
    let mut typed = None;
    let ordinary = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let p = typed.ok_or_else(|| denied("specialized lowering unsupported"))?;
    // Never discard metadata or substitute a different lowering path.
    if ordinary != wasm::emit(&p) {
        return Err(denied("ordinary artifact contains additional metadata"));
    }
    wasm::emit_private_scalar_memory_v1(&p).map_err(denied)
}

/// Canonical lossless logical unit identity shared by CLI facts, browser facts,
/// and scalar CFG receipts. Transport limits are enforced separately.
pub fn valid_index_unit(unit: &str) -> bool { index_scalar_cfg::valid_unit(unit) }

/// Compile a closed scalar guest and report its resolved calls, checked
/// arithmetic and loop sites. Unsupported programs fail closed.
pub fn compile_with_scalar_call_footprint(source:&str,unit:&str,git:&str)->Result<(Vec<u8>,String),Diagnostic>{
    if source.len()>SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0')||
        unit.len()>512||!index_scalar_cfg::valid_unit(unit)||!matches!(git.len(),40|64)||
        !git.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))||git.bytes().all(|b|b==b'0'){
        return Err(index_scalar_cfg::denied("invalid footprint identity"));
    }
    library::with_target_os(library::TargetOs::Posix,||{
        let expanded=library::expand(source)?;
        if expanded!=source{return Err(index_scalar_cfg::denied("expanded source unsupported"));}
        let mut typed=None;
        let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
        let program=typed.ok_or_else(||index_scalar_cfg::denied("specialized lowering has no footprint"))?;
        let report=index_scalar_cfg::emit_footprint(&program,source,unit,&bytes,git)?;
        Ok((bytes,report))
    })
}

/// Ordinary closed guest compile plus a bounded projection of its final checked IR.
/// Specialized emission paths that do not reach the capture hook fail closed.
pub fn compile_with_scalar_cfg(source: &str, unit: &str) -> Result<(Vec<u8>, String), Diagnostic> {
    if !index_scalar_cfg::fits_unit_receipt_budget(unit) {
        return Err(index_scalar_cfg::denied("receipt byte budget"));
    }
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


/// Compile normally and project the actual checked main IR. Specialized
/// paths without a capture are unsupported; no admission or lowering changes.
/// This is not an AttoIndex lexical path wire: the IR ordinal must not be
/// mistaken for a checked source declaration identity.
pub fn compile_with_error_path_census(source:&str)->Result<(Vec<u8>,error_path_census::Census),Diagnostic>{
    let (bytes,program)=capture_error_census(source)?;
    let census=error_path_census::from_checked(&program,source,&bytes)?;
    Ok((bytes,census))
}
/// Opt-in batch of 1..=64 distinct checked-function ordinals from one capture.
/// Output order follows selection. No source declaration correspondence,
/// interprocedural reachability, runtime occurrence or proof is asserted.
pub fn compile_with_error_path_censuses(source:&str,selected:&[u32])
    ->Result<(Vec<u8>,Vec<error_path_census::Census>),Diagnostic>{
    error_path_census::validate_selection(selected)?;
    let (bytes,program)=capture_error_census(source)?;
    let censuses=error_path_census::from_checked_selected(&program,source,&bytes,selected)?;
    Ok((bytes,censuses))
}
fn capture_direct_error_census(source:&str)->Result<(Vec<u8>,check::TProgram,Vec<direct_census_identity::DirectDecl>),Diagnostic>{
    let deny=error_path_census::denied;
    if source.len()>SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){
        return Err(deny("invalid source"));
    }
    if library::expand(source)?!=source{return Err(deny("library-expanded units require dependency manifests"));}
    let mut typed=None;let mut declarations=None;
    let bytes=compile_inner_mode_with_direct_declarations(source,None,false,WasmOutput::Plain,Some(&mut typed),Some(&mut declarations),None)?;
    Ok((bytes,typed.ok_or_else(||deny("missing checked IR"))?,declarations.ok_or_else(||deny("missing direct declarations"))?))
}
fn capture_error_census(source:&str)->Result<(Vec<u8>,check::TProgram),Diagnostic>{
    let deny=error_path_census::denied;
    if source.len()>SOURCE_CAP||source.starts_with('\u{feff}')||source.contains('\0'){
        return Err(deny("invalid source"));
    }
    let expanded=library::expand(source)?;
    if expanded!=source{return Err(deny("library-expanded units require dependency manifests"));}
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let program=typed.ok_or_else(||deny("specialized lowering has no checked IR capture"))?;
    Ok((bytes,program))
}

/// Emit four partial AttoIndex wires only for the narrow original-source
/// main identity that can be reconciled to the actual checked guest IR.
/// This does not establish error accountability or change admission.
pub fn compile_with_error_root_wire(source:&str,unit:&str)->Result<(Vec<u8>,error_root_wire::Bundle),Diagnostic>{
    let origin=error_root_wire::source_root(source)?;
    let (bytes,program)=capture_error_census(source)?;
    let bundle=error_root_wire::from_checked(&program,source,&bytes,unit,origin)?;
    Ok((bytes,bundle))
}


/// Opt-in diagnostic only. Uses the same checked guest capture and SSA
/// projection as the existing scalar CFG exporter. Guest bytes are unchanged;
/// neither the returned model results nor this API enable strict admission.
pub fn compile_with_gradual_scalar_audit(source: &str, unit: &str, selected: &str) -> Result<(Vec<u8>, String), Diagnostic> {
    if !index_scalar_cfg::fits_unit_receipt_budget(unit) {
        return Err(index_scalar_cfg::denied("receipt byte budget"));
    }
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

/// Check a closed source that may declare no `main` and return its typed
/// program. This is the `--check --index` library path; no artifact is returned.
pub(crate) fn check_library_program(source: &str) -> Result<check::TProgram, Diagnostic> {
    let denied = |message| Diagnostic::new(Pos { line: 1, col: 1 }, "E_HEADER_UNIT", message);
    if library::expand(source)? != source {
        return Err(denied("a unit that imports another library has no generated interface yet"));
    }
    index_export::begin_check_only();
    let mut typed = None;
    let checked = compile_inner_mode(source, None, false, false, Some(&mut typed));
    index_export::finish();
    checked?;
    typed.ok_or_else(|| denied("this language profile has no checked program to describe"))
}

/// Diagnostic census from the same checked program used for ordinary Wasm.
/// Only a closed acyclic straight-line normal-completion profile is admitted.
pub fn compile_with_allocation_census(source:&str)->Result<(Vec<u8>,allocation_census::Census),Diagnostic>{
    let expanded=library::expand(source)?;
    if expanded!=source||source.len()>SOURCE_CAP{return Err(Diagnostic::new(Pos::default(),"E_ALLOC_CENSUS","closed source only"))}
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(||Diagnostic::new(Pos::default(),"E_ALLOC_CENSUS","specialized emission unavailable"))?;
    let census=allocation_census::from_checked(&p)?;
    Ok((bytes,census))
}


/// Diagnostic normal-flow lifetime graph for a closed, nontrapping, single-assignment
/// scalar main, derived from the same checked IR used by ordinary emission.
/// This is not an allocation, ownership, or physical stack certificate.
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

/// Diagnostic Error root plan for closed straight-line checked main.
pub fn compile_with_error_exit_plan(source: &str) -> Result<(Vec<u8>, check::error_exit_plan_v1::Plan), Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_ERROR_EXIT_PLAN", "closed Error exit profile only");
    if source.len() > SOURCE_CAP { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let plan = check::error_exit_plan_v1::derive(&typed.ok_or_else(deny)?)?;
    Ok((bytes, plan))
}

/// Acyclic branching variant of the diagnostic frame graph. All reads
/// are initialized and nontrapping; loops, repeated definitions, ownership
/// and cleanup effects remain outside the supported profile.
pub fn compile_with_scalar_frame_cfg(source: &str) -> Result<(Vec<u8>, check::scalar_frame_events::FrameGraph), Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_FRAME_EVENTS", "closed scalar frame CFG only");
    if source.len() > SOURCE_CAP { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let graph = check::scalar_frame_events::derive_cfg(&typed.ok_or_else(deny)?)?;
    Ok((bytes, graph))
}

/// Bounded cyclic normal-flow scalar diagnostic; no physical storage change.
pub fn compile_with_scalar_loop_frame(source: &str) -> Result<(Vec<u8>, check::scalar_frame_events::FrameGraph), Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_FRAME_EVENTS", "closed scalar loop CFG only");
    if source.len() > SOURCE_CAP { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let graph = check::scalar_frame_events::derive_loop_cfg(&typed.ok_or_else(deny)?)?;
    Ok((bytes, graph))
}

/// Diagnostic checked arithmetic graph with separate success and trap exits.
pub fn compile_with_checked_trap_frame(source: &str) -> Result<(Vec<u8>, check::scalar_frame_events::CheckedTrapGraph), Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_FRAME_EVENTS", "closed checked scalar trap graph only");
    if source.len() > SOURCE_CAP { return Err(deny()); }
    let expanded = library::expand(source)?;
    if expanded != source { return Err(deny()); }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let graph = check::scalar_frame_events::derive_checked_trap(&typed.ok_or_else(deny)?)?;
    Ok((bytes, graph))
}

/// Diagnostic provenance for actual checked straight-line main loan bindings.
/// Normal compile semantics and guest bytes are unchanged.
/// Compatibility diagnostic: closed generic loan specializations may use
/// a separately parsed lowered witness. For original-source qualification,
/// use compile_with_original_source_loan_binding_census instead.
pub fn compile_with_loan_binding_census(source:&str)->Result<(Vec<u8>,Vec<loan_binding_census::Binding>),Diagnostic>{
    compile_loan_binding_census_mode(source,false)
}

/// Strict original-source diagnostic: no specialization witness fallback.
/// Still a narrow diagnostic, not a production source-to-emission proof.
pub fn compile_with_original_source_loan_binding_census(source:&str)->Result<(Vec<u8>,Vec<loan_binding_census::Binding>),Diagnostic>{
    compile_loan_binding_census_mode(source,true)
}
fn compile_loan_binding_census_mode(source:&str,original_only:bool)->Result<(Vec<u8>,Vec<loan_binding_census::Binding>),Diagnostic>{
    if source.len()>SOURCE_CAP{return Err(Diagnostic::new(Pos::default(),"E_LOAN_CENSUS","closed source only"))}
    let expanded=library::expand(source)?;
    if expanded!=source{return Err(Diagnostic::new(Pos::default(),"E_LOAN_CENSUS","closed source only"))}
    let witness=if original_only{loan_binding_census::source_witness(source)?}
        else{loan_binding_census::compatibility_witness(source)?};
    let _guard=loan_binding_census::Guard::begin()?;
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(||Diagnostic::new(Pos::default(),"E_LOAN_CENSUS","specialized emission unavailable"))?;
    let bindings=loan_binding_census::reconcile_with_source(&p,_guard.finish()?,&witness)?;
    Ok((bytes,bindings))
}

/// Current-main diagnostic export for closed straight-line shared-class loans.
/// This returns the same guest bytes as ordinary compilation. The manifest
/// is not a production safety certificate or a complete program effect census.
pub fn compile_with_shared_class_loan_wire(source:&str)->Result<(Vec<u8>,String),Diagnostic>{
    if source.len()>SOURCE_CAP{return Err(Diagnostic::new(Pos::default(),"E_LOAN_CENSUS","closed source only"))}
    let expanded=library::expand(source)?;
    if expanded!=source{return Err(Diagnostic::new(Pos::default(),"E_LOAN_CENSUS","closed source only"))}
    // The two closed generic loan forms have a wire too, so accept their lowered witness.
    let witness=loan_binding_census::compatibility_witness(source)?;
    let _guard=loan_binding_census::Guard::begin()?;
    let mut typed=None;
    let bytes=compile_inner_mode(&expanded,None,false,false,Some(&mut typed))?;
    let p=typed.ok_or_else(||Diagnostic::new(Pos::default(),"E_LOAN_CENSUS","specialized emission unavailable"))?;
    let bindings=loan_binding_census::reconcile_with_source(&p,_guard.finish()?,&witness)?;
    let wire=loan_binding_census::export_shared_class_wire(&p,&bindings)?;
    Ok((bytes,wire))
}

/// Opt-in synchronous scalar function-entry coverage. Reuse the ordinary
/// admission/lowering pipeline and select instrumentation at the final typed
/// emission boundary. Specialized emission paths fail closed.
pub fn compile_function_coverage(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let source = library::expand(source)?;
    compile_inner_mode(&source, None, false, true, None)
}

/// Full coverage candidate: exact closed source only; no linked or expanded inputs.
/// The CLI owns the recorder lifecycle and validates the emitted map before publication.
pub fn compile_full_coverage(source: &str, logical_path: &std::path::Path) -> Result<Vec<u8>, Diagnostic> {
    if !coverage_export::enabled() || library::expand(source)? != source {
        return Err(coverage_unsupported());
    }
    let bytes = compile_inner_mode(source, Some(logical_path), false, false, None)?;
    // Default deny: a specialized emitter that returns early never reached the
    // instrumented path, so its output has no counters.
    if !coverage_export::admitted() { return Err(coverage_unsupported()); }
    Ok(bytes)
}

pub(crate) fn coverage_unsupported() -> Diagnostic {
    Diagnostic::new(Pos { line: 1, col: 1 }, "E_COVERAGE_UNSUPPORTED",
        "coverage is not available for this program: generators, tasks, JavaScript output and specialized emitters are not instrumented, and --coverage=functions accepts only scalar programs")
}

/// Return the ordinary checked, synchronous program to an in-process
/// backend. The caller must still admit each IR operation for its target.
/// No serialized IR input or executable guest is accepted by this API.
pub fn check_hosted_ir(source: &str) -> Result<check::TProgram, Diagnostic> {
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT", "source exceeds 64 KiB"));
    }
    let _session = crate::attributes::session();
    let expanded = library::expand(source)?;
    let mut program = None;
    compile_inner_mode_with_direct_declarations(&expanded, None, false, WasmOutput::CheckedIr,
        Some(&mut program), None, None)?;
    program.ok_or_else(|| WasmOutput::CheckedIr.unsupported())
}

/// Compile the checked scalar ESM profile; unsupported IR fails closed.
pub fn compile_js(source: &str) -> Result<String, Diagnostic> {
    build_config::with_javascript(|| {
        let source = library::expand(source)?;
        let bytes = compile_inner_target(&source, None, true)?;
        String::from_utf8(bytes).map_err(|_| js_scalar::unsupported())
    })
}

/// Explicit single-file namespace-v2 entrypoint. File/default/omitted
/// are identical; named/folder membership remains a package-linker concern.
/// Uses the existing checked compiler, never a second guest emitter.
pub fn compile_namespace_file_v2(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let _session = crate::attributes::session();
    let prepared = namespace::prepare_file_v2(source)?;
    let tokens = lexer::lex(&prepared)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    reject_unlowered_protocol(&tokens)?;
    if let Some(completed) = target_syntax::complete_file_classes_v2(&tokens)? {
        return compile_prelexed_target(completed, None, false);
    }
    compile(&prepared)
}

/// Same single-file profile for the existing checked JavaScript emitter.
pub fn compile_js_namespace_file_v2(source: &str) -> Result<String, Diagnostic> {
    build_config::with_javascript(|| compile_js_namespace_file(source))
}

fn compile_js_namespace_file(source: &str) -> Result<String, Diagnostic> {
    let _session = crate::attributes::session();
    let prepared = namespace::prepare_file_v2(source)?;
    let tokens = lexer::lex(&prepared)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    reject_unlowered_protocol(&tokens)?;
    if let Some(completed) = target_syntax::complete_file_classes_v2(&tokens)? {
        return String::from_utf8(compile_prelexed_target(completed, None, true)?)
            .map_err(|_| js_scalar::unsupported());
    }
    compile_js(&prepared)
}

/// Opt-in verified scalar profile. The ordinary compiler and linked-source
/// paths remain unchanged. Strict requests never fall back to ordinary emission.
pub fn compile_verified_strict(source: &str) -> Result<Vec<u8>, Diagnostic> {
    let pos = Pos { line: 1, col: 1 };
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(pos, "E_SOURCE_LIMIT", "source exceeds strict input cap"));
    }
    let tokens = lexer::lex(source)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    reject_unlowered_protocol(&tokens)?;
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
    let mut origin = None;
    compile_with_import_origin(source, logical_path, load, &mut origin).map_err(|d| {
        match origin.as_deref().and_then(std::path::Path::to_str) {
            Some(file) => d.in_file(file),
            None => d,
        }
    })
}

pub(crate) fn compile_with_import_origin<F>(
    source: &str, logical_path: &std::path::Path, load: F,
    origin: &mut Option<std::path::PathBuf>,
) -> Result<Vec<u8>, Diagnostic>
where F: FnMut(&std::path::Path) -> std::io::Result<String> {
    compile_with_import_links(source, logical_path, load, origin, Vec::new(), &mut Default::default())
}

/// `extra` holds already-linked declarations appended after the entry's own;
/// `body_origins` receives the original file and name of every linked function.
/// Both are empty for ordinary compilation.
pub(crate) fn compile_with_import_links<F>(
    source: &str, logical_path: &std::path::Path, mut load: F,
    origin: &mut Option<std::path::PathBuf>, extra: Vec<lexer::Token>,
    body_origins: &mut project_body_origin::Bodies,
) -> Result<Vec<u8>, Diagnostic>
where F: FnMut(&std::path::Path) -> std::io::Result<String> {
    *origin = Some(logical_path.to_owned());
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_SOURCE_LIMIT",
            format!("source exceeds {SOURCE_CAP} UTF-8 bytes")));
    }
    let _session = attributes::session();
    attributes::begin();
    let lexical = lexer::lex(source)?;
    // Reject unlinked std.buffer before the relative-file loader can reject
    // its package syntax ambiguously; this must never ask for a host fallback.
    std_buffer_gate::preflight(&lexical)?;
    reject_unlowered_ensemble_publication(&lexical)?;
    parser::Parser::check_named_stage_profile(&lexical)?;
    reject_unlowered_protocol(&lexical)?;
    if !borrow_export::enabled() && typed_overflow_wasm_v1::division_handler(&lexical) {
        attributes::require_settled()?;
        return typed_overflow_wasm_v1::compile_browser(source);
    }
    *origin = None;
    if source_local_nominals(&lexical) && lexical.windows(2).any(|pair| matches!(
        (&pair[0].tok, &pair[1].tok), (lexer::Tok::Ident(a), lexer::Tok::Ident(b))
        if a == "define" && b == "newtype")) {
        return compile_inner(source, Some(logical_path));
    }
    // Named stage lowering is closed-file only; bypass the cross-file linker.
    if parser::Parser::has_named_stage(&lexical) {
        return compile_inner(source, Some(logical_path));
    }
    // The closed scoped-resource profile is compiler-owned, not a file or
    // external package link (#1654): same admission as the browser entry.
    if is_scoped_span_guest(&lexical)? {
        return compile_with_path(source, logical_path);
    }
    if raw_pointer_slot::present(&lexical) {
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
    if verified_quantities::scalar_contract_header(&lexical) || typed_quantity_header(&lexical)
        || measure_prelude::requested(source, &lexical) {
        return compile_inner(source, Some(logical_path));
    }
    // A proven complete single-file ready-mutex program cannot load another
    // file. Retain the ordinary checked single-file entry, as above; never
    // waive project provenance for an imported or partially matched program.
    if !lexical.iter().any(|t| matches!(&t.tok, lexer::Tok::Ident(n) if n == "import" || n == "use"))
        && matches!(mutex_fast_guest::try_lower(&lexical), Ok(Some(_))) {
        return compile_inner(source, Some(logical_path));
    }
    let capture_borrow = borrow_export::enabled();
    let mut provider_sources = std::collections::BTreeMap::new();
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
        if capture_borrow && !provider_sources.contains_key(path) {
            let canonical = path.iter().map(|part| part.to_str()).collect::<Option<Vec<_>>>()
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData,
                    "borrow reports require UTF-8 dependency paths"))?.join("/");
            let unit_id = provider_sources.len() + 2;
            provider_sources.insert(path.to_owned(), std::sync::Arc::new(borrow_export::SourceOrigin {
                path: canonical, sha256: sha256::hex_digest(loaded.as_bytes()), unit_id,
            }));
        }
        Ok(loaded)
    };
    let expanded = library::expand_for_file_linker(source)?;
    let unchanged = expanded == source;
    let source = expanded;
    // Bounded relative-file scalar `import const` can substitute only
    // verified literal values, before the existing checker and guest emitter.
    // Environment-backed initialization still fails closed.
    let mut substituted = false;
    let mut return_origins = import_link::ReturnOrigins::new();
    let lowered = match const_import_link::lower(&source, logical_path, &mut checked_load)? {
        Some(constants) if !constants.has_function_imports => {
            // Const substitution changes the evidence source; no original body
            // mapping is available in this lane.
            let tokens = index_link::with_extra(constants.tokens, extra);
            let compile = || compile_prelexed(tokens, Some(logical_path));
            return if capture_borrow {
                borrow_export::with_import_origins(Default::default(), true, compile)
            } else { compile() };
        }
        Some(constants) => {
            substituted = true;
            let mut providers = constants.providers;
            let load_once = |path: &std::path::Path| match providers.remove(path) {
                Some(source) => Ok(source),
                None => checked_load(path),
            };
            import_link::lower_tokens_with_origin(constants.tokens, logical_path, load_once,
                origin, &mut return_origins, body_origins)
        }
        None => import_link::lower_with_origin(&source, logical_path, checked_load,
            origin, &mut return_origins, body_origins),
    };
    if !unchanged { *origin = None; return_origins.clear(); }
    let tokens = index_link::with_extra(lowered?, extra);
    *origin = None;
    // The index lane still needs to know where each function came from, but
    // diagnostics cannot be attributed through an expanded library source.
    let unattributed = project_body_origin::Bodies::new();
    let body_origins = if unchanged { &*body_origins } else { &unattributed };
    let mut checked_origin = None;
    let mut evidence_origins = borrow_export::ImportOrigins::new();
    if capture_borrow {
        for (symbol, (path, _, _)) in body_origins {
            if let Some(provider) = provider_sources.get(path) {
                evidence_origins.insert(symbol.clone(), provider.clone());
            }
        }
    }
    let compile = || compile_prelexed_mode(tokens, Some(logical_path), false, false, None, Some((body_origins, &mut checked_origin)));
    let result = if capture_borrow {
        borrow_export::with_import_origins(evidence_origins, !unchanged || substituted, compile)
    } else { compile() };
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

/// Check tokens the index linker already combined from several files.
pub(crate) fn compile_linked_tokens(tokens: Vec<lexer::Token>, logical_path: &std::path::Path,
    bodies: &project_body_origin::Bodies) -> Result<Vec<u8>, Diagnostic> {
    compile_prelexed_mode(tokens, Some(logical_path), false, false, None, Some((bodies, &mut None)))
}

// Select the typed lane for file-leading dimension/unit declarations followed
// by a scalar refinement alias or a standalone public main. Alias-free
// quantities use the same checked IR emitter, never the retired closed-expression
// evaluator. Do not scan function bodies or hijack arbitrary type declarations.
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
    if i != 0 && word(i, "pub") && word(i + 1, "fnc") && word(i + 2, "main")
        && tokens.get(i + 3).is_some_and(|t| t.tok == Tok::LParen)
        && tokens.get(i + 4).is_some_and(|t| t.tok == Tok::RParen)
        && tokens.get(i + 5).is_some_and(|t| t.tok == Tok::Arrow)
        && word(i + 6, "int") {
        return true;
    }
    word(i, "type") &&
        tokens.get(i + 1).is_some_and(|t| matches!(&t.tok, Tok::Ident(_))) &&
        tokens.get(i + 2).is_some_and(|t| t.tok == Tok::Assign) &&
        (word(i + 3, "int") || word(i + 3, "i64") || word(i + 3, "i32")) &&
        word(i + 4, "where")
}

// The canonical Ensemble publication fixture is not yet a lowered typed Topic
// call in this compiler. Match real lexer tokens (not comments or strings).
// Do not reserve the ordinary method name try_publish: this narrow candidate
// gate is limited to the share-bang publication shape.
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

fn compile_inner(source: &str, logical_path: Option<&std::path::Path>)
    -> Result<Vec<u8>, Diagnostic> {
    compile_inner_target(source, logical_path, false)
}

fn compile_inner_target(source: &str, logical_path: Option<&std::path::Path>, javascript: bool)
    -> Result<Vec<u8>, Diagnostic> {
    compile_inner_mode(source, logical_path, javascript, false, None)
}

fn compile_inner_mode(source: &str, logical_path: Option<&std::path::Path>, javascript: bool, coverage: bool, capture: Option<&mut Option<check::TProgram>>)
    -> Result<Vec<u8>, Diagnostic> {
    compile_inner_mode_with_direct_declarations(source,logical_path,javascript,WasmOutput::from_coverage(coverage),capture,None,None)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum WasmOutput {
    Plain,
    CheckedIr,
    Coverage,
    CheckedWakes,
}

impl WasmOutput {
    fn from_coverage(coverage: bool) -> Self {
        if coverage { Self::Coverage } else { Self::Plain }
    }

    fn unsupported(self) -> Diagnostic {
        if self == Self::CheckedIr {
            return Diagnostic::new(Pos::default(), "E_CHECKED_IR_PROFILE",
                "this source requires a specialized target or runtime");
        }
        if self == Self::CheckedWakes {
            return Diagnostic::new(Pos { line: 1, col: 1 }, "E_TASK_WAKE_PROFILE",
                "checked wake epochs require a suspending Wasm main in the ordinary task compiler");
        }
        coverage_unsupported()
    }
}

// Static protocol inspection is deliberately before specialized emitters.
// A checked source graph is not a runtime capability.
fn reject_unlowered_protocol(tokens: &[lexer::Token]) -> Result<(), Diagnostic> {
    if actor_protocol_typestate::inspect_tokens(tokens)?.is_some() {
        return Err(Diagnostic::new(tokens[0].pos, "E_PROTOCOL_RUNTIME_UNSUPPORTED",
            "protocol source passed static preflight, but authenticated state transitions, correlated replies and affine guest lowering are not yet implemented"));
    }
    Ok(())
}
fn compile_inner_mode_with_direct_declarations(source: &str, logical_path: Option<&std::path::Path>, javascript: bool, output: WasmOutput,
    capture: Option<&mut Option<check::TProgram>>, direct: Option<&mut Option<Vec<direct_census_identity::DirectDecl>>>, policy: Option<&callback_contract::Contract>)
    -> Result<Vec<u8>, Diagnostic> {
    compile_collecting_warnings(source, logical_path, javascript, output, capture, direct, policy, None, parser::LanguageVersion::Legacy)
}

pub fn compile_with_version(source: &str, version: parser::LanguageVersion) -> Result<Vec<u8>, Diagnostic> {
    compile_with_diagnostics(source, version).map(|(wasm, _)| wasm)
}

pub fn compile_with_diagnostics(source: &str, version: parser::LanguageVersion)
    -> Result<(Vec<u8>, Vec<Diagnostic>), Diagnostic> {
    let mut warnings = Vec::new();
    let source = library::expand(source)?;
    let wasm = compile_collecting_warnings(&source, None, false, WasmOutput::Plain,
        None, None, None, Some(&mut warnings), version)?;
    Ok((wasm, warnings))
}

#[allow(clippy::too_many_arguments)]
fn compile_collecting_warnings(source: &str, logical_path: Option<&std::path::Path>, javascript: bool, output: WasmOutput,
    capture: Option<&mut Option<check::TProgram>>, direct: Option<&mut Option<Vec<direct_census_identity::DirectDecl>>>, policy: Option<&callback_contract::Contract>,
    warnings: Option<&mut Vec<Diagnostic>>, version: parser::LanguageVersion)
    -> Result<Vec<u8>, Diagnostic> {
    let _session = attributes::session();
    attributes::begin();
    let bytes = compile_source(source, logical_path, javascript, output, capture, direct, policy, warnings, version)?;
    attributes::require_settled()?;
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn compile_source(source: &str, logical_path: Option<&std::path::Path>, javascript: bool, output: WasmOutput,
    capture: Option<&mut Option<check::TProgram>>, direct: Option<&mut Option<Vec<direct_census_identity::DirectDecl>>>, policy: Option<&callback_contract::Contract>,
    warnings: Option<&mut Vec<Diagnostic>>, version: parser::LanguageVersion)
    -> Result<Vec<u8>, Diagnostic> {
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_SOURCE_LIMIT",
            format!("source exceeds {SOURCE_CAP} UTF-8 bytes"),
        ));
    }
    let tokens = lexer::lex(source)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    reject_unlowered_protocol(&tokens)?;
    parser::Parser::check_named_stage_profile(&tokens)?;
    if !javascript && output == WasmOutput::Plain && capture.is_none() && direct.is_none()
        && policy.is_none() && !borrow_export::enabled() && version == parser::LanguageVersion::Legacy
        && typed_overflow_wasm_v1::division_handler(&tokens) {
        return typed_overflow_wasm_v1::compile_browser(source);
    }
    let measurement = measure_prelude::requested(source, &tokens);
    // A specialized entry must never bypass the callback contract.
    if policy.is_some() && (measurement || !source_local_nominals(&tokens)) {
        return Err(Diagnostic::new(Pos::default(), "E_CALLBACK_PROFILE",
            "callback verification requires a closed scalar source"));
    }
    if (output != WasmOutput::Plain || coverage_export::enabled()) && (measurement || contextual_specialization::present(&tokens)
        || raw_pointer_slot::present(&tokens)
        || allocation_guarantees::present(&tokens)
        || verified_quantities::scalar_contract_header(&tokens)
        || typed_quantity_header(&tokens)) {
        return Err(output.unsupported());
    }
    if contextual_specialization::present(&tokens) {
        return compile_prelexed_target(tokens, logical_path, javascript);
    }
    if raw_pointer_slot::present(&tokens) {
        if javascript { return Err(js_scalar::unsupported()); }
        let lowered = raw_pointer_slot::lower_slot(tokens, source)?;
        return compile_prelexed_target(lowered, logical_path, false);
    }
    if allocation_guarantees::present(&tokens) {
        if javascript { return Err(js_scalar::unsupported()); }
        return allocation_guarantees::compile(tokens);
    }
    if measurement {
        if javascript { return Err(js_scalar::unsupported()); }
        return measure_prelude::compile(source);
    }
    // Admit bounded typed quantity/refinement sources and explicitly
    // contracted private scalar headers. The typed lowerer checks the entire
    // file; errors never fall back to the ordinary parser or host evaluation.
    if verified_quantities::scalar_contract_header(&tokens) || typed_quantity_header(&tokens) {
        if javascript { return Err(js_scalar::unsupported()); }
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
    let local = source_local_nominals(&tokens);
    let tokens = if matches!(
        tokens.first(),
        Some(lexer::Token { tok: lexer::Tok::Ident(name), .. }) if name == "import"
    ) && tokens.windows(2).any(|pair| matches!((&pair[0].tok, &pair[1].tok),
        (lexer::Tok::Ident(from), lexer::Tok::Str(path)) if from == "from"
            && crate::import_link::TEST_SCALAR_ALIASES.contains(&path.as_str()))) {
        // The single-source/browser API can resolve compiler-owned .atto
        // libraries, but NEVER implicit filesystem imports. Real relative
        // source loading still requires compile_with_imports + a trusted loader.
        import_link::lower(source, logical_path.unwrap_or(std::path::Path::new("main.atto")), |_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "relative imports require a trusted project loader",
            ))
        })?
    } else {
        tokens
    };
    let input = match policy {
        Some(contract) => CompilerInput::Contract(tokens, contract),
        None if local => CompilerInput::Local(tokens),
        None => CompilerInput::Linked(tokens),
    };
    compile_prelexed_mode_with_direct(input,logical_path,javascript,output,capture,None,direct.map(|slot|(source,slot)),warnings,version)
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
                if parser::is_reserved(alias)||(alias!="stdio"&&check::reserved_top_level_function_name(alias))||alias.starts_with("__"){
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

/// Existing nominal and export preflights recognize the legacy prefix.
/// Normalize only the exact class-header spelling before those passes;
/// retain lexical positions and leave other declaration kinds untouched.
fn normalize_define_pub_class(tokens: &mut [lexer::Token]) -> Result<(), Diagnostic> {
    let is_word = |token: &lexer::Token, word: &str| {
        matches!(&token.tok, lexer::Tok::Ident(value) if value == word)
    };
    for i in 0..tokens.len().saturating_sub(2) {
        if is_word(&tokens[i], "define")
            && is_word(&tokens[i + 1], "pub")
            && is_word(&tokens[i + 2], "class")
        {
            if i > 0 && is_word(&tokens[i - 1], "pub") {
                return Err(Diagnostic::new(tokens[i].pos, "E_SYNTAX",
                    "duplicate public class visibility"));
            }
            tokens[i].tok = lexer::Tok::Ident("pub".into());
            tokens[i + 1].tok = lexer::Tok::Ident("define".into());
        }
    }
    Ok(())
}

fn source_local_nominals(tokens: &[lexer::Token]) -> bool {
    !tokens.iter().any(|t| matches!(&t.tok, lexer::Tok::Ident(w)
        if matches!(w.as_str(), "use" | "import" | "module" | "namespace")))
}

/// Compile a closed scalar module with a checked durable transition export.
pub fn compile_durable_scalar(source: &str) -> Result<Vec<u8>, Diagnostic> {
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT", "durable scalar source exceeds source cap"));
    }
    let mut captured = None;
    compile_inner_mode(source, None, false, false, Some(&mut captured))?;
    let typed = captured.ok_or_else(|| Diagnostic::new(Pos::default(), "E_DURABLE_SCALAR_ABI",
        "expected a checked scalar program"))?;
    use ast::Type;
    let bad = || Diagnostic::new(Pos { line: 1, col: 1 }, "E_DURABLE_SCALAR_ABI",
        "requires a stateless, import-free scalar module with durable_transition(int,int,int)->int");
    if typed.task_main || !typed.tasks.is_empty() || !typed.imports.is_empty() || !typed.globals.is_empty() ||
        !typed.actors.is_empty() || !typed.generators.is_empty() ||
        !typed.data.is_empty() || typed.heap || typed.strings || typed.guest_eh ||
        typed.raise_tag || typed.catch_depth ||
        typed.funcs.iter().any(|f| !matches!(f.ret, Type::Int | Type::Bool | Type::Void) ||
            f.params.iter().chain(f.locals.iter()).any(|t| !matches!(t, Type::Int | Type::Bool))) {
        return Err(bad());
    }
    let mut candidates = typed.funcs.iter().enumerate().filter(|(_, f)| f.name == "durable_transition");
    let (idx, entry) = candidates.next().ok_or_else(bad)?;
    if candidates.next().is_some() || entry.params.as_slice() != [Type::Int; 3] ||
        entry.ret != Type::Int {
        return Err(bad());
    }
    let bytes = wasm::emit_durable_scalar(&typed, idx as u32);
    if bytes.len() > wasm::MAX_OUTPUT { return Err(bad()); }
    Ok(bytes)
}

fn compile_prelexed(tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>)
    -> Result<Vec<u8>, Diagnostic> {
    compile_prelexed_target(tokens, logical_path, false)
}

fn compile_prelexed_target(tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>, javascript: bool)
    -> Result<Vec<u8>, Diagnostic> {
    compile_prelexed_mode(tokens, logical_path, javascript, false, None, None)
}

type ReturnOrigin<'a> = (&'a project_body_origin::Bodies, &'a mut Option<(String, Pos, bool)>);

fn compile_prelexed_mode(tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>, javascript: bool, coverage: bool, capture: Option<&mut Option<check::TProgram>>, return_origin: Option<ReturnOrigin<'_>>)
    -> Result<Vec<u8>, Diagnostic> {
    compile_prelexed_mode_with_direct(CompilerInput::Linked(tokens),logical_path,javascript,WasmOutput::from_coverage(coverage),capture,return_origin,None,None,parser::LanguageVersion::Legacy)
}
// Only an unlinked local source can introduce private nominal identities.
enum CompilerInput<'a> {
    Contract(Vec<lexer::Token>, &'a callback_contract::Contract<'a>),
    Local(Vec<lexer::Token>),
    Linked(Vec<lexer::Token>),
}
#[allow(clippy::too_many_arguments)]
fn compile_prelexed_mode_with_direct(input:CompilerInput,logical_path:Option<&std::path::Path>,javascript:bool,output:WasmOutput,
    capture:Option<&mut Option<check::TProgram>>,return_origin:Option<ReturnOrigin<'_>>,
    direct:Option<(&str,&mut Option<Vec<direct_census_identity::DirectDecl>>)>,
    warnings: Option<&mut Vec<Diagnostic>>, version: parser::LanguageVersion)
    -> Result<Vec<u8>,Diagnostic>{
    let _session = attributes::session();
    let bytes = compile_tokens(input, logical_path, javascript, output, capture, return_origin, direct, warnings, version)?;
    attributes::require_settled()?;
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn compile_tokens(input:CompilerInput,logical_path:Option<&std::path::Path>,javascript:bool,output:WasmOutput,
    capture:Option<&mut Option<check::TProgram>>,return_origin:Option<ReturnOrigin<'_>>,
    direct:Option<(&str,&mut Option<Vec<direct_census_identity::DirectDecl>>)>,
    mut warnings: Option<&mut Vec<Diagnostic>>, version: parser::LanguageVersion)
    -> Result<Vec<u8>,Diagnostic>{
    let (mut tokens, allow_source_local_nominals, policy) = match input {
        CompilerInput::Contract(tokens, contract) => (tokens, false, Some(contract)),
        CompilerInput::Local(tokens) => (tokens, true, None),
        CompilerInput::Linked(tokens) => (tokens, false, None),
    };
    // Unsafe guest admission precedes every rewrite and lowering lane.
    lexer::reject_unsafe_guest_tokens(&tokens)?;
    normalize_define_pub_class(&mut tokens)?;
    let activations = extension_methods::take_activations(&mut tokens);
    let extensions = extension_methods::lower(&mut tokens)?;
    reject_unlowered_ensemble_publication(&tokens)?;
    reject_unlowered_protocol(&tokens)?;
    parser::Parser::check_named_stage_profile(&tokens)?;
    if direct.is_some() && parser::Parser::has_named_stage(&tokens) {
        return Err(Diagnostic::new(tokens[0].pos, "E_UNSUPPORTED", "named stages require a verified source identity census"));
    }
    if coverage_export::enabled() && (contextual_specialization::present(&tokens) || allocation_guarantees::present(&tokens)) {
        return Err(coverage_unsupported());
    }
    if contextual_specialization::present(&tokens) {
        let typed = contextual_specialization::checked_program(tokens)?;
        actor_stack_bound::verify(&typed)?;
        if javascript { return js_scalar::emit(&typed).map(String::into_bytes); }
        let bytes = wasm::emit(&typed);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    if raw_pointer_slot::present(&tokens) {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_POINTER_SLOT_PROFILE", "reusable slots require the original closed source"));
    }
    if allocation_guarantees::present(&tokens) {
        if javascript { return Err(js_scalar::unsupported()); }
        return allocation_guarantees::compile(tokens);
    }
    if let Some(program) = bend_checked_sum::try_lower(&tokens)? {
        if javascript { return Err(js_scalar::unsupported()); }
        let typed = check::check(&program)?;
        actor_stack_bound::verify(&typed)?;
        let bytes = wasm::emit(&typed);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(tokens[0].pos, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }

    let original_tokens = namespace::normalize(&tokens, logical_path)?;
    let original_tokens = function_type_spelling::normalize(original_tokens);
    std_buffer_gate::preflight(&original_tokens)?;
    // Typeclass source witnesses are resolved before nominal declarations,
    // generic rewriting, and Wasm emission; they never become guest values.
    let original_tokens = typeclass_witness::lower(original_tokens)?;
    // Affine Future-family violations are diagnosed before any lowerer/emitter.
    // Valid candidates still fail closed until typed await/actor runtime exists.
    core_future_ownership::preflight(&original_tokens)?;
    // Source-local immutable i64 newtypes are checked for nominal identity
    // before lowering to the existing typed scalar guest backend. Anything
    // requiring runtime checking, generic layouts or external nominal ABI
    // remains behind the original fail-closed gate.
    let lowered_nominals = if allow_source_local_nominals {
        if let Some(proven) = newtype_runtime_guest::try_lower(&original_tokens)? {
            Some(proven)
        } else {
            newtype_scalar_guest::try_lower(&original_tokens)?
        }
    } else { None };
    let original_tokens = if let Some(proven) = lowered_nominals {
        proven
    } else {
        newtype_const_generic_admission::preflight(&original_tokens)?;
        original_tokens
    };
    let original_tokens = named_aggregate_lower::lower(original_tokens)?;
    // The browser has a bounded Generator<int> guest ABI but not a general
    // Iterator<T>, AsyncIterator<T> or Stream<T> runtime. Validate nominal
    // generic shape first, then fail closed: never erase a lazy protocol into
    // a scalar, eager collection or synchronous callback at emission time (#515).
    if let Some(candidate) = iterator_stream_admission::inspect(&original_tokens)?.first() {
        return Err(Diagnostic::new(candidate.pos, "E_UNSUPPORTED_TYPE",
            "typed Iterable/Iterator/AsyncIterator/Stream protocol recognized, but lazy stages, owned cursors and cancellation-aware guest lowering are not implemented in this browser backend"));
    }
    // Attached nominal struct syntax has its own target AST. Never route it
    // through identity-bearing class or structural shape lowering. Locate
    // top-level declaration headers using lexer tokens, not source text.
    let mut depth = 0usize;
    let emit_struct = || {
        let typed = check_struct_tokens(original_tokens.clone())?;
        if javascript {
            return js_scalar::emit(&typed).map(String::into_bytes);
        }
        if output != WasmOutput::Plain { return Err(output.unsupported()); }
        let bytes = wasm::emit(&typed);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(original_tokens[0].pos, "E_OUTPUT_LIMIT",
                "generated module exceeds 1 MiB"));
        }
        Ok(bytes)
    };
    let word = |i: usize| match original_tokens.get(i).map(|t| &t.tok) {
        Some(lexer::Tok::Ident(s)) => Some(s.as_str()),
        _ => None,
    };
    let member = if word(1) == Some("pub") { 2 } else { 1 };
    // `define struct X as ... end` alone is an ordinary product declaration.
    // It is attached syntax only when the file attaches members to a struct or
    // names one through `X::`. JavaScript output has no other struct lowering.
    let attached = || javascript || original_tokens.windows(2).any(|w| match (&w[0].tok, &w[1].tok) {
        (lexer::Tok::Ident(a), lexer::Tok::Ident(b)) => (a == "end" && b == "with")
            || (matches!(a.as_str(), "constructor" | "mtd") && b == "on"),
        _ => false,
    }) || word(2).is_some_and(|name| original_tokens.windows(2).any(|w|
        matches!((&w[0].tok, &w[1].tok),
            (lexer::Tok::Ident(owner), lexer::Tok::ColonColon) if owner == name)));
    if word(0) == Some("define") && ((word(1) == Some("struct") && ((word(3) == Some("as") && attached()) || matches!(original_tokens.get(3).map(|t| &t.tok), Some(lexer::Tok::Lt))))
        || (matches!(word(member), Some("constructor" | "mtd")) && word(member + 1) == Some("on"))) {
        return emit_struct();
    }
    let mut pending_struct = None;
    for (i, token) in original_tokens.iter().enumerate() {
        if depth == 0 && (matches!(original_tokens.get(i..i.saturating_add(5)),
            Some([lexer::Token { tok: lexer::Tok::Ident(a), .. },
                  lexer::Token { tok: lexer::Tok::Ident(_), .. },
                  lexer::Token { tok: lexer::Tok::Assign, .. },
                  lexer::Token { tok: lexer::Tok::Ident(b), .. },
                  lexer::Token { tok: lexer::Tok::LBrace, .. }])
                if a == "type" && b == "struct")
            || matches!(original_tokens.get(i..i.saturating_add(4)),
                Some([lexer::Token { tok: lexer::Tok::Ident(a), .. },
                      lexer::Token { tok: lexer::Tok::Ident(b), .. },
                      lexer::Token { tok: lexer::Tok::Ident(_), .. },
                      lexer::Token { tok: lexer::Tok::LBrace, .. }])
                    if a == "define" && b == "struct")) {
            pending_struct = Some(i);
        }
        match &token.tok {
            lexer::Tok::LBrace => depth += 1,
            lexer::Tok::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if let Some(start) = pending_struct.take() {
                        if start == 0 || matches!(original_tokens.get(i+1).map(|t| &t.tok),
                            Some(lexer::Tok::Ident(w)) if w == "with") {
                            if start != 0 || !matches!(tokens.first().map(|t| &t.tok),
                                Some(lexer::Tok::Ident(w)) if w == "type" || w == "define") {
                                return Err(Diagnostic::new(original_tokens[start].pos, "E_UNSUPPORTED",
                                    "attached struct execution requires leading file-local declarations"));
                            }
                            // The bounded Array layout grammar declares fields as
                            // name: type. Leave those to its full checked parser
                            // below, including the normal nominal preflight.
                            let layout = start == 0 && word(0) == Some("define")
                                && matches!(original_tokens.get(5).map(|t| &t.tok), Some(lexer::Tok::Colon))
                                && original_tokens.windows(2).any(|w| matches!((&w[0].tok, &w[1].tok),
                                    (lexer::Tok::Ident(name), lexer::Tok::Lt) if name == "Array"));
                            if !layout { return emit_struct(); }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // Whole-source, ready-only mutex grammar and affine lease HIR. No
    // scheduler, external alias, or general lock lowering is implied.
    if let Some(program) = mutex_fast_guest::try_lower(&original_tokens)? {
        if javascript || output != WasmOutput::Plain || capture.is_some() || return_origin.is_some() {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_UNSUPPORTED",
                "the ready mutex profile supports ordinary Wasm output only"));
        }
        actor_stack_bound::verify(&program)?;
        let bytes = wasm::emit(&program);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    mutex_using_preview_gate::reject_unimplemented(&original_tokens)?;
    // A type-declaration syntax preflight must not publish a fake guest artifact.
    if type_declarations::contains_type_declaration(&original_tokens) {
        type_declarations::parse_tokens(&original_tokens)?;
        return Err(Diagnostic::new(original_tokens[0].pos, "E_UNSUPPORTED",
            "type and structural alias declarations require verified type resolution, layout and linking before browser Wasm emission"));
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
    // Closed scalar sequence source profile; no aggregate identity or escape.
    // Other uses of the same arrays take the ordinary path.
    let closed = match sequence_index_guest::try_lower(&source_tokens) {
        Err(_) if scalar_array::only_scalar(&source_tokens) => None,
        other => other?,
    };
    if let Some(program) = closed {
        if output != WasmOutput::Plain { return Err(output.unsupported()); }
        if coverage_export::enabled() { return Err(coverage_unsupported()); }
        if javascript { return Err(js_scalar::unsupported()); }
        if capture.is_some() {
            return Err(Diagnostic::new(source_tokens[0].pos, "E_UNSUPPORTED",
                "bounded sequence compiler facts are not enabled"));
        }
        actor_stack_bound::verify(&program)?;
        let bytes = wasm::emit_checked_range_program(&program);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(source_tokens[0].pos, "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    // Bounded, source-compiled scalar layout specialization: complete grammar
    // and checked nominal field offsets are required before any Wasm bytes.
    // A source outside that grammar may still use layout arrays in ordinary
    // functions. Report whichever reading of it got further.
    let (layout_program, source_tokens) = match collection_layout_guest::try_lower(&source_tokens) {
        Ok(Some(program)) => (Some(program), source_tokens),
        Ok(None) => (None, source_tokens),
        // The bounded profile proves some indexes wrong before the program runs.
        Err(bounded) if bounded.code != "E_LAYOUT_BOUNDS" && scalar_array::only_scalar(&source_tokens) =>
            (None, source_tokens),
        Err(bounded) => match layout_array_lower::lower(&source_tokens) {
            Ok(Some(lowered)) => (None, lowered),
            Err(general) if (general.pos.line, general.pos.col) > (bounded.pos.line, bounded.pos.col) =>
                return Err(general),
            _ => return Err(bounded),
        },
    };
    if let Some(program) = layout_program {
        if output != WasmOutput::Plain { return Err(output.unsupported()); }
        if coverage_export::enabled() { return Err(coverage_unsupported()); }
        actor_stack_bound::verify(&program)?;
        if javascript { return js_scalar::emit(&program).map(String::into_bytes); }
        let bytes = wasm::emit(&program);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 },
                "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    // Bounded List matching uses checked typed heap IR, not an alternate emitter.
    if let Some(program) = list_pattern_guest::try_lower(&source_tokens)? {
        if output != WasmOutput::Plain { return Err(output.unsupported()); }
        if coverage_export::enabled() { return Err(coverage_unsupported()); }
        if javascript { return Err(js_scalar::unsupported()); }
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
        // Arrays of plain values continue on the ordinary path, which also
        // joins the modules of a program.
        if !scalar_array::only_scalar(&source_tokens) {
            let parsed = parser::Parser::with_version(source_tokens.clone(), version).parse_program()?;
            if !parsed.array_types.is_empty() {
                let _ = check::check(&parsed)?;
                return Err(Diagnostic::new(Pos { line: 1, col: 1 },
                    "E_UNSUPPORTED", "general-purpose collection execution is not enabled"));
            }
        }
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
                    if a == "define" && b == "state" && c == "on" && (d == "class" || d == "actor")))
        || source_tokens.windows(5).any(|w|
            matches!((&w[0].tok, &w[1].tok, &w[2].tok, &w[3].tok, &w[4].tok),
                (lexer::Tok::Ident(c), lexer::Tok::LParen, lexer::Tok::Ident(_),
                    lexer::Tok::RParen, lexer::Tok::LParen) if c == "constructor"));
    let source_tokens = if has_proposal {
        let headers = target_syntax::parse_target_declarations_versioned(&source_tokens, version)?;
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
    let nominal = nominal_lower::lower_with_receiver_rules(dyn_lower::lower(lowered_modules.tokens)?)?;
    let toks = any_type_lower::lower(routine_lower::lower(shape_lower::lower(nominal.tokens)?)?)?;
    // Only the checked, bounded Copy-scalar Tuple profile can reach guest
    // lowering. Non-scalar tuple graphs/borrows fail closed before parser.
    let toks = pointer_local::lower(tuple_binding_lower::lower(toks)?)?;
    // Detached tasks require ownership, completion callbacks and supervisor
    // error routing. Parse-check early; NEVER execute them as synchronous I/O.
    if let Some(detached) = detached_io::inspect(&toks)?.first() {
        return Err(Diagnostic::new(detached.pos, "E_UNSUPPORTED",
            "supervised do readch/writech syntax recognized, but detached I/O scheduling and completion callbacks are not implemented"));
    }
    // The keyword 'pipe' means a continuous typed connection, not a
    // single direction read/write. Parse preflight cannot grant stream or
    // actor capabilities: no guest pipe ABI exists in this compiler yet.
    if let Some(pipe) = io_shorthand::inspect_pipe(&toks)?.first() {
        return Err(Diagnostic::new(pipe.pos, "E_UNSUPPORTED",
            "continuous 'pipe' is recognized, but typed channel/actor/stream transport is not implemented in the browser guest"));
    }
    // The browser guest already has a typed stdio.print output import.
    // Permit the exact stdio.out << value statement form to lower through
    // that existing checked path. All other channels, streams, read
    // directions and select registrations fail closed until implemented.
    for io in io_shorthand::inspect_for_compiler(&toks)? {
        if io.source_or_sink == "stdio.out"
            && io.direction == io_shorthand::Direction::Write
            && io.context == io_shorthand::Context::Standalone
            && io.mode == io_shorthand::Mode::Direct
            && !io.read_binder_on_left
            // The browser compiler lacks stdin and stream I/O imports.
            // Never miscompile stdin as a printable value or an implicit pipe.
            && io.readable_rhs_candidate.as_deref() != Some("stdio.in")
        {
            continue;
        }
        return Err(Diagnostic::new(io.pos, "E_UNSUPPORTED",
            "I/O direction shorthand recognized, but this capability is not supported by the browser compiler; only standalone stdio.out writes are executable"));
    }
    // Forward-port admission: the public compiler's current lexer, safety
    // checks, nominal and collection lowerings have already run. Do not
    // reinterpret unrelated legacy errors as executable async code.
    // The M8 cooperative receive profile emits a separate, single-frame Wasm
    // API, not the normal actor host ABI. Anything outside it fails closed.
    if actor_cooperate::is_candidate(&toks) {
        if javascript { return Err(js_scalar::unsupported()); }
        if output != WasmOutput::Plain || capture.is_some() { return Err(output.unsupported()); }
        let plan = actor_cooperate::lower(&toks)?;
        let bytes = actor_cooperate::emit(&plan);
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(toks[0].pos, "E_OUTPUT_LIMIT",
                "M8 compiled actor exceeds guest output budget"));
        }
        return Ok(bytes);
    }
    if is_scoped_span_guest(&toks)? {
        if javascript { return Err(js_scalar::unsupported()); }
        if output != WasmOutput::Plain || capture.is_some() { return Err(output.unsupported()); }
        if coverage_export::enabled() { return Err(coverage_unsupported()); }
        let bytes = v2::compile(toks)?;
        if bytes.len() > wasm::MAX_OUTPUT {
            return Err(Diagnostic::new(Pos { line: 1, col: 1 },
                "E_OUTPUT_LIMIT", "generated module exceeds 1 MiB"));
        }
        return Ok(bytes);
    }
    // Detect target declarations at any file-scope position, not only at
    // source byte zero. Ignore comments/strings (the lexer already tokenizes
    // them) and ignore nested brace bodies so a string or local expression
    // cannot accidentally switch the compiler into the target grammar.
    let mut braces = 0usize;
    let mut target = false;
    let mut explicit_target = false;
    for i in 0..toks.len() {
        match &toks[i].tok {
            lexer::Tok::LBrace => braces = braces.saturating_add(1),
            lexer::Tok::RBrace => braces = braces.saturating_sub(1),
            lexer::Tok::Ident(word) if braces == 0 => {
                let next = toks.get(i + 1).map(|token| &token.tok);
                let grouped_impl = word == "impl" && matches!(next, Some(lexer::Tok::Ident(_)))
                    && matches!(toks.get(i + 2).map(|token| &token.tok),
                        Some(lexer::Tok::Ident(name)) if name == "as");
                if grouped_impl || word == "declare" ||
                    (word == "use" && matches!(next,
                        Some(lexer::Tok::Ident(name)) if name == "namespace")) {
                    explicit_target = true;
                    target = true;
                    break;
                }
                // Inline mtd name(...) is not an external receiver. A bare
                // callable named mtd() can still be ambiguous to this scan.
                if word == "mtd" && matches!(next, Some(lexer::Tok::LParen)) {
                    target = true;
                }
            }
            _ => {}
        }
    }
    let mut toks=toks;
    let startup=actor_init::lower(&mut toks)?;
    if startup.is_some() && (target || javascript || direct.is_some() || capture.is_some()
        || return_origin.is_some() || policy.is_some() || output != WasmOutput::Plain
        || !visibility.exports.is_empty()) {
        return Err(Diagnostic::new(Pos::default(),"E_INIT_PROFILE","requires ordinary Wasm lowering"));
    }
    // Only an unchanged ordinary token stream may carry the direct source
    // declaration projection. Transformations require explicit provenance.
    if let Some((source,_))=&direct{
        let raw=lexer::lex(source)?;
        if target||raw.len()!=toks.len()||raw.iter().zip(&toks).any(|(a,b)|a.tok!=b.tok||a.pos!=b.pos){
            return Err(error_path_census::denied("direct declaration token correspondence unavailable"));
        }
    }
    // Only ambiguous mtd tokens may use the ordinary parser first.
    // Explicit target declarations retain every existing admission gate.
    // Only selected parses publish warnings. Keep the overflow sentinel
    // so the v3 reporter can reject oversized batches without truncation.
    let mut publish = |items: &[Diagnostic]| {
        if let Some(out) = warnings.as_deref_mut() {
            out.extend(items.iter().take(129usize.saturating_sub(out.len())).cloned());
        } else {
            for warning in items {
                eprintln!("{}:{}: warning[{}]: {}", warning.pos.line, warning.pos.col,
                    warning.code, warning.message);
            }
        }
    };
    let ordinary = if target && !explicit_target {
        let mut candidate = parser::Parser::with_version(toks.clone(), version);
        let result = candidate.parse_program().ok();
        // Do not publish diagnostics from a rejected speculative parse.
        if result.is_some() {
            publish(candidate.warnings());
        }
        result
    } else { None };
    let mut parse_selected = |tokens| {
        let mut parser = parser::Parser::with_version(tokens, version);
        let result = parser.parse_program();
        publish(parser.warnings());
        result
    };
    let mut program = if let Some(program) = ordinary {
        program
    } else if target {
        let headers = target_syntax::parse_target_declarations_versioned(&toks, version)?;
        if !headers.classes.is_empty() {
            // Out-of-line class mtd is executable: translate the
            // receiver headers into equivalent in-class method tokens, then
            // reuse the full production parser, checker and guest Wasm emitter.
            // Namespace, imports and actor receivers are gated
            // inside the lowering helper, never silently compiled as classes.
            let lowered = target_syntax::lower_class_receivers(&toks, &headers)?;
            parse_selected(lowered)?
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
            parse_selected(toks[end + 1..].to_vec())?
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
        parse_selected(toks)?
    };
    extension_methods::require_file_scope(&program, &extensions)?;
    // Before any rewrite, while each declaration still has its source position.
    let attached = attributes::attach(&mut program, &nominal.parents)?;
    program.extension_imports = activations;
    program.receiver_rules = nominal.receiver_rules;
    program.inherited = nominal.inherited;
    let direct_expected=if direct.is_some(){Some(direct_census_identity::describe(&program)?)}else{None};
    // Validate exports against the parsed top-level symbol table, never a
    // lexical occurrence inside a class, nested method or foreign prototype.
    visibility_lower::resolve_exports_with_modules(&mut visibility.exports, &program, &lowered_modules.modules)?;
    let queries = if visibility.exports.is_empty() {
        if policy.is_none() && direct_expected.is_none() && capture.is_none() && !borrow_export::enabled() {
            check::lower_forwarded_scalar_callback(&mut program);
        }
        bounded_sequence_guest::lower(&mut program);
        bounded_set_guest::lower_queries(&mut program)?
    } else { None };
    if let Some(contract) = policy { contract.verify(&program)?; }
    index_export::enter_library(&mut program);
    let typed = if queries.is_some() {
        let empty = crate::project_body_origin::Bodies::default();
        let mut no_origin = None;
        let (bodies, origin) = return_origin.unwrap_or((&empty, &mut no_origin));
        check::check_with_return_origin_impl(&program, bodies, origin, direct_expected.as_deref(), queries)?
    } else if let Some(expected)=&direct_expected {
        check::check_with_direct_declarations(&program,expected)?
    } else if let Some((bodies, origin)) = return_origin {
        check::check_with_return_origin(&program, bodies, origin)?
    } else { check::check(&program)? };
    if let Some(attached) = attached { publish(&attached.lints()?); }
    actor_stack_bound::verify(&typed)?;
    if javascript {
        if !visibility.exports.is_empty() { return Err(js_scalar::unsupported()); }
        return js_scalar::emit(&typed).map(String::into_bytes);
    }
    if output == WasmOutput::CheckedIr {
        if !visibility.exports.is_empty() || typed.task_main || !typed.tasks.is_empty()
            || !typed.actors.is_empty() || !typed.generators.is_empty() || !typed.globals.is_empty()
            || !typed.imports.is_empty() || typed.guest_eh || typed.raise_tag || typed.catch_depth
            || typed.arith_errors.is_some() || coverage_export::enabled() {
            return Err(output.unsupported());
        }
        *capture.ok_or_else(|| output.unsupported())? = Some(typed);
        return Ok(Vec::new());
    }
    // Full-site profile: synchronous programs, including strings, heap values,
    // host imports and guest error handling (throw, raise, trap, catch, defer,
    // recover, finally). Counters are the only permitted source globals: they sit
    // after the heap pointer and before the catch-depth cell, so no runtime cell
    // moves. An actor program runs one instance per actor, each with its own
    // counters. Generator and task bodies have separate IR with no probes (or
    // index facts), so admitting them would silently hide whole functions.
    if coverage_export::enabled() && (output != WasmOutput::Plain || javascript
        || !typed.generators.is_empty() || !typed.tasks.is_empty() || typed.task_main) {
        return Err(coverage_unsupported());
    }
    // Not a limit of the profile: say so, or the bug reads as "unsupported".
    if coverage_export::enabled() && coverage_export::emission_plan(typed.globals.len()).is_none() {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_COVERAGE_INVENTORY",
            "the compiler's own coverage sites are inconsistent for this program (compiler bug); nothing was emitted"));
    }
    coverage_export::admit();
    let mut bytes = match output {
        WasmOutput::CheckedIr => return Err(output.unsupported()),
        WasmOutput::Plain if startup.is_some() => {
            let plan=startup.unwrap();
            let start=typed.funcs.iter().position(|f|f.name==plan.start());
            if typed.actors.len()!=1 || typed.actors[0].inits.len()!=1 || typed.task_main ||
                typed.guest_eh || !typed.tasks.is_empty() || !typed.generators.is_empty() || start.is_none() {
                return Err(Diagnostic::new(Pos::default(),"E_INIT_PROFILE","expected one scalar actor and one field"));
            }
            wasm::emit_actor_startup(&typed,plan,start.unwrap() as u32)
        }
        WasmOutput::Plain => wasm::emit(&typed),
        WasmOutput::Coverage => wasm::emit_function_coverage(&typed).map_err(|message| Diagnostic::new(
            Pos { line: 1, col: 1 }, "E_COVERAGE_UNSUPPORTED", message))?,
        WasmOutput::CheckedWakes if typed.task_main => wasm::emit_checked_task_wakes(&typed),
        WasmOutput::CheckedWakes => return Err(output.unsupported()),
    };
    visibility_lower::metadata(&mut bytes, &visibility.exports);
    actor_state_manifest_v1::emitted(&typed.actors, &bytes);
    if bytes.len() > wasm::MAX_OUTPUT {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_OUTPUT_LIMIT",
            "generated module exceeds 1 MiB",
        ));
    }
    if let Some((_,slot))=direct { *slot=direct_expected; }
    if let Some(slot) = capture { *slot = Some(typed); }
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
        warnings: Vec<Diagnostic>,
        bytes: Vec<u8>,
        error: [u8; ERROR_CAP],
        line: u32,
        col: u32,
        project_error_file: u32,
    }

    thread_local! {
        static STATE: RefCell<State> = const { RefCell::new(State { bytes: Vec::new(), warnings: Vec::new(), error: [0; ERROR_CAP], line: 0, col: 0, project_error_file: 0 }) };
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

    /// Returns 0 on success, 1 on a diagnostic. On error `result_length` is 0.
    // Additive ABI v2 warning accessors: code 1 = W_REDUNDANT_RETURN,
    // code/position 0 = out of range. Valid until the next compile.
    #[no_mangle]
    pub extern "C" fn warning_count() -> u32 {
        STATE.with(|s| s.borrow().warnings.len() as u32)
    }
    #[no_mangle]
    pub extern "C" fn warning_code(index: u32) -> u32 {
        STATE.with(|s| s.borrow().warnings.get(index as usize)
            .map_or(0, |w| if w.code == "W_REDUNDANT_RETURN" { 1 } else { 0 }))
    }
    #[no_mangle]
    pub extern "C" fn warning_line_number(index: u32) -> u32 {
        STATE.with(|s| s.borrow().warnings.get(index as usize).map_or(0, |w| w.pos.line))
    }
    #[no_mangle]
    pub extern "C" fn warning_column_number(index: u32) -> u32 {
        STATE.with(|s| s.borrow().warnings.get(index as usize).map_or(0, |w| w.pos.col))
    }

    #[no_mangle]
    pub extern "C" fn compile(length: i32) -> i32 {
        compile_mode(length, 0, 0)
    }

    #[cfg(feature = "browser-strict-export")]
    #[no_mangle]
    pub extern "C" fn compile_v2(length: i32) -> i32 {
        compile_mode(length, 8, 0)
    }

    #[cfg(feature = "browser-strict-export")]
    #[no_mangle]
    pub extern "C" fn compile_strict_i64(length: i32) -> i32 {
        compile_mode(length, 1, 0)
    }

    /// Explicit closed typed-recovery guest profile; ordinary compilation unchanged.
    #[no_mangle]
    pub extern "C" fn compile_typed_recovery_browser_v1(length: i32) -> i32 {
        compile_mode(length, 7, 0)
    }

    /// Explicit closed ready-only counted selection; ordinary compilation unchanged.
    #[no_mangle]
    pub extern "C" fn compile_counted_ready_v1(length: i32) -> i32 { compile_mode(length, 9, 0) }

    #[cfg(feature = "browser-js-export")]
    #[no_mangle]
    pub extern "C" fn compile_js(length: i32) -> i32 {
        compile_mode(length, 2, 0)
    }

    /// Optional additive compiler-host ABI: source bytes followed by logical
    /// unit bytes in INPUT. The combined length is bounded by input_capacity().
    /// Status 0 => accepted JSONL; status 1 => diagnostic and empty result.
    /// No guest ABI change.
    #[cfg(feature = "browser-index-export")]
    #[no_mangle]
    pub extern "C" fn compile_index_facts_v1(length: i32, unit_length: i32) -> i32 {
        compile_mode(length, 3, unit_length)
    }

    /// Additive optional ABI: compile one length-framed project request in INPUT.
    /// Existing single-source ABI and guest imports are unchanged.
    #[no_mangle]
    pub extern "C" fn compile_project_v1(length: i32) -> i32 {
        compile_mode(length, 4, 0)
    }

    /// Optional opt-in transitive direct-function project profile.
    #[no_mangle]
    pub extern "C" fn compile_project_transitive_v1(length: i32) -> i32 {
        compile_mode(length, 5, 0)
    }

    /// Optional local package profile with an editable .atto.pkg.toml.
    #[no_mangle]
    pub extern "C" fn compile_project_package_v1(length: i32) -> i32 {
        compile_mode(length, 6, 0)
    }

    /// Optional project diagnostics v1: one-based ATP1 file ordinal, or
    /// zero for unknown/unattributed. Reset by every compilation mode.
    #[no_mangle]
    pub extern "C" fn project_error_file_v1() -> u32 {
        STATE.with(|s| s.borrow().project_error_file)
    }

    #[cfg(feature = "browser-index-export")]
    fn index_facts(source: &str, unit: &str) -> Result<Vec<u8>, Diagnostic> {
        use crate::index_export::{self, FactsContext};
        let pos = Pos { line: 1, col: 1 };
        if !super::valid_index_unit(unit) {
            return Err(Diagnostic::new(pos, "E_INDEX_UNIT_ID", "invalid logical unit path"));
        }
        // Root-only source identity: builtin library expansion may append
        // declarations whose spans do not belong to this source unit.
        if super::library::expand(source)? != source {
            return Err(Diagnostic::new(pos, "E_INDEX_PROFILE", "library-expanded units require dependency manifests"));
        }
        // Same checked compiler path as the ordinary browser export, with
        // the already-validated unchanged expansion and no external loader.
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
            compiler_git_sha: None, rejected: None, library: false };
        Ok(index_export::facts_lines(&records, &ctx).into_bytes())
    }

    fn compile_mode(length: i32, mode: u8, unit_length: i32) -> i32 {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.warnings.clear();
            st.bytes = Vec::new();
            st.error = [0; ERROR_CAP];
            st.line = 0;
            st.col = 0;
            st.project_error_file = 0;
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
            if matches!(mode, 4..=6) {
                let result = match mode {
                    6 => super::browser_project_v1::compile_package_request_located(input),
                    5 => super::browser_project_v1::compile_request_transitive_located(input),
                    _ => super::browser_project_v1::compile_request_located(input),
                };
                return match result {
                    Ok(bytes) => { st.bytes = bytes; 0 }
                    Err(d) => {
                        st.project_error_file = d.file_index.map_or(0, |i| u32::from(i) + 1);
                        fail(&mut st, d.diagnostic)
                    },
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
            #[cfg(feature = "browser-index-export")]
            let unit = if mode == 3 {
                // SAFETY: length + unit_length was bounded above; synchronous host call.
                let raw = unsafe { std::slice::from_raw_parts(
                    std::ptr::addr_of!(INPUT).cast::<u8>().add(length as usize), unit_length as usize) };
                match std::str::from_utf8(raw) {
                    Ok(value) => value,
                    Err(_) => return fail(&mut st, Diagnostic::new(Pos {line:1,col:1}, "E_INDEX_UNIT_ID", "logical unit is not UTF-8")),
                }
            } else { "" };
            let result = match mode {
                0 | 8 => {
                    let version = if mode == 8 { parser::LanguageVersion::Explicit }
                        else { parser::LanguageVersion::Legacy };
                    super::compile_with_diagnostics(source, version).map(|(bytes, warnings)| {
                        st.warnings = warnings;
                        bytes
                    })
                },
                7 => super::typed_overflow_wasm_v1::compile_browser(source),
                9 => super::compile_counted_ready_v1(source),
                #[cfg(feature = "browser-index-export")]
                3 => index_facts(source, unit),
                #[cfg(feature = "browser-strict-export")]
                1 => super::compile_verified_strict(source),
                #[cfg(feature = "browser-js-export")]
                2 => super::compile_js(source).map(String::into_bytes),
                _ => Err(Diagnostic::new(Pos {line:1,col:1}, "E_COMPILER_MODE", "compiler service unavailable in this artifact")),
            };
            match result {
                Ok(bytes) => {
                    if mode == 2 && (bytes.is_empty() || bytes.len() > wasm::MAX_OUTPUT) {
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

/// Pure phase-locked release arithmetic; not guest scheduler admission.
pub mod phase_locked_release;

/// Serialized host periodic cursor; no guest admission.
pub mod phase_locked_interval;

/// Trusted serialized virtual timer queue; not guest scheduling.
pub mod virtual_timer_host;

/// Synchronous host-side owner lease runtime adapter; not guest Wasm lowering.
pub mod owner_lease_runtime_v1;

/// Structural nominal matching only; no compiler proof or discharge authority.
pub mod nominal_snapshot_reference;

/// Bounded structural claim/discharge reference; no proof authority.
pub mod nominal_claim_ledger;

/// Bounded host-only occurrence reference; not production lifetime evidence.
pub mod nominal_occurrence_ledger;

/// Advisory carrier locality ranking; not guest placement.
pub mod carrier_topology;

/// Opt-in bounded local nominal enum Wasm dispatch kernel (distinct ABI).
pub mod nominal_enum_local_dispatch_v1;

// Trusted host-only protocol/physical receipt bridge; not guest lowering.
pub mod protocol_session_ledger_v1;
pub mod physical_receipt_registry_v1;
pub mod protocol_physical_bridge_v1;

/// Trusted host-only CPU execution credit prototype.
pub mod execution_credit_broker;

/// Owner-lane stdio continuation adapter; not a guest transport.
pub mod stdio_scheduler;
/// Canonical content-addressed dependency lock graph; no network authority (#522).
pub mod dependency_lock;
/// Actor spawn reservation accounting (#714); not runtime lowering.
#[cfg(not(target_arch = "wasm32"))]
pub mod actor_spawn_reservation;
/// Candidate effect header vocabulary only; not checked lowering (#2007).
#[cfg(not(target_arch = "wasm32"))]
pub mod callable_effect_spelling_v1;
pub mod hosted_stdin_match_v1;
pub mod regex_pattern_v1;
/// Owner-lane bounded byte framing; not guest lowering.
pub mod stdin_byte_framer;
/// Owner-lane stdin descriptor lease; not guest lowering.
pub mod stdin_lease_host;
/// Closed literal dual-stdio hosted Wasm guest (opt-in CLI profile).
pub mod hosted_dual_stdio_v1;

#[cfg(test)]
mod stdin_lease_trace_tests;
/// Serialized descriptor-local stdin broker, not guest lowering.
pub mod stdin_descriptor_broker;
/// Host-only stage/replay gate; not an authenticated wire or compiled Atto guest ABI.
#[cfg(not(target_arch = "wasm32"))]
pub mod proxy_receipt_gate_v1;
/// Host-only bounded per-mail scheduler receipt model; not compiled guest IPC.
#[cfg(not(target_arch = "wasm32"))]
pub mod proxy_mailbox_ticket_v1;
/// Bounded finite positive ontology host candidate; no guest or authority claim.
pub mod finite_ontology_v1;
/// Fixed-capacity trusted native host ready queues; not guest lowering.
#[cfg(not(target_arch = "wasm32"))]
pub mod ready_lanes_host;

/// Trusted host pending index; caller owns synchronization and admission.
#[cfg(not(target_arch = "wasm32"))]
pub mod pending_index_host;

/// Trusted native wake admission; not guest lowering or scheduler integration.
#[cfg(not(target_arch = "wasm32"))]
pub mod wake_lanes_host;

/// Compile using the ordinary checked scalar task path and return an
/// advisory per-resume-PC effect projection. This is intentionally NOT
/// a canonical wait census, wait graph, or a proof of eventual settlement.
pub fn compile_with_task_wait_sites_v1(
    source: &str,
) -> Result<(Vec<u8>, Vec<task_turn_bound::TaskWaitSite>), Diagnostic> {
    let deny = || Diagnostic::new(Pos::default(), "E_TASK_WORK_UNPROVEN", "closed scalar task only");
    if source.len() > SOURCE_CAP || source.starts_with('\u{feff}') || source.contains('\0') {
        return Err(deny());
    }
    let expanded = library::expand(source)?;
    if expanded != source {
        return Err(deny());
    }
    let mut typed = None;
    let bytes = compile_inner_mode(&expanded, None, false, false, Some(&mut typed))?;
    let program = typed.ok_or_else(deny)?;
    let sites = task_turn_bound::wait_sites_from_checked(&program)?;
    Ok((bytes, sites))
}

/// Module bytes, observed wait sites and the direct-call rank certificate.
pub type DirectTaskCallOrder =
    (Vec<u8>, Vec<task_turn_bound::TaskWaitSite>, Vec<task_turn_bound::TaskCallRank>);

/// Opt-in static call-order certificate over the actual checked task plan.
/// This preserves ordinary emitted bytes. It is neither a runtime task
/// incarnation graph nor a general deadlock/livelock or resource proof.
pub fn compile_with_direct_task_call_order_v1(
    source: &str,
) -> Result<DirectTaskCallOrder, Diagnostic> {
    let (bytes, sites) = compile_with_task_wait_sites_v1(source)?;
    let ranks = task_turn_bound::direct_task_call_order(&sites)?;
    Ok((bytes, sites, ranks))
}


/// Experimental restricted SQLite mutation guest; not default lowering.
pub mod sqlite_mutation_guest_v1;
