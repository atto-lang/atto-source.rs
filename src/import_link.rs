//! Bounded first executable relative-file import profile.
//! File loading is caller supplied, without compiler network or filesystem access.
//! Only one-hop braced functions and extension methods are admitted; all other imports fail closed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{self, Tok, Token};
use crate::parser::Parser;

type R<T> = Result<T, Diagnostic>;
const RESERVED: &str = "__atto_file_import_";
/// Prefix of a lambda that `check::function_values` made a function.
pub(crate) const LIFTED: &str = "$fn_";
const MAX_FILES: usize = 16;
const MAX_BINDINGS: usize = 256;
const MAX_TOKENS: usize = 32768;

const BUILTIN_TEST_SCALAR_KEY: &str = "__atto_compiler_owned_testing_scalar";
const BUILTIN_TEST_SCALAR_SOURCE: &str = include_str!("../stdlib/testing_scalar.atto");
pub(crate) const TEST_SCALAR_ALIASES: [&str; 4] = [
    "std/testing_scalar", "std/testing_scalar.atto",
    "atto.std/testing_scalar", "atto.std/testing_scalar.atto"
];

fn word(t: Option<&Token>, name: &str) -> bool {
    matches!(t.map(|x| &x.tok), Some(Tok::Ident(s)) if s == name)
}
/// Why a loader could not give a source. Messages from the system differ per
/// platform, so only the error kind is shown; a reason the loader wrote is kept.
pub(crate) fn load_reason(error: &std::io::Error) -> String {
    match error.get_ref() {
        Some(reason) => format!("{:?}: {reason}", error.kind()),
        None => format!("{:?}", error.kind()),
    }
}
fn diagnostic(pos: Pos, code: &'static str, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, msg)
}
fn take_ident(tokens: &[Token], i: &mut usize, pos: Pos) -> R<String> {
    let Some(Token { tok: Tok::Ident(name), .. }) = tokens.get(*i) else {
        return Err(diagnostic(pos, "E_SYNTAX", "expected identifier"));
    };
    if matches!(name.as_str(), "from" | "as" | "pkg" | "import" | "pub" | "fnc") {
        return Err(diagnostic(pos, "E_SYNTAX", "reserved import identifier"));
    }
    *i += 1;
    Ok(name.clone())
}
fn require_word(t: &[Token], i: &mut usize, s: &str, pos: Pos) -> R<()> {
    if !word(t.get(*i), s) {
        return Err(diagnostic(pos, "E_SYNTAX", format!("expected '{s}' in import")));
    }
    *i += 1;
    Ok(())
}
fn token(tok: Tok, pos: Pos) -> Token { Token { tok, pos } }
fn ident(s: &str, pos: Pos) -> Token { token(Tok::Ident(s.to_owned()), pos) }

fn import_path(source_file: &Path, value: &str, pos: Pos) -> R<PathBuf> {
    // A synthetic path with no .atto suffix cannot collide with any
    // filesystem import (all relative file imports require .atto).
    if TEST_SCALAR_ALIASES.contains(&value) {
        return Ok(PathBuf::from(BUILTIN_TEST_SCALAR_KEY));
    }
    if value.starts_with("std/") || value.starts_with("atto.std/") {
        return Err(diagnostic(pos, "E_UNSUPPORTED",
            format!("unknown compiler-owned atto.std module '{value}'")));
    }
    // New canonical built-in roots are pkg-free: "std.fs", "core.result",
    // "alloc.arena". Never reinterpret these as ordinary source files.
    // A relative-file linker must not impersonate built-ins; a real
    // built-in import needs the separate compiler-owned module table.
    let canonical_builtin = ["core", "alloc", "std"].into_iter().any(|root| {
        value == root || value.strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('.'))
    });
    // Legacy reserved Atto module paths are also denied before any loader.
    if canonical_builtin || value.split('/').any(|part| matches!(part,
        "atto.core" | "atto.alloc" | "atto.std" | "atto.runtime.actor"
    )) {
        return Err(diagnostic(pos, "E_STDLIB_UNLINKED",
            "compiler-owned Atto library requires verified profile resolver"));
    }
    if !crate::project_root_import::is_file(value) || value.contains('\\') || value.contains('\0') {
        return Err(diagnostic(pos, "E_IMPORT_PATH", "a file import starts with ./, ../ or + (the package root)"));
    }
    let (folder, value) = match crate::project_root_import::below_root(value, pos)? {
        Some(path) => (Path::new(""), path),
        None => (source_file.parent().unwrap_or_else(|| Path::new("")), value),
    };
    let value = crate::project_root_import::with_extension(value);
    let mut path = PathBuf::new();
    for c in folder.components().chain(Path::new(&*value).components()) {
        match c {
            Component::CurDir => {}
            Component::Normal(s) => path.push(s),
            Component::ParentDir if path.pop() => {}
            Component::ParentDir => return Err(diagnostic(pos, "E_IMPORT_PATH", "import escapes project root")),
            Component::Prefix(_) | Component::RootDir => {
                return Err(diagnostic(pos, "E_IMPORT_PATH", "absolute import paths are forbidden"));
            }
        }
    }
    if path.extension().and_then(|s| s.to_str()) != Some("atto") {
        return Err(diagnostic(pos, "E_IMPORT_PATH", "imports must target .atto files"));
    }
    Ok(path)
}
#[derive(Clone)]
struct Import {
    path: PathBuf,
    namespace: Option<String>,
    names: Vec<(String, String)>,
    /// `import extension` selections. They never enter the binding table.
    extensions: Vec<(String, String)>,
    typed: Option<crate::import_v2::MixedImport>,
    pos: Pos,
}
struct FileUnit {
    module: String,
    funcs: BTreeMap<String, bool>,
    constants: BTreeMap<String, bool>,
    tokens: Vec<Token>,
}
struct Binding {
    module: String,
    export: Option<String>,
}

/// The linked file a function was declared in, for per-file name activation:
/// empty for the entry file. `None` for a lambda that `direct_lambda` lifted.
pub(crate) fn file_scope(symbol: &str) -> Option<String> {
    if symbol.starts_with('$') && !symbol.starts_with(LIFTED) { return None; }
    Some(crate::module_lower::member_owner(symbol)
        .filter(|owner| owner.starts_with(RESERVED) || owner.starts_with(crate::linker::MODULE_ID))
        .unwrap_or_default().to_owned())
}

