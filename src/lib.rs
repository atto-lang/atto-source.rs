//! AttoLang browser compiler: `.atto` source -> WebAssembly, itself built for
//! `wasm32-unknown-unknown` so the playground compiles entirely client-side.
//!
//! Syntax follows `docs/grammar.ebnf` of the Java reference compiler; `int`
//! follows the LLVM backend and spec chapter 17 (signed 64-bit, checked).
//! This is a subset compiler: every construct outside the admitted subset is
//! rejected with a diagnostic and never produces an artifact. See README.md.

pub mod ast;
pub mod index_export;
pub mod browser_project_v1;
pub mod project_body_origin;
pub mod incremental_declaration_id;
pub mod left_right_metadata;
pub mod contextual_ir;
/// Candidate HTTP async request/resume ABI; no guest imports until verified lowering.
pub mod browser_http_abi_v1;
/// Versioned actor-owned scalar snapshot codec groundwork, not durable runtime.
pub mod actor_persistence;
/// Bounded 32-bit actor slab heap (Offset32/Handle32), C++/wasm32 parity.
pub mod actor_slab_heap;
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
/// Staged typed V2 call planning; not yet connected to executable lowering.
pub mod call_presence_v2;
pub mod diag;
pub mod lsp_diagnostics;
pub mod generator_cfg;
pub mod generator_frame;
mod js_scalar;
pub mod lexer;
pub mod library;
pub mod io_shorthand;
pub mod detached_io;
pub mod parser;
mod raw_pointer_slot;
mod struct_value_guest;
mod bounded_set_guest;
/// Immutable profile-aware canonical names visible without explicit imports.
pub mod prelude;
/// Source-local scalar generic specialization before typed browser lowering.
pub mod scalar_generic;
mod contextual_specialization;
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
pub mod layout_trace;
pub mod layout_plan;
/// Verified source-graph imports and canonical module identities.
pub mod linked_symbols;
pub mod linker;
pub mod package_resolver;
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
/// Internal resolved-call effect closure; not guest continuation lowering.
pub mod runtime_parking_effects;
/// File-scoped namespace headers derived from a package-relative source path.
pub mod namespace;
pub mod tuple_binding_admission;
pub mod tuple_binding_lower;
/// Static, fail-closed typed tuple element loans; no object guest ABI yet.
pub mod tuple_ownership_ir;
pub mod target_typed;
/// Isolated coroutine codegen; only the narrow scoped-resource profile is gated in.
pub mod v2;
/// Parse and reject unsupported top-level type declaration contracts before guest emission.
pub mod type_declarations;
pub mod wasm;

pub use diag::{Diagnostic, Pos};

pub const SOURCE_CAP: usize = 64 * 1024;
pub const ABI_VERSION: u32 = 2;
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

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
    source: &str, logical_path: &std::path::Path, mut load: F,
) -> Result<Vec<u8>, Diagnostic>
where F: FnMut(&std::path::Path) -> std::io::Result<String> {
    let source = library::expand_for_file_linker(source)?;
    // Bounded relative-file scalar `import const` can substitute only
    // verified literal values, before the existing checker and guest emitter.
    // Full package and environment-backed initialization still fail closed.
    if let Some(tokens) = const_import_link::lower(&source, logical_path, &mut load)? {
        return compile_prelexed(tokens, Some(logical_path));
    }
    let tokens = import_link::lower(&source, logical_path, load)?;
    compile_prelexed(tokens, Some(logical_path))
}

/// Compile a project entry with a trusted loader, tracking which source
/// file a link-time diagnostic came from in `origin`. On a successful link
/// `origin` is cleared before checking; on a link error it names the file
/// being processed when the error was raised.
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
    let source = library::expand_for_file_linker(source)?;
    if let Some(tokens) = const_import_link::lower(&source, logical_path, &mut load)? {
        *origin = None;
        return compile_prelexed(tokens, Some(logical_path));
    }
    let mut return_origins = import_link::ReturnOrigins::new();
    let mut body_origins = project_body_origin::Bodies::new();
    let tokens = import_link::lower_with_origin(
        &source, logical_path, load, origin, &mut return_origins, &mut body_origins)?;
    *origin = None;
    compile_prelexed(tokens, Some(logical_path))
}