/// A file's parsed declarations as a typed export view.
fn export_view(source: &str, funcs: &BTreeMap<String, bool>, constants: &BTreeMap<String, bool>) -> R<crate::static_import_graph::ExportView> {
    use crate::import_v2::Kind;
    let mut view = crate::static_import_graph::ExportView::new(
        crate::static_import_graph::Origin::Local(source.to_owned()));
    for (name, public) in funcs {
        match crate::extension_methods::method_name(name) {
            Some(method) => view.add(method, method, Kind::Extension, *public)?,
            None => view.add(name, name, Kind::Fnc, *public)?,
        }
    }
    for (name, public) in constants { view.add(name, name, Kind::Const, *public)?; }
    Ok(view)
}

/// An imported function must exist, be a function and be public.
fn require_function(funcs: &BTreeMap<String, bool>, export: &str, pos: Pos) -> R<()> {
    match funcs.get(export) {
        Some(true) => Ok(()),
        Some(false) => Err(diagnostic(pos, "E_PRIVATE", format!("private imported function '{export}'"))),
        None if crate::extension_methods::find(funcs, export).is_some() => Err(diagnostic(pos, "E_IMPORT_KIND",
            format!("'{export}' is an extension method; use 'import extension {export}'"))),
        None => Err(diagnostic(pos, "E_UNBOUND", format!("unknown exported function '{export}'"))),
    }
}

/// `alias.member(...)` reaches a function, or an extension that takes its
/// receiver as the first argument. Returns the declared name and visibility.
fn namespace_member<'a>(funcs: &'a BTreeMap<String, bool>, member: &str) -> Option<(&'a str, bool)> {
    funcs.get_key_value(member).map(|(name, public)| (name.as_str(), *public))
        .or_else(|| crate::extension_methods::find(funcs, member))
}

/// Source name under which a namespace exposes a declared function.
fn exposed_name(name: &str) -> &str { crate::extension_methods::method_name(name).unwrap_or(name) }

/// In `value.name(...)`, `name` may be an active extension even when an
/// unrelated import binds the same word.
fn active_member(active: &BTreeSet<String>, tokens: &[Token], i: usize, name: &str) -> bool {
    i > 0 && tokens[i - 1].tok == Tok::Dot
        && active.iter().any(|f| crate::extension_methods::method_name(f) == Some(name))
}

/// Files a source imports directly, for planning only. A source this linker
/// cannot parse yields nothing here and is reported when it is linked.
pub(crate) fn relative_imports(source: &str, logical: &Path) -> Vec<PathBuf> {
    let Ok(tokens) = lexer::lex(source) else { return Vec::new() };
    imports(&tokens, logical).map_or_else(|_| Vec::new(), |(found, _)| found.into_iter().map(|i| i.path)
        .filter(|p| p != Path::new(BUILTIN_TEST_SCALAR_KEY)).collect())
}
fn imports(toks: &[Token], logical: &Path) -> R<(Vec<Import>, Vec<Token>)> {
    let mut result = Vec::new();
    // The namespace was normalized on the ORIGINAL input before import
    // extraction. Retain that file-scoped source identity while finding imports.
    let prefix_end = if word(toks.first(), "use") && word(toks.get(1), "namespace") {
        toks.iter().position(|t| t.tok == Tok::Semi)
            .ok_or_else(|| diagnostic(toks[0].pos, "E_SYNTAX", "unterminated namespace header"))? + 1
    } else { 0 };
    let mut i = prefix_end;
    while word(toks.get(i), "import") {
        let pos = toks[i].pos;
        i += 1;
        // Canonical package shorthand is NOT a file import. The bounded
        // relative-file linker must not try a host filesystem lookup.
        // This explicit rejection precedes generic selected-name parsing.
        if word(toks.get(i), "pkg")
            && toks.get(i + 1).is_some_and(|t| matches!(&t.tok, Tok::Str(_))) {
            return Err(diagnostic(pos, "E_UNSUPPORTED",
                "package namespace imports require a verified package-export resolver"));
        }
        // Single explicit function selectors share the checked typed linker.
        // Preserve ordinary natural-name imports (including contextual names
        // followed by from/as). Nominal selectors parse but do not gain a
        // class/module linker merely because their syntax is recognized.
        let explicit_selector = crate::import_v2::extension_kind(toks, i)
            || (word(toks.get(i), "fnc") || word(toks.get(i), "class"))
            && matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(name))
                if name != "from" && name != "as");
        if explicit_selector || crate::import_v2::is_mixed(toks, i) {
            let (mut typed, end) = crate::import_v2::parse_mixed(toks, i)?;
            if !crate::import_v2::local_file_view_group(&typed) {
                return Err(diagnostic(pos, "E_UNSUPPORTED", "only flat local direct-function selections and one file namespace view are linked"));
            }
            let crate::import_v2::Source::Local(value) = &typed.source else { unreachable!() };
            let path = import_path(logical, value, pos)?;
            // A local file is one static public view. Keep its namespace
            // binding distinct from direct function selectors. Only real
            // parsed function declarations participate in typed export lookup.
            let namespace = typed.selectors.iter()
                .find(|s| s.kind == crate::import_v2::Kind::Namespace)
                .map(|s| s.binding.clone());
            let select = |kind| typed.selectors.iter().filter(|s| s.kind == kind)
                .map(|s| (s.path.clone(), s.binding.clone())).collect();
            let names = select(crate::import_v2::Kind::Fnc);
            let extensions = select(crate::import_v2::Kind::Extension);
            typed.selectors.retain(|s| s.kind == crate::import_v2::Kind::Fnc);
            let typed = if typed.selectors.is_empty() { None } else { Some(typed) };
            result.push(Import { path, namespace, names, extensions, typed, pos });
            if result.len() > MAX_BINDINGS { return Err(diagnostic(pos, "E_SOURCE_LIMIT", "too many import declarations")); }
            i = end;
            continue;
        }
        let mut namespace = None;
        let mut names = Vec::new();
        if toks.get(i).is_some_and(|t| t.tok == Tok::Star) {
            i += 1;
            require_word(toks, &mut i, "as", pos)?;
            namespace = Some(take_ident(toks, &mut i, pos)?);
        } else if word(toks.get(i), "namespace")
            && matches!(toks.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(name))
                if name != "from" && name != "as") {
            // A direct source file exposes its checked public namespace view.
            // Keep declared module/class kinds distinct; do not manufacture
            // those declarations or extend the existing file resolver's authority.
            i += 1;
            let requested = take_ident(toks, &mut i, pos)?;
            namespace = Some(if word(toks.get(i), "as") {
                i += 1;
                take_ident(toks, &mut i, pos)?
            } else {
                requested
            });
        } else {
            loop {
                if names.len() >= MAX_BINDINGS {
                    return Err(diagnostic(pos, "E_SOURCE_LIMIT", "too many imported names"));
                }
                let exported = take_ident(toks, &mut i, pos)?;
                if toks.get(i).is_some_and(|t| t.tok == Tok::Dot) {
                    return Err(diagnostic(pos, "E_UNSUPPORTED", "nested exported modules not yet linked"));
                }
                let local = if word(toks.get(i), "as") {
                    i += 1;
                    take_ident(toks, &mut i, pos)?
                } else { exported.clone() };
                names.push((exported, local));
                if toks.get(i).is_some_and(|t| t.tok == Tok::Comma) { i += 1; }
                else { break; }
            }
        }
        require_word(toks, &mut i, "from", pos)?;
        if word(toks.get(i), "pkg") {
            return Err(diagnostic(pos, "E_UNSUPPORTED", "package imports require a package resolver: build with attoc --package"));
        }
        let value = match toks.get(i).map(|t| &t.tok) {
            Some(Tok::Str(s)) => s,
            _ => return Err(diagnostic(pos, "E_SYNTAX", "expected quoted source file")),
        };
        let path = import_path(logical, value, pos)?;
        i += 1;
        if toks.get(i).is_none_or(|t| t.tok != Tok::Semi) {
            return Err(diagnostic(pos, "E_SYNTAX", "expected ';' after file import"));
        }
        i += 1;
        result.push(Import { path, namespace, names, extensions: Vec::new(), typed: None, pos });
        if result.len() > MAX_BINDINGS {
            return Err(diagnostic(pos, "E_SOURCE_LIMIT", "too many import declarations"));
        }
    }
    // Validate the complete binding inventory before any loader invocation.
    let mut names = BTreeSet::new();
    let mut extensions = 0;
    for imp in &result {
        extensions += imp.extensions.len();
        if extensions > MAX_BINDINGS { return Err(diagnostic(imp.pos, "E_SOURCE_LIMIT", "too many extension imports")); }
        for name in imp.namespace.iter().chain(imp.names.iter().map(|(_, local)| local)) {
            if !names.insert(name) { return Err(diagnostic(imp.pos, "E_DUPLICATE", "duplicate file import binding")); }
            if names.len() > MAX_BINDINGS { return Err(diagnostic(imp.pos, "E_SOURCE_LIMIT", "too many file import bindings")); }
        }
    }
    let mut remaining = toks[..prefix_end].to_vec();
    remaining.extend_from_slice(&toks[i..]);
    Ok((result, remaining))
}

pub(crate) fn check_const_bindings(tokens: &[Token], logical: &Path, constants: &BTreeSet<String>) -> R<()> {
    let (imports, _) = imports(tokens, logical)?;
    let mut total = constants.len();
    for import in imports {
        for name in import.namespace.into_iter().chain(import.names.into_iter().map(|(_, local)| local)) {
            if constants.contains(&name) {
                return Err(diagnostic(import.pos, "E_DUPLICATE", format!("duplicate local import '{name}'")));
            }
            total += 1;
            if total > MAX_BINDINGS {
                return Err(diagnostic(import.pos, "E_SOURCE_LIMIT", "too many file import bindings"));
            }
        }
    }
    Ok(())
}

/// Method names that an import header or the file's own `extension mtd`
/// declarations make callable.
pub(crate) fn extension_bindings(header: &[Token], logical: &Path, body: &[Token]) -> R<BTreeSet<String>> {
    let (imports, _) = imports(header, logical)?;
    let mut names: BTreeSet<String> = imports.into_iter()
        .flat_map(|import| import.extensions).map(|(_, local)| local).collect();
    for i in 0..body.len() {
        if word(body.get(i), "extension") && word(body.get(i + 1), "mtd") {
            let after = body[i..].iter().position(|t| t.tok == Tok::RParen).map(|end| i + end + 1);
            if let Some(Token { tok: Tok::Ident(name), .. }) = after.and_then(|at| body.get(at)) {
                names.insert(name.clone());
            }
        }
    }
    Ok(names)
}

/// Preserve file namespace identity validation, then expose only direct functions
/// to the one-hop imported-function linker. A source namespace is not a module,
/// and may never be smuggled into the generated nested module body.
/// Validate the WHOLE token stream before removing the header: duplicate/late
/// namespace declarations must still fail with their original diagnostic.
fn imported_function_tokens(tokens: &[Token], logical: &Path) -> R<Vec<Token>> {
    let normalized = crate::namespace::normalize(tokens, Some(logical))?;
    if !word(normalized.first(), "use") || !word(normalized.get(1), "namespace") {
        return Ok(normalized);
    }
    let end = normalized.iter().position(|t| t.tok == Tok::Semi).ok_or_else(|| {
        diagnostic(normalized[0].pos, "E_SYNTAX", "unterminated namespace header")
    })?;
    // Leave EOF intact, but never emit a file-level declaration inside
    // the generated private module.
    Ok(normalized[end + 1..].to_vec())
}

pub(crate) fn functions(tokens: &[Token]) -> R<(BTreeMap<String, bool>, BTreeSet<usize>)> {
    let mut funcs = BTreeMap::new();
    let mut heads = BTreeSet::new();
    let mut i = 0;
    while tokens.get(i).is_some_and(|t| t.tok != Tok::Eof) {
        let pos = tokens[i].pos;
        let public = word(tokens.get(i), "pub");
        if public { i += 1; }
        if !word(tokens.get(i), "fnc") {
            if tokens[i].tok == Tok::At { return Err(crate::attributes::refuse(&tokens[i..])); }
            return Err(diagnostic(pos, "E_UNSUPPORTED", "imported files support only direct braced fnc declarations"));
        }
        i += 1;
        let head = i;
        let name = take_ident(tokens, &mut i, pos)?;
        if tokens.get(i).is_none_or(|t| t.tok != Tok::LParen) {
            return Err(diagnostic(pos, "E_UNSUPPORTED", "imported function must have parameters"));
        }
        if funcs.insert(name.clone(), public).is_some() {
            return Err(diagnostic(pos, "E_DUPLICATE", format!("duplicate imported function '{name}'")));
        }
        heads.insert(head);
        while tokens.get(i).is_some_and(|t| !matches!(t.tok, Tok::LBrace | Tok::Eof)) { i += 1; }
        if tokens.get(i).is_none_or(|t| t.tok != Tok::LBrace) {
            return Err(diagnostic(pos, "E_UNSUPPORTED", "imported function must have a braced body"));
        }
        i += 1;
        let mut depth = 1;
        while depth > 0 {
            match tokens.get(i).map(|t| &t.tok) {
                Some(Tok::LBrace) => depth += 1,
                Some(Tok::RBrace) => depth -= 1,
                Some(Tok::Eof) | None => return Err(diagnostic(pos, "E_EOF", "unterminated imported function")),
                _ => {}
            }
            if depth > 128 { return Err(diagnostic(pos, "E_NESTING", "imported function nested too deep")); }
            i += 1;
        }
        if funcs.len() > MAX_BINDINGS {
            return Err(diagnostic(pos, "E_SOURCE_LIMIT", "too many imported functions"));
        }
    }
    let mut parser = Parser::new(tokens.to_vec());
    let program = parser.parse_program()?;
    if program.funcs.len() != funcs.len() || !program.classes.is_empty()
        || !program.actors.is_empty() || !program.enums.is_empty() {
        return Err(diagnostic(tokens[0].pos, "E_UNSUPPORTED", "imported source is not a direct-function module"));
    }
    crate::extension_methods::check_declarations(&program.funcs)?;
    Ok((funcs, heads))
}
fn reject_forged_names(tokens: &[Token]) -> R<()> {
    for t in tokens {
        if let Tok::Ident(s) = &t.tok {
            if s.starts_with(RESERVED) {
                return Err(diagnostic(t.pos, "E_RESERVED", "reserved compiler-generated import namespace"));
            }
        }
    }
    Ok(())
}