/// Modeled entry used by the browser project compiler. The current
/// checker has no return-origin attribution, so `javascript`, `coverage`,
/// `capture` and `return_origin` are accepted for signature compatibility
/// and the plain checked lane is used; `checked_origin` is left unset.
pub(crate) fn compile_prelexed_mode(
    tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>,
    _javascript: bool, _coverage: bool,
    _capture: Option<&mut Option<check::TProgram>>,
    _return_origin: Option<(&project_body_origin::Bodies, &mut Option<(String, Pos, bool)>)>,
) -> Result<Vec<u8>, Diagnostic> {
    compile_prelexed(tokens, logical_path)
}

fn compile_inner(source: &str, logical_path: Option<&std::path::Path>)
    -> Result<Vec<u8>, Diagnostic> {
    if source.len() > SOURCE_CAP {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_SOURCE_LIMIT",
            format!("source exceeds {SOURCE_CAP} UTF-8 bytes"),
        ));
    }
    let tokens = lexer::lex(source)?;
    if allocation_guarantees::present(&tokens) {
        return allocation_guarantees::compile(tokens);
    }
    // Admit only the bounded, explicitly contracted private scalar header.
    // The existing lowerer checks the entire file; errors never fall back.
    if verified_quantities::scalar_contract_header(&tokens) {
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
    let linked = if matches!(
        tokens.first(),
        Some(lexer::Token { tok: lexer::Tok::Ident(name), .. }) if name == "import"
    ) {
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
    compile_prelexed(linked, logical_path)
}

fn compile_prelexed(tokens: Vec<lexer::Token>, logical_path: Option<&std::path::Path>)
    -> Result<Vec<u8>, Diagnostic> {
    if allocation_guarantees::present(&tokens) {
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
                if word == "declare" || word == "mtd" ||
                    (word == "use" && matches!(next,
                        Some(lexer::Tok::Ident(name)) if name == "namespace")) {
                    target = true;
                    break;
                }
            }
            _ => {}
        }
    }
    let program = if target {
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
    let typed = check::check(&program)?;
    actor_stack_bound::verify(&typed)?;
    let mut bytes = wasm::emit(&typed);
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
    }

    thread_local! {
        static STATE: RefCell<State> = const { RefCell::new(State { bytes: Vec::new(), error: [0; ERROR_CAP], line: 0, col: 0 }) };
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
    #[no_mangle]
    pub extern "C" fn compile(length: i32) -> i32 {
        compile_mode(length, false)
    }

    #[no_mangle]
    pub extern "C" fn compile_strict_i64(length: i32) -> i32 {
        compile_mode(length, true)
    }

    fn compile_mode(length: i32, strict: bool) -> i32 {
        STATE.with(|s| {
            let mut st = s.borrow_mut();
            st.bytes = Vec::new();
            st.error = [0; ERROR_CAP];
            st.line = 0;
            st.col = 0;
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
            if length < 0 || length as usize > SOURCE_CAP {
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
            let source = match std::str::from_utf8(input) {
                Ok(s) => s,
                Err(_) => {
                    return fail(
                        &mut st,
                        Diagnostic::new(Pos { line: 1, col: 1 }, "E_UTF8", "source is not valid UTF-8"),
                    )
                }
            };
            let result = if strict { super::compile_verified_strict(source) } else { super::compile(source) };
            match result {
                Ok(bytes) => {
                    st.bytes = bytes;
                    0
                }
                Err(d) => fail(&mut st, d),
            }
        })
    }
}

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
        "select", "readch", "writech", "nb", "cb", "critical", "pipe",
        "export", "external", "internal", "protected",
    ];

    if !has_main || !has_package || !has_timeout || !at(0,"import")
        || !tokens.iter().any(|t| word(t,"using"))
        || !tokens.iter().any(|t| word(t,"await"))
        || tokens.iter().filter(|t| word(t,"fnc")).count()!=1
        || tokens.iter().any(|t| matches!(&t.tok,Tok::Ident(s) if BANNED.contains(&s.as_str())))
    { return Ok(false); }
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