/// Resolves one hop of relative .atto function imports and returns real
/// tokens for the normal module-lower, production parser, checker and emitter.
pub fn lower<F>(source: &str, logical: &Path, load: F) -> R<Vec<Token>>
where F: FnMut(&Path) -> std::io::Result<String> {
    lower_with_origin(source, logical, load, &mut None, &mut BTreeMap::new(), &mut BTreeMap::new())
}

/// Tracks file identity only while processing a known original source unit.
/// The combined stream has ambiguous positions; never infer its origin.
pub(crate) type ReturnOrigins = BTreeMap<String, (PathBuf, Vec<Pos>)>;

// Certify only a complete single-token scalar return expression. This avoids
// mistaking the initial token of a compound return expression for its origin.
fn scalar_return_sites(tokens: &[Token]) -> Vec<Pos> {
    tokens.windows(3).filter_map(|w| {
        let scalar = matches!(&w[1].tok, Tok::Int(Some(_)) | Tok::Float(_) | Tok::Str(_))
            || word(w.get(1), "true") || word(w.get(1), "false");
        (word(w.first(), "return") && scalar && w[2].tok == Tok::Semi)
            .then_some(w[1].pos)
    }).collect()
}

pub(crate) fn lower_with_origin<F>(source: &str, logical: &Path, load: F,
    origin: &mut Option<PathBuf>, return_origins: &mut ReturnOrigins,
    body_origins: &mut crate::project_body_origin::Bodies) -> R<Vec<Token>>
where F: FnMut(&Path) -> std::io::Result<String> {
    *origin = Some(logical.to_owned());
    if source.len() > crate::SOURCE_CAP {
        return Err(diagnostic(Pos { line: 1, col: 1 }, "E_SOURCE_LIMIT", "source exceeds 64 KiB"));
    }
    if logical.is_absolute() {
        return Err(diagnostic(Pos { line: 1, col: 1 }, "E_IMPORT_PATH", "logical path must be project-relative"));
    }
    // Validate the original file order BEFORE removing imports. Without this,
    // an illegal `import ...; use namespace late;` would be laundered into
    // a first-position header by the import linker.
    let lexed = crate::function_type_spelling::normalize(
        crate::namespace::normalize(&lexer::lex(source)?, Some(logical))?);
    lower_tokens_with_origin(lexed, logical, load, origin, return_origins, body_origins)
}

pub(crate) fn lower_tokens_with_origin<F>(lexed: Vec<Token>, logical: &Path, mut load: F,
    origin: &mut Option<PathBuf>, return_origins: &mut ReturnOrigins,
    body_origins: &mut crate::project_body_origin::Bodies) -> R<Vec<Token>>
where F: FnMut(&Path) -> std::io::Result<String> {
    *origin = Some(logical.to_owned());
    return_origins.clear();
    body_origins.clear();
    let (imports, mut root) = imports(&lexed, logical)?;
    if imports.is_empty() { return Ok(lexed); }
    reject_forged_names(&root)?;
    let extension_headers = crate::extension_methods::lower(&mut root)?;
    // The validated namespace header is file identity, not a declaration:
    // analyze the root's functions without it (it stays in the output).
    let declarations = if word(root.first(), "use") && word(root.get(1), "namespace") {
        let end = root.iter().position(|t| t.tok == Tok::Semi)
            .ok_or_else(|| diagnostic(root[0].pos, "E_SYNTAX", "unterminated namespace header"))?;
        root[end + 1..].to_vec()
    } else { root.clone() };
    let mut parser = Parser::new(declarations);
    let program = parser.parse_program()?;
    if !program.classes.is_empty() || !program.actors.is_empty() || !program.enums.is_empty() {
        return Err(diagnostic(imports[0].pos, "E_UNSUPPORTED", "file linking currently supports direct functions only"));
    }
    crate::extension_methods::require_file_scope(&program, &extension_headers)?;
    let root_names: BTreeSet<_> = program.funcs.iter().map(|f| f.name.clone()).collect();
    // Root functions retain their original symbol. For overloads, a bare
    // symbol is not a sufficient identity; leave them unattributed.
    let root_sites = scalar_return_sites(&root);
    let mut counts = BTreeMap::<&str, usize>::new();
    for f in &program.funcs { *counts.entry(f.name.as_str()).or_default() += 1; }
    for f in &program.funcs {
        if counts.get(f.name.as_str()) != Some(&1) { continue; }
        body_origins.insert(f.name.clone(), (logical.to_owned(), f.clone(), Default::default()));
        let positions: Vec<_> = f.body.iter().filter_map(|stmt| {
            if let crate::ast::Stmt::Return(Some(e), _) = stmt {
                if root_sites.contains(&e.pos) { return Some(e.pos); }
            }
            None
        }).collect();
        if !positions.is_empty() {
            return_origins.insert(f.name.clone(), (logical.to_owned(), positions));
        }
    }
    let mut units = Vec::<FileUnit>::new();
    let mut by_path = BTreeMap::<PathBuf, usize>::new();
    let mut bound = BTreeMap::<String, Binding>::new();
    let mut active = crate::extension_methods::declared(&root_names);
    let mut activations = Vec::new();

    for imp in &imports {
        let id = if let Some(id) = by_path.get(&imp.path) { *id } else {
            if units.len() >= MAX_FILES {
                return Err(diagnostic(imp.pos, "E_SOURCE_LIMIT", "too many imported files"));
            }
            let text = if imp.path == Path::new(BUILTIN_TEST_SCALAR_KEY) {
                BUILTIN_TEST_SCALAR_SOURCE.to_owned()
            } else {
                load(&imp.path).map_err(|e| diagnostic(imp.pos, "E_IMPORT",
                    format!("cannot load source {}: {}", imp.path.display(), load_reason(&e))))?
            };
            if text.len() > crate::SOURCE_CAP {
                return Err(diagnostic(imp.pos, "E_SOURCE_LIMIT", "imported file exceeds 64 KiB"));
            }
            *origin = Some(imp.path.clone());
            let lexed = lexer::lex(&text)?;
            reject_forged_names(&lexed)?;
            let mut normalized = crate::function_type_spelling::normalize(
                crate::namespace::normalize(&lexed, Some(&imp.path))?);
            crate::extension_methods::lower(&mut normalized)?;
            // Any other definition keeps the direct-function check and its diagnostics.
            let provider = if crate::const_import_link::defines_only_constants(&normalized) {
                crate::const_import_link::registry_provider(&normalized, 0)?
            } else {
                None
            };
            let (toks, constants) = match provider {
                Some(provider) => (provider.function_tokens, provider.literals.into_iter()
                    .map(|(name, (public, _))| (name, public)).collect()),
                None => (imported_function_tokens(&normalized, &imp.path)?, BTreeMap::new()),
            };
            let (funcs, heads) = functions(&toks)?;
            *origin = Some(logical.to_owned());
            let module = format!("{RESERVED}{}", units.len());
            let original = Parser::new(toks.clone()).parse_program()?;
            let calls = std::sync::Arc::new(crate::project_body_origin::CallBindings {
                direct: funcs.keys().map(|name| (name.clone(), crate::module_lower::member_name(&module,name))).collect(),
                qualified: BTreeMap::new(),
            });
            for f in original.funcs {
                let symbol = crate::module_lower::member_name(&module, &f.name);
                body_origins.insert(symbol, (imp.path.clone(), f, calls.clone()));
            }
            // Bind only exact parsed function heads to their original file.
            // Preserve original scalar return literal sites before rewriting.
            let heads_order: Vec<_> = heads.iter().copied().collect();
            for (k, &head) in heads_order.iter().enumerate() {
                let Tok::Ident(name) = &toks[head].tok else { unreachable!("validated function head") };
                let end = heads_order.get(k + 1).copied().unwrap_or(toks.len());
                let positions = scalar_return_sites(&toks[head..end]);
                if !positions.is_empty() {
                    return_origins.insert(crate::module_lower::member_name(&module, name),
                        (imp.path.clone(), positions));
                }
            }
            let mut rewritten = Vec::new();
            for (i, t) in toks.iter().enumerate() {
                if !heads.contains(&i) && toks.get(i + 1).is_some_and(|t| t.tok == Tok::LParen)
                    && (i == 0 || toks[i - 1].tok != Tok::Dot) {
                    if let Tok::Ident(name) = &t.tok {
                        if funcs.contains_key(name) {
                            rewritten.push(ident(&module, t.pos));
                            rewritten.push(token(Tok::Dot, t.pos));
                        }
                    }
                }
                if t.tok != Tok::Eof { rewritten.push(t.clone()); }
            }
            let id = units.len();
            by_path.insert(imp.path.clone(), id);
            units.push(FileUnit { module, funcs, constants, tokens: rewritten });
            id
        };
        let file = &units[id];
        if let Some(typed) = &imp.typed {
            use crate::static_import_graph::Scope;
            use crate::import_v2::Source;
            let Source::Local(requested) = &typed.source else { unreachable!() };
            // Actual parsed file declarations, not caller-supplied export metadata.
            // The existing trusted loader authorizes the canonical relative path.
            let view = export_view(requested, &file.funcs, &file.constants).map_err(|mut d| { d.pos = imp.pos; d })?;
            Scope::new().bind_mixed(&view, typed).map_err(|mut d| { d.pos = imp.pos; d })?;
        }
        let mut add = |local: String, export: Option<String>| -> R<()> {
            if root_names.contains(&local) || bound.contains_key(&local) {
                return Err(diagnostic(imp.pos, "E_DUPLICATE", format!("import '{local}' collides with local declaration")));
            }
            bound.insert(local, Binding { module: file.module.clone(), export });
            Ok(())
        };
        if let Some(alias) = &imp.namespace { add(alias.clone(), None)?; }
        for (export, local) in &imp.names {
            require_function(&file.funcs, export, imp.pos)?;
            add(local.clone(), Some(export.clone()))?;
        }
        if let Some((name, _)) = imp.extensions.iter().find(|(name, _)| file.constants.contains_key(name)) {
            return Err(diagnostic(imp.pos, "E_IMPORT_KIND", format!("'{name}' is a constant, not an extension method")));
        }
        activations.extend(crate::extension_methods::activate(
            "", &file.module, &file.funcs, &imp.extensions, &mut active, imp.pos)?);
    }
    // Derive permitted call rewrites from the same validated binding table
    // that authorizes token rewriting. Never infer a target from a name prefix.
    let mut root_calls = crate::project_body_origin::CallBindings::default();
    for name in &root_names { root_calls.direct.insert(name.clone(), name.clone()); }
    for (alias,binding) in &bound {
        if let Some(export) = &binding.export {
            root_calls.direct.insert(alias.clone(), crate::module_lower::member_name(&binding.module, export));
        } else if let Some(unit) = units.iter().find(|u| u.module == binding.module) {
            for (member,public) in &unit.funcs {
                if *public {
                    root_calls.qualified.insert((alias.clone(),exposed_name(member).to_owned()), crate::module_lower::member_name(&binding.module, member));
                }
            }
        }
    }
    let root_calls = std::sync::Arc::new(root_calls);
    for name in &root_names {
        if let Some((_,_,calls)) = body_origins.get_mut(name) { *calls = root_calls.clone(); }
    }
    let mut rewritten_root = Vec::new();
    // The root header is identity metadata, never an imported binding use.
    let header_len = if word(root.first(), "use") && word(root.get(1), "namespace") {
        root.iter().position(|t| t.tok == Tok::Semi)
            .ok_or_else(|| diagnostic(root[0].pos, "E_SYNTAX", "unterminated namespace header"))? + 1
    } else { 0 };
    let mut qualified_member = None;
    for (i, t) in root.iter().enumerate() {
        if i < header_len { rewritten_root.push(t.clone()); continue; }
        if let Some((_, declared)) = qualified_member.take_if(|(at, _)| *at == i) {
            rewritten_root.push(ident(declared, t.pos));
            continue;
        }
        if let Tok::Ident(name) = &t.tok {
            if let Some(binding) = bound.get(name).filter(|_| !active_member(&active, &root, i, name)) {
                if let Some(export) = &binding.export {
                    if root.get(i + 1).is_none_or(|next| next.tok != Tok::LParen)
                        || (i > 0 && root[i - 1].tok == Tok::Dot) {
                        return Err(diagnostic(t.pos, "E_UNSUPPORTED", "imported function supports direct calls only"));
                    }
                    rewritten_root.push(ident(&binding.module, t.pos));
                    rewritten_root.push(token(Tok::Dot, t.pos));
                    rewritten_root.push(ident(export, t.pos));
                } else {
                    let member = match (root.get(i + 1), root.get(i + 2), root.get(i + 3)) {
                        (Some(a), Some(Token { tok: Tok::Ident(s), .. }), Some(c))
                            if a.tok == Tok::Dot && c.tok == Tok::LParen => s,
                        _ => return Err(diagnostic(t.pos, "E_UNSUPPORTED", "namespace import supports qualified direct calls only")),
                    };
                    let file = units.iter().find(|f| f.module == binding.module)
                        .expect("internal import binding references existing file");
                    match namespace_member(&file.funcs, member) {
                        None => return Err(diagnostic(t.pos, "E_UNBOUND", format!("unknown namespace function '{}.{member}'", name))),
                        Some((_, false)) => return Err(diagnostic(t.pos, "E_PRIVATE", format!("private namespace function '{}.{member}'", name))),
                        Some((declared, true)) => qualified_member = Some((i + 2, declared)),
                    }
                    rewritten_root.push(ident(&binding.module, t.pos));
                }
                continue;
            }
        }
        if t.tok != Tok::Eof { rewritten_root.push(t.clone()); }
    }

    *origin = None;
    let mut all = Vec::new();
    // The internal synthetic modules are linker implementation detail.
    // Hoist the validated root namespace to the beginning of the linked
    // token stream; otherwise it would become a falsely "late" header.
    if word(rewritten_root.first(), "use") && word(rewritten_root.get(1), "namespace") {
        let end = rewritten_root.iter().position(|t| t.tok == Tok::Semi)
            .ok_or_else(|| diagnostic(imports[0].pos, "E_SYNTAX", "unterminated namespace header"))?;
        all.extend(rewritten_root.drain(..=end));
    }
    for file in units {
        let pos = imports[0].pos;
        all.extend([ident("define", pos), ident("module", pos), ident(&file.module, pos), ident("as", pos)]);
        all.extend(file.tokens);
        all.push(ident("end", pos));
    }
    all.extend(rewritten_root);
    all.extend(activations);
    all.push(token(Tok::Eof, root.last().map_or(Pos::default(), |t| t.pos)));
    if all.len() > MAX_TOKENS {
        return Err(diagnostic(imports[0].pos, "E_SOURCE_LIMIT", "linked source token budget exceeded"));
    }
    Ok(all)
}


/// Derive a narrow registry export view from real parsed source, never from
/// caller-asserted public/kind flags. This profile admits one explicit source
/// namespace and direct functions only; no transitive imports or nominal ABI.
pub(crate) fn registry_function_exports(source: &str, logical: &Path)
    -> R<(String, BTreeMap<String, bool>)> {
    if source.len() > crate::SOURCE_CAP {
        return Err(diagnostic(Pos::default(), "E_SOURCE_LIMIT", "registry source exceeds limit"));
    }
    let raw = lexer::lex(source)?;
    let normalized = crate::function_type_spelling::normalize(
        crate::namespace::normalize(&raw, Some(logical))?);
    for t in &normalized {
        if matches!(&t.tok, Tok::Ident(s) if s.starts_with("__atto_")) {
            return Err(diagnostic(t.pos, "E_RESERVED", "compiler-generated identifier in registry source"));
        }
    }
    if !word(normalized.first(), "use") || !word(normalized.get(1), "namespace") {
        return Err(diagnostic(Pos::default(), "E_MANIFEST", "registry namespace source requires a namespace header"));
    }
    let end = normalized.iter().position(|t| t.tok == Tok::Semi)
        .ok_or_else(|| diagnostic(Pos::default(), "E_SYNTAX", "unterminated registry namespace"))?;
    let mut names = Vec::new();
    for (i, t) in normalized[2..end].iter().enumerate() {
        match (&t.tok, i % 2) {
            (Tok::Ident(s), 0) => names.push(s.as_str()),
            (Tok::Dot, 1) => {},
            _ => return Err(diagnostic(t.pos, "E_SYNTAX", "invalid registry namespace")),
        }
    }
    let namespace = names.join(".");
    let (exports, _) = functions(&normalized[end + 1..])?;
    if exports.is_empty() {
        return Err(diagnostic(Pos::default(), "E_MANIFEST", "registry namespace contains no functions"));
    }
    Ok((namespace, exports))
}


/// Graph planning for the closed ATP1 snapshot, separate from the legacy
/// caller-supplied one-hop loader. No file contents are reconstructed.
pub(crate) struct LinkedProject {
    pub tokens: Vec<Token>,
    pub bodies: crate::project_body_origin::Bodies,
}

pub(crate) fn plan_project_graph(
    entry: &str, files: &BTreeMap<&str, (&str, u16)>,
) -> Result<crate::browser_project_v1::ProjectGraphPlan, crate::browser_project_v1::ProjectDiagnostic> {
    build_project_graph(entry, files, false).map(|(plan,_)| plan)
}

pub(crate) fn link_project_graph(
    entry: &str, files: &BTreeMap<&str, (&str, u16)>,
) -> Result<LinkedProject, crate::browser_project_v1::ProjectDiagnostic> {
    build_project_graph(entry, files, true).map(|(_,linked)| linked.expect("requested linked graph"))
}

fn build_project_graph(
    entry: &str, files: &BTreeMap<&str, (&str, u16)>, link: bool,
) -> Result<(crate::browser_project_v1::ProjectGraphPlan, Option<LinkedProject>), crate::browser_project_v1::ProjectDiagnostic> {
    use crate::browser_project_v1::{ProjectDiagnostic, ProjectEdge, ProjectGraphPlan};
    type G<T> = Result<T, ProjectDiagnostic>;
    const MAX_EDGES: usize = MAX_FILES * MAX_BINDINGS;
    struct Unit {
        imports: Vec<Import>,
        funcs: BTreeMap<String, bool>,
        tokens: Vec<Token>,
        heads: BTreeSet<usize>,
        path: PathBuf,
    }
    struct Planner<'a> {
        files: &'a BTreeMap<&'a str, (&'a str, u16)>,
        units: BTreeMap<u16, Unit>,
        states: BTreeMap<u16, u8>,
        postorder: Vec<u16>,
        edges: Vec<ProjectEdge>,
    }
    fn located(file: u16, diagnostic: Diagnostic) -> ProjectDiagnostic {
        ProjectDiagnostic { diagnostic, file_index: Some(file) }
    }
    impl Planner<'_> {
        fn parse(&mut self, path: &str, source: &str, id: u16) -> G<()> {
            if self.units.contains_key(&id) { return Ok(()); }
            let parsed = (|| -> R<Unit> {
                let tokens = crate::function_type_spelling::normalize(
                    crate::namespace::normalize(&lexer::lex(source)?, Some(Path::new(path)))?);
                reject_forged_names(&tokens)?;
                let (edges, mut body) = imports(&tokens, Path::new(path))?;
                // Import bindings are identifiers, not contextual keywords.
                // Check even unused aliases, before entering the graph or
                // rewriting tokens. Preserve the legacy one-hop API.
                for imp in &edges {
                    for local in imp.namespace.iter().chain(imp.names.iter().map(|(_,local)| local)) {
                        if crate::parser::is_reserved(local) {
                            return Err(diagnostic(imp.pos,"E_SYNTAX",
                                format!("reserved keyword '{local}' cannot be an import binding")));
                        }
                    }
                }
                body = imported_function_tokens(&body, Path::new(path))?;
                crate::extension_methods::lower(&mut body)?;
                // This opt-in direct-function graph cannot grant cross-file
                // annotation or library expansion authority.
                if crate::allocation_guarantees::present(&body) {
                    return Err(diagnostic(Pos::default(),"E_ANNOTATION_LINK_UNVERIFIED",
                        "annotated project source requires verified linked effects"));
                }
                let (funcs, heads) = functions(&body)?;
                // Every immediate import must bind within this file only.
                for imp in &edges {
                    for local in imp.namespace.iter().chain(imp.names.iter().map(|(_, local)| local)) {
                        if funcs.contains_key(local) {
                            return Err(diagnostic(imp.pos, "E_DUPLICATE",
                                format!("import '{local}' collides with local declaration")));
                        }
                    }
                }
                Ok(Unit { imports: edges, funcs, tokens:body, heads, path:PathBuf::from(path) })
            })().map_err(|d| located(id,d))?;
            self.units.insert(id, parsed);
            Ok(())
        }
        fn visit(&mut self, path: &str, source: &str, id: u16) -> G<()> {
            self.parse(path, source, id)?;
            self.states.insert(id, 1);
            // Copy only bounded import metadata; source and tokens are never
            // joined, and each canonical unit is parsed at most once.
            let edges = self.units[&id].imports.clone();
            let mut active = crate::extension_methods::declared(self.units[&id].funcs.keys());
            for imp in edges {
                if self.edges.len() >= MAX_EDGES {
                    return Err(located(id, diagnostic(imp.pos,"E_SOURCE_LIMIT","project graph edge limit")));
                }
                let target = imp.path.components().map(|c| c.as_os_str().to_str())
                    .collect::<Option<Vec<_>>>().map(|parts| parts.join("/"));
                let (target, (text, dep)) = target.as_deref().and_then(|p| self.files.get_key_value(p))
                    .map(|(p,(s,i))| (*p,(*s,*i)))
                    .ok_or_else(|| located(id, diagnostic(imp.pos,"E_IMPORT","project file not supplied")))?;
                if self.states.get(&dep) == Some(&1) {
                    return Err(located(id, diagnostic(imp.pos,"E_IMPORT_CYCLE","cyclic project import")));
                }
                self.parse(target, text, dep)?;
                let unit = &self.units[&dep];
                // Validate EVERY immediate edge, including edges to already
                // completed units. A prior importer never grants visibility.
                if let Some(typed) = &imp.typed {
                    use crate::static_import_graph::Scope;
                    use crate::import_v2::Source;
                    let Source::Local(requested) = &typed.source else { unreachable!() };
                    let view = export_view(requested, &unit.funcs, &BTreeMap::new()).map_err(|mut d| { d.pos=imp.pos; located(id,d) })?;
                    Scope::new().bind_mixed(&view,typed).map_err(|mut d| { d.pos=imp.pos; located(id,d) })?;
                }
                for (export,_) in &imp.names {
                    require_function(&unit.funcs, export, imp.pos).map_err(|d| located(id,d))?;
                }
                crate::extension_methods::activate("", "", &unit.funcs, &imp.extensions, &mut active, imp.pos)
                    .map_err(|d| located(id,d))?;
                self.edges.push(ProjectEdge { importer:id, dependency:dep, pos:imp.pos });
                if self.states.get(&dep) != Some(&2) { self.visit(target,text,dep)?; }
            }
            self.states.insert(id,2);
            self.postorder.push(id);
            Ok(())
        }
    }
    let (source,id) = files.get(entry).copied().ok_or_else(|| ProjectDiagnostic::from(
        diagnostic(Pos::default(),"E_PROJECT_FORMAT","entry not supplied")))?;
    // A closed entry has no provider to discover or qualify. These
    // declarations need the ordinary frontend before a direct-function
    // scan can understand them. Never extend this path to dependencies.
    if files.len() == 1 {
        let tokens = lexer::lex(source).map_err(|d| located(id, d))?;
        let special = tokens.iter().enumerate().any(|(i, t)| {
            (word(Some(t), "fnc") && matches!(tokens.get(i + 2).map(|t| &t.tok), Some(Tok::Lt)))
                || (word(Some(t), "mtd") && matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::LParen)))
                || ((word(Some(t), "susp") || word(Some(t), "suspends")) && word(tokens.get(i + 1), "fnc"))
        }) || crate::typed_overflow_wasm_v1::division_handler(&tokens);
        if special && crate::source_local_nominals(&tokens) && !crate::allocation_guarantees::present(&tokens) {
            reject_forged_names(&tokens).map_err(|d| located(id, d))?;
            if tokens.len() > MAX_TOKENS {
                return Err(located(id, diagnostic(Pos::default(), "E_SOURCE_LIMIT", "linked project token budget exceeded")));
            }
            let graph = ProjectGraphPlan { entry: id, postorder: vec![id], edges: Vec::new() };
            let linked = link.then(|| LinkedProject { tokens, bodies: Default::default() });
            return Ok((graph, linked));
        }
    }
    let mut plan = Planner { files, units:BTreeMap::new(),states:BTreeMap::new(),postorder:vec![],edges:vec![] };
    plan.visit(entry,source,id)?;
    let linked = if link {
        // Assign synthetic identities by graph order, not ATP1 record order.
        // Distinct paths remain distinct even when their function names match.
        let modules: BTreeMap<_,_> = plan.postorder.iter().enumerate()
            .filter(|(_,file)| **file != id)
            .map(|(n,file)| (*file,format!("{RESERVED}{n}"))).collect();
        let mut combined = Vec::new();
        let mut activations = Vec::new();
        let mut bodies = crate::project_body_origin::Bodies::new();
        let entry_names = &plan.units[&id].funcs;
        for file in &plan.postorder {
            let unit = &plan.units[file];
            let own_module = modules.get(file);
            let mut bound = BTreeMap::<String, Binding>::new();
            let mut active = crate::extension_methods::declared(unit.funcs.keys());
            let mut calls = crate::project_body_origin::CallBindings::default();
            for name in unit.funcs.keys() {
                let symbol = own_module.map_or_else(|| name.clone(),
                    |m| crate::module_lower::member_name(m,name));
                calls.direct.insert(name.clone(), symbol);
            }
            // Resolve only the imports declared by this immediate consumer.
            // The planner has already checked every named export and cycle.
            for imp in &unit.imports {
                let target = imp.path.components().map(|c| c.as_os_str().to_str())
                    .collect::<Option<Vec<_>>>().map(|parts| parts.join("/"));
                let dep = target.as_deref().and_then(|p| files.get(p)).map(|(_,i)| *i)
                    .ok_or_else(|| located(*file,diagnostic(imp.pos,"E_IMPORT","project file not supplied")))?;
                let module = modules.get(&dep)
                    .ok_or_else(|| located(*file,diagnostic(imp.pos,"E_IMPORT_CYCLE","entry cannot be imported")))?;
                if let Some(alias) = &imp.namespace {
                    bound.insert(alias.clone(),Binding { module:module.clone(),export:None });
                    for (member,public) in &plan.units[&dep].funcs {
                        if *public {
                            calls.qualified.insert((alias.clone(),exposed_name(member).to_owned()),
                                crate::module_lower::member_name(module,member));
                        }
                    }
                }
                for (export,local) in &imp.names {
                    bound.insert(local.clone(),Binding { module:module.clone(),export:Some(export.clone()) });
                    calls.direct.insert(local.clone(),crate::module_lower::member_name(module,export));
                }
                activations.extend(crate::extension_methods::activate(own_module.map_or("", String::as_str),
                    module, &plan.units[&dep].funcs, &imp.extensions, &mut active, imp.pos)
                    .map_err(|d| located(*file,d))?);
            }
            let calls = std::sync::Arc::new(calls);
            let original = Parser::new(unit.tokens.clone()).parse_program()
                .map_err(|d| located(*file,d))?;
            for f in original.funcs {
                let symbol = own_module.map_or_else(|| f.name.clone(),
                    |m| crate::module_lower::member_name(m,&f.name));
                bodies.insert(symbol,(unit.path.clone(),f,calls.clone()));
            }
            let pos = unit.tokens.first().map_or(Pos::default(), |t| t.pos);
            if let Some(module) = own_module {
                combined.extend([ident("define",pos),ident("module",pos),ident(module,pos),ident("as",pos)]);
            }
            let mut i = 0;
            while i < unit.tokens.len() {
                let t = &unit.tokens[i];
                if t.tok == Tok::Eof { i+=1; continue; }
                if let Tok::Ident(name) = &t.tok {
                    let after_dot = i > 0 && unit.tokens[i-1].tok == Tok::Dot;
                    let next_call = unit.tokens.get(i+1).is_some_and(|t| t.tok == Tok::LParen);
                    if let Some(binding) = bound.get(name).filter(|_| !active_member(&active, &unit.tokens, i, name)) {
                        if after_dot || unit.heads.contains(&i) {
                            return Err(located(*file,diagnostic(t.pos,"E_UNSUPPORTED","import binding cannot be a member or declaration")));
                        }
                        if let Some(export) = &binding.export {
                            if !next_call {
                                return Err(located(*file,diagnostic(t.pos,"E_UNSUPPORTED","imported function supports direct calls only")));
                            }
                            combined.extend([ident(&binding.module,t.pos),token(Tok::Dot,t.pos),ident(export,t.pos)]);
                            i+=1; continue;
                        }
                        let member = match (unit.tokens.get(i+1),unit.tokens.get(i+2),unit.tokens.get(i+3)) {
                            (Some(dot),Some(Token{tok:Tok::Ident(member),..}),Some(open))
                                if dot.tok==Tok::Dot && open.tok==Tok::LParen => member,
                            _ => return Err(located(*file,diagnostic(t.pos,"E_UNSUPPORTED","namespace import supports qualified direct calls only"))),
                        };
                        let dep = modules.iter().find(|(_,m)| **m == binding.module)
                            .map(|(id,_)| *id).expect("validated module");
                        let declared = match namespace_member(&plan.units[&dep].funcs, member) {
                            Some((declared, true)) => declared,
                            Some((_, false)) => return Err(located(*file,diagnostic(t.pos,"E_PRIVATE","private imported namespace function"))),
                            None => return Err(located(*file,diagnostic(t.pos,"E_UNBOUND","unknown imported namespace function"))),
                        };
                        combined.extend([ident(&binding.module,t.pos),unit.tokens[i+1].clone(),ident(declared,unit.tokens[i+2].pos)]);
                        i+=3; continue;
                    }
                    if !after_dot && next_call && !unit.heads.contains(&i) {
                        if let Some(module) = own_module {
                            if unit.funcs.contains_key(name) {
                                combined.extend([ident(module,t.pos),token(Tok::Dot,t.pos)]);
                            } else if entry_names.contains_key(name) {
                                // Flattening cannot expose entry-owned callables
                                // to a dependency that never imported them.
                                return Err(located(*file,diagnostic(t.pos,"E_UNBOUND","entry function is outside this file's import scope")));
                            }
                        }
                    }
                }
                combined.push(t.clone());
                i+=1;
            }
            if own_module.is_some() { combined.push(ident("end",pos)); }
            if combined.len() > MAX_TOKENS {
                return Err(ProjectDiagnostic::from(diagnostic(Pos::default(),"E_SOURCE_LIMIT","linked project token budget exceeded")));
            }
        }
        combined.extend(activations);
        combined.push(token(Tok::Eof,Pos::default()));
        if combined.len() > MAX_TOKENS {
            return Err(ProjectDiagnostic::from(diagnostic(Pos::default(),"E_SOURCE_LIMIT","linked project token budget exceeded")));
        }
        Some(LinkedProject { tokens:combined,bodies })
    } else { None };
    Ok((ProjectGraphPlan { entry:id,postorder:plan.postorder,edges:plan.edges },linked))
}
