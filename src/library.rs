//! Compiler-owned `core`, `alloc` and `std` library units
//! (atto-spec language/core-alloc-std-libraries-v1.md).
//!
//! `import module num from "core/num";` resolves to source embedded in this
//! compiler, never to the filesystem or a package. Each unit is one
//! `define module <unit> as ... end`. Expansion blanks the import statement
//! (keeping line/column positions of the user's code) and appends the unit
//! sources, dependencies first, so the ordinary single-file pipeline
//! (module_lower, parser, checker, Wasm emitter) compiles them.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{self, Tok, Token};
use crate::shared_units::SHARED_UNITS;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU8, Ordering};

type R<T> = Result<T, Diagnostic>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Core,
    Alloc,
    Std,
    Actor,
}

impl Layer {
    pub fn name(self) -> &'static str {
        match self {
            Layer::Core => "atto.core",
            Layer::Alloc => "atto.alloc",
            Layer::Std => "atto.std",
            Layer::Actor => "atto.actor",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetOs {
    Posix,
    Windows,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OsFilter {
    Any,
    Posix,
    Windows,
}

struct Unit {
    /// The module's name: the one the file declares, or else the file's own name.
    name: &'static str,
    source: &'static str,
}

/// Names that differ from the file's name in atto-common-source: one name for
/// both versions of `std/path`, and the names this compiler used first.
const OTHER_NAMES: &[(&str, OsFilter, &str)] = &[
    ("alloc/arena_lifecycle", OsFilter::Any, "alloc/policy/arena_lifecycle"),
    ("core/arena_limits", OsFilter::Any, "core/policy/arena_limits"),
    ("core/tcp_policy", OsFilter::Any, "core/net/tcp_policy"),
    ("std/path", OsFilter::Posix, "std/path_posix"),
    ("std/path", OsFilter::Windows, "std/path_windows"),
    ("std/stream_watermarks", OsFilter::Any, "core/stream_watermarks"),
    ("std/sync", OsFilter::Any, "core/policy/sync"),
];

const MAX_UNITS: usize = 32;

static TARGET_OS: AtomicU8 = AtomicU8::new(if cfg!(windows) { 2 } else { 1 });

/// Select the OS family for platform-variant units such as `std/path`.
pub fn set_target_os(os: TargetOs) {
    TARGET_OS.store(if os == TargetOs::Windows { 2 } else { 1 }, Ordering::Relaxed);
}

thread_local! {
    static SCOPED_TARGET_OS: std::cell::Cell<Option<TargetOs>> = const { std::cell::Cell::new(None) };
}

pub fn target_os() -> TargetOs {
    SCOPED_TARGET_OS.with(|slot| slot.get()).unwrap_or_else(||
        if TARGET_OS.load(Ordering::Relaxed) == 2 { TargetOs::Windows } else { TargetOs::Posix })
}

/// Pin a build's target on the current synchronous compiler thread, without
/// changing the global default for concurrent builds. Restore on unwind.
pub(crate) fn with_target_os<T>(os: TargetOs, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<TargetOs>);
    impl Drop for Restore {
        fn drop(&mut self) { SCOPED_TARGET_OS.with(|slot| slot.set(self.0)); }
    }
    let old = SCOPED_TARGET_OS.with(|slot| slot.replace(Some(os)));
    let _restore = Restore(old);
    f()
}

fn err(pos: Pos, code: &'static str, msg: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, msg)
}

/// True for any selector under a reserved library root.
pub fn is_reserved(selector: &str) -> bool {
    ["core", "alloc", "std", "atto.core", "atto.alloc", "atto.std", "atto.actor", "ores.core", "ores.std"]
        .iter()
        .any(|root| selector == *root || selector.starts_with(&format!("{root}/"))
            || (matches!(*root, "core" | "alloc" | "std") && selector.starts_with(&format!("{root}."))))
}

/// Canonical `<layer>.<unit>` and legacy quoted `atto.<layer>/<unit>` /
/// `<layer>/<unit>` (optional legacy `.atto` suffix). A unit in a folder is
/// `core/net/tcp_policy` or `core.net.tcp_policy`. No `ores.*`.
pub fn normalize(selector: &str) -> Option<(Layer, Cow<'_, str>)> {
    // AttoLang names only: ores.* is reserved (fails closed) but never a selector.
    const PREFIXES: &[(&str, Layer)] = &[
        ("atto.core/", Layer::Core), ("core/", Layer::Core),
        ("atto.alloc/", Layer::Alloc), ("alloc/", Layer::Alloc),
        ("atto.std/", Layer::Std), ("std/", Layer::Std),
        ("atto.actor/", Layer::Actor),
        ("core.", Layer::Core), ("alloc.", Layer::Alloc), ("std.", Layer::Std),
    ];
    for (prefix, layer) in PREFIXES {
        if let Some(rest) = selector.strip_prefix(prefix) {
            let (unit, separator) = if prefix.ends_with('.') { (rest, '.') }
                else { (rest.strip_suffix(".atto").unwrap_or(rest), '/') };
            let ok = unit.len() <= 64 && unit.split(separator).all(|part|
                part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
            let unit = if separator == '.' && unit.contains('.') { Cow::Owned(unit.replace('.', "/")) }
                else { Cow::Borrowed(unit) };
            return ok.then_some((*layer, unit));
        }
    }
    None
}

fn find(layer: Layer, unit: &str, os: TargetOs) -> Option<Unit> {
    let name = format!("{}/{unit}", layer.name().trim_start_matches("atto."));
    let name = OTHER_NAMES.iter().find(|(other, filter, _)| *other == name && match filter {
        OsFilter::Any => true,
        OsFilter::Posix => os == TargetOs::Posix,
        OsFilter::Windows => os == TargetOs::Windows,
    }).map_or(name.as_str(), |(_, _, file)| file);
    let at = SHARED_UNITS.binary_search_by_key(&name, |(file, _)| file).ok()?;
    let (file, source) = SHARED_UNITS[at];
    Some(Unit { name: declared_module(source).unwrap_or(module_name(file)), source })
}

/// `tcp_policy` for `net/tcp_policy`.
fn module_name(path: &str) -> &str { path.rsplit('/').next().unwrap_or(path) }

/// The module a library file declares. A file without one becomes the module that an import names.
fn declared_module(source: &str) -> Option<&str> {
    source.lines().find_map(|line| {
        let line = line.trim_start();
        let line = line.strip_prefix("pub ").unwrap_or(line).strip_prefix("define ")?;
        line.strip_prefix("pub ").unwrap_or(line).strip_prefix("module ")?.split_whitespace().next()
    })
}

struct LibImport {
    binding: String,
    member: Option<String>,
    aliases: Vec<String>,
    v2: bool,
    selector: String,
    pos: Pos,
    start: usize,
    end: usize,
}

impl LibImport {
    /// True if the program's name for the import is not simply the name of the linked module.
    fn is_renamed(&self) -> bool {
        self.v2 || self.aliases.iter().any(|alias| *alias != self.binding)
    }
}

fn byte_offset(source: &str, pos: Pos) -> usize {
    let (mut line, mut col) = (1u32, 1u32);
    for (offset, c) in source.char_indices() {
        if line == pos.line && col == pos.col {
            return offset;
        }
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    source.len()
}

fn ident(t: Option<&Token>) -> Option<&str> {
    match t.map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn binding_path(tokens: &[Token], pos: Pos) -> R<String> {
    if tokens.is_empty() || tokens.len() > 15 || tokens.len() % 2 == 0 {
        return Err(err(pos, "E_IMPORT", "invalid bounded import path"));
    }
    let mut parts = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if i % 2 == 1 {
            if token.tok != Tok::Dot { return Err(err(token.pos, "E_IMPORT", "expected dot in import path")); }
        } else if let Some(name) = ident(Some(token)) {
            // `sync` is a keyword only before `task`. std/sync is a module, and
            // the parser already accepts `sync.name(...)`.
            if (crate::parser::is_reserved(name) && name != "sync") || matches!(name, "pkg" | "enum" | "use" | "declare" | "mtd") || name.len() > 64
                || name.starts_with("__atto_") {
                return Err(err(token.pos, "E_IMPORT", "invalid import binding identifier"));
            }
            parts.push(name);
        } else { return Err(err(token.pos, "E_IMPORT", "expected import identifier")); }
    }
    Ok(parts.join("."))
}

/// Shared parser for one complete builtin import clause, excluding semicolon.
/// No loading, registry lookup or binding publication occurs here.
fn parse_builtin_clause(body: &[Token]) -> R<Option<LibImport>> {
    let pos = body.first().map_or(Pos::default(), |t| t.pos);
    if ident(body.first()) != Some("import") { return Ok(None); }
    // Inspect only the source after 'from', never an arbitrary string
    // elsewhere in the clause. Recognize malformed reserved bare paths
    // too, so they cannot fall through to a file loader.
    let source_at = body.iter().position(|t| matches!(&t.tok, Tok::Ident(s) if s == "from"))
        .map(|at| at + 1);
    let mut selector = None;
    let mut requested = None;
    let mut direct = false;
    let mut explicit_alias = false;
    let mut legacy_module = false;
    let mut selected = None;
    if let Some(at) = source_at {
        let explicit_package = ident(body.get(at)) == Some("pkg");
        let source = if explicit_package { &body[at + 1..] } else { &body[at..] };
        let quoted = match source.first().map(|t| &t.tok) {
            Some(Tok::Str(s)) => Some(s.clone()),
            _ => None,
        };
        let bare_reserved = matches!(ident(source.first()), Some("core" | "alloc" | "std"));
        if explicit_package {
            if quoted.as_deref().is_some_and(is_reserved) || bare_reserved {
                return Err(err(pos, "E_UNSUPPORTED", "explicit package selector cannot use compiler-owned library resolution"));
            }
        } else if quoted.as_deref().is_some_and(is_reserved) {
            if source.len() != 1 {
                return Err(err(pos, "E_IMPORT", "malformed builtin selector"));
            }
            // These sources are compiled by the bounded embedded .atto linker.
            // Never send an explicit package or an unknown path to a loader.
            if let Some(raw) = quoted.as_deref() {
                if crate::import_link::TEST_SCALAR_ALIASES.contains(&raw) {
                    return Ok(None);
                }
                if (raw.starts_with("std/") || raw.starts_with("atto.std/"))
                    && normalize(raw).and_then(|(layer, unit)| find(layer, &unit, target_os())).is_none()
                {
                    return Err(err(pos, "E_UNSUPPORTED", format!(
                        "unknown compiler-owned atto.std module '{raw}' (standard library import)")));
                }
            }
            selector = quoted;
        } else if bare_reserved {
            let parts: Vec<_> = source.iter().step_by(2).filter_map(|t| ident(Some(t))).collect();
            if parts.len() < 2 || source.len() != parts.len() * 2 - 1
                || source.iter().skip(1).step_by(2).any(|t| t.tok != Tok::Dot) {
                return Err(err(pos, "E_IMPORT", "builtin selector must be a dotted identity"));
            }
            selector = Some(parts.join("."));
        }
        if selector.is_some() {
            // The bounded const linker owns quoted file selectors. Do not
            // reinterpret a typed constant import as a builtin namespace
            // binding or erase the import before its path validation.
            if ident(body.get(1)) == Some("const") {
                return Err(err(pos, "E_IMPORT_PATH",
                    "constant file import needs a project-relative ./ or ../ .atto path"));
            }
            // A typed member import binds one public function from the same
            // compiler-owned registry used by builtin tree imports.
            if ident(body.get(1)) == Some("fnc") {
                let raw = selector.as_deref().unwrap();
                let (layer, name) = normalize(raw).ok_or_else(|| err(pos, "E_IMPORT", "invalid builtin function selector"))?;
                let unit = find(layer, &name, target_os()).ok_or_else(|| err(pos, "E_IMPORT",
                    format!("unknown compiler-owned {} module '{raw}'", layer.name())))?;
                let left = &body[2..at - 1];
                let (member, alias) = match left {
                    [member] => (binding_path(std::slice::from_ref(member), pos)?, binding_path(std::slice::from_ref(member), pos)?),
                    [member, as_token, alias] if ident(Some(as_token)) == Some("as") =>
                        (binding_path(std::slice::from_ref(member), pos)?, binding_path(std::slice::from_ref(alias), pos)?),
                    _ => return Err(err(pos, "E_IMPORT_KIND", "typed builtin function import requires one member and optional alias")),
                };
                check_builtin_function(&unit, &member, pos)?;
                return Ok(Some(LibImport { binding: unit.name.to_string(), member: Some(member), aliases: vec![alias], v2: true, selector: raw.to_string(), pos, start: 0, end: 0 }));
            }
            let mut left = &body[1..at - 1];
            legacy_module = ident(left.first()) == Some("module");
            if legacy_module || ident(left.first()) == Some("namespace") { left = &left[1..]; }
            if let Some(at) = left.iter().position(|t| ident(Some(t)) == Some("as")) {
                if legacy_module { return Err(err(pos, "E_IMPORT", "legacy module import does not accept aliases")); }
                selected = Some(binding_path(&left[..at], pos)?);
                requested = Some(binding_path(&left[at + 1..], pos)?);
                explicit_alias = true;
            } else {
                requested = Some(binding_path(left, pos)?);
            }
        }
    } else {
        let mut left = &body[1..];
        if ident(left.first()) == Some("namespace") { left = &left[1..]; }
        if matches!(ident(left.first()), Some("core" | "alloc" | "std")) {
            direct = true;
            let as_at = left.iter().position(|t| matches!(&t.tok, Tok::Ident(s) if s == "as"));
            let source = &left[..as_at.unwrap_or(left.len())];
            selector = Some(binding_path(source, pos)?);
            if let Some(at) = as_at {
                explicit_alias = true;
                requested = Some(binding_path(&left[at + 1..], pos)?);
            } else if ident(body.get(1)) == Some("namespace") {
                requested = selector.clone();
            }
        }
    }
    if let Some(selector) = selector {
        let (layer, unit) = normalize(&selector).ok_or_else(|| err(pos, "E_IMPORT",
            format!("unknown compiler-owned {} module '{}'", reserved_layer_name(&selector), selector)))?;
        let canonical = format!("{}.{}", layer.name().trim_start_matches("atto."), unit.replace('/', "."));
        let known = find(layer, &unit, target_os());
        let unit = module_name(&unit);
        if selected.as_deref().is_some_and(|name| name != unit && name != canonical.as_str()) {
            return Err(err(pos, "E_IMPORT", "namespace selection does not match builtin identity"));
        }
        let v2 = !legacy_module;
        let mut aliases = Vec::new();
        let module = known.as_ref().map_or(unit, |known| known.name);
        if legacy_module {
            if requested.as_deref() != Some(module) {
                return Err(err(pos, "E_IMPORT",
                    format!("library file '{selector}' has the module '{module}'")));
            }
            aliases.push(module.to_string());
        } else if explicit_alias {
            aliases.push(requested.ok_or_else(|| err(pos, "E_IMPORT", "missing alias"))?);
        } else if requested.as_deref() == Some(canonical.as_str()) {
            aliases.push(canonical);
        } else if (direct && requested.is_none()) || requested.as_deref() == Some(unit) {
            aliases.push(unit.to_string());
            aliases.push(canonical);
        } else {
            return Err(err(pos, "E_IMPORT", "use a natural or canonical binding, or direct import with an explicit as alias"));
        }
        return Ok(Some(LibImport {
            binding: module.to_string(),
            member: None,
            aliases,
            v2,
            selector,
            pos,
            start: 0,
            end: 0,
        }));
    }

    Ok(None)
}

fn check_builtin_function(unit: &Unit, member: &str, pos: Pos) -> R<()> {
    let tokens = lexer::lex(unit.source)?;
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match token.tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 && ident(Some(token)) == Some("fnc") && ident(tokens.get(i+1)) == Some(member) {
            return if i > 0 && ident(tokens.get(i-1)) == Some("pub") { Ok(()) }
                else { Err(err(pos, "E_PRIVATE", "private builtin function")) };
        }
    }
    Err(err(pos, "E_UNBOUND", "unknown builtin function"))
}

/// Resolve tree leaves against the compiler-owned flat unit catalog, never
/// against external files or caller-supplied declarations. The existing
/// module lowerer independently enforces function visibility at calls.
fn builtin_tree(tokens: &[Token], start: usize, end: usize) -> R<Option<Vec<LibImport>>> {
    use crate::import_v2::Kind;
    let body=&tokens[start+1..end];
    if body.iter().any(|t| ident(Some(t))==Some("from")) {return Ok(None);}
    let typed=matches!(ident(body.first()),Some("fnc"|"namespace"|"class"|"module"|"const"|"actor"|"enum"|"trait"|"interface"|"type"));
    let root=if typed {1}else{0};
    if !matches!(ident(body.get(root)),Some("core"|"alloc"|"std")) {return Ok(None);}
    let is_tree=body.iter().any(|t| t.tok==Tok::LBrace)
        || body.get(root+4).is_some_and(|_|body.get(root+3).is_some_and(|t|t.tok==Tok::Dot))
        || (typed && ident(body.first())!=Some("namespace"));
    if !is_tree {return Ok(None);}
    let pos=tokens[start].pos;
    let (leaves,next)=crate::import_tree::parse(tokens,start+1)?;
    if next!=end+1 {return Err(err(pos,"E_SYNTAX","invalid builtin tree extent"));}
    let mut out=Vec::new();
    for leaf in leaves {
        let parts:Vec<_>=leaf.path.split('.').collect();
        if parts.len()<2 {
            return Err(err(pos,"E_IMPORT","builtin tree requires a registered library unit"));
        }
        // The whole path is a unit, or all but the last part is one and that part is its function.
        let lookup=|n:usize|{
            let selector=parts[..n].join(".");
            let (layer,name)=normalize(&selector)?;
            find(layer,&name,target_os()).map(|unit|(selector.clone(),unit))
        };
        let (selector,unit,has_member)=match lookup(parts.len()) {
            Some((selector,unit))=>(selector,unit,false),
            None=>{
                let (selector,unit)=(parts.len()>2).then(||lookup(parts.len()-1)).flatten()
                    .ok_or_else(||err(pos,"E_IMPORT","unknown builtin tree unit"))?;
                (selector,unit,true)
            }
        };
        let member=if has_member {
            if leaf.group_self || leaf.kind.is_some_and(|k|k!=Kind::Fnc) || leaf.binding.contains('.') {
                return Err(err(pos,"E_IMPORT_KIND","builtin function leaf kind or alias mismatch"));
            }
            let member=parts[parts.len()-1];
            check_builtin_function(&unit, member, pos)?;
            Some(member.to_string())
        }else{
            if leaf.kind.is_some_and(|k|k!=Kind::Namespace){
                return Err(err(pos,"E_IMPORT_KIND","builtin unit is a namespace"));
            }
            None
        };
        out.push(LibImport{binding:unit.name.to_string(),member,aliases:vec![leaf.binding],v2:true,selector,pos,start:0,end:0});
    }
    Ok(Some(out))
}

/// Syntax tooling uses the same classifier as the executable builtin lane.
/// The return value includes only lexical bindings, never runtime objects.
pub(crate) fn builtin_bindings(tokens: &[Token], start: usize) -> R<Option<(Vec<String>, usize)>> {
    let mut end = start;
    while tokens.get(end).is_some_and(|t| !matches!(t.tok, Tok::Semi | Tok::Eof)) { end += 1; }
    let Some(body) = tokens.get(start..end) else { return Ok(None); };
    if tokens.get(end).is_some_and(|t|t.tok==Tok::Semi) {
        if let Some(imports)=builtin_tree(tokens,start,end)? {return Ok(Some((imports.into_iter().flat_map(|i|i.aliases).collect(),end+1)));}
    }
    if ident(body.get(1)) == Some("fnc") && tokens.get(end).is_some_and(|t| t.tok == Tok::Semi) {
        if let Some(imp) = parse_builtin_clause(body)? {
            return Ok(Some((imp.aliases, end + 1)));
        }
    }
    // Preserve legacy syntax-only external and typed symbol admission. An
    // explicit pkg domain is never a builtin, even for reserved spellings.
    // The executable dispatcher independently rejects unsupported resolution.
    if matches!(ident(body.get(1)), Some("pkg" | "const" | "fnc" | "class" | "actor" | "enum" | "type" | "trait" | "interface"))
        || body.iter().any(|t| ident(Some(t)) == Some("pkg"))
        || body.get(1).is_some_and(|t| t.tok == Tok::Star) {
        return Ok(None);
    }
    let Some(imp) = parse_builtin_clause(body)? else { return Ok(None); };
    if tokens.get(end).is_none_or(|t| t.tok != Tok::Semi) {
        return Err(err(imp.pos, "E_SYNTAX", "expected semicolon after builtin import"));
    }
    Ok(Some((imp.aliases, end + 1)))
}

/// Header-position library imports of the form
/// `import module <name> from "<selector>";` with a reserved selector.
fn library_imports(source: &str) -> R<Vec<LibImport>> {
    let toks = lexer::lex(source)?;
    let mut out = Vec::new();
    let mut i = 0;
    // Optional `use [default] namespace ...;` header.
    if ident(toks.get(i)) == Some("use") {
        while i < toks.len() && toks[i].tok != Tok::Semi {
            i += 1;
        }
        i += 1;
    }
    while ident(toks.get(i)) == Some("import") {
        let start_tok = i;
        let mut j = i;
        while j < toks.len() && !matches!(toks[j].tok, Tok::Semi | Tok::Eof) {
            j += 1;
        }
        if toks.get(j).map(|t| &t.tok) != Some(&Tok::Semi) {
            return Err(err(toks[start_tok].pos, "E_SYNTAX", "unterminated import"));
        }
        let imports=if let Some(tree)=builtin_tree(&toks,start_tok,j)? {tree}
            else {parse_builtin_clause(&toks[start_tok..j])?.into_iter().collect()};
        for mut imp in imports {
            imp.start = byte_offset(source, imp.pos);
            imp.end = byte_offset(source, toks[j].pos) + 1;
            out.push(imp);
            if out.len() > crate::import_v2::MAX_ITEMS {
                return Err(err(toks[start_tok].pos, "E_SOURCE_LIMIT", "too many builtin import declarations"));
            }
        }
        i = j + 1;
    }
    if !out.is_empty() {
        // Reject late/duplicate file headers before erasing any imports. The
        // normalizer will still validate the actual header and logical path.
        for (i, window) in toks.windows(2).enumerate() {
            if i != 0 && ident(window.first()) == Some("use")
                && (ident(window.get(1)) == Some("namespace")
                    || (ident(window.get(1)) == Some("default")
                        && ident(toks.get(i + 2)) == Some("namespace"))) {
                let code = if ident(toks.first()) == Some("use") { "E_DUPLICATE" } else { "E_SYNTAX" };
                return Err(err(window[0].pos, code, "namespace header must precede imports and occur only once"));
            }
        }
    }
    Ok(out)
}

fn blank(source: &str, spans: &[(usize, usize)]) -> String {
    let mut bytes = source.as_bytes().to_vec();
    for &(start, end) in spans {
        for b in &mut bytes[start..end] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    String::from_utf8(bytes).expect("blanking ASCII-delimited spans preserves UTF-8")
}

/// A library file as it is appended to the program.
struct Linked {
    source: &'static str,
    module: String,
    text: String,
}

fn visit(
    importer: Option<Layer>,
    imp: &mut LibImport,
    os: TargetOs,
    stack: &mut Vec<&'static str>,
    done: &mut Vec<Linked>,
) -> R<()> {
    let unknown = |layer| err(imp.pos, "E_IMPORT", format!(
        "unknown compiler-owned {layer} module '{}'", imp.selector));
    let (layer, unit_name) = normalize(&imp.selector)
        .ok_or_else(|| unknown(reserved_layer_name(&imp.selector)))?;
    let unit = find(layer, &unit_name, os).ok_or_else(|| unknown(layer.name()))?;
    if let Some(from) = importer {
        if layer > from {
            return Err(err(imp.pos, "E_IMPORT", format!(
                "compiler-owned {} modules may not depend on {}/*", from.name(), layer.name())));
        }
    }
    if imp.binding != unit.name {
        return Err(err(imp.pos, "E_IMPORT", format!(
            "module binding '{}' must match library unit '{}'", imp.binding, unit.name)));
    }
    if let Some(linked) = done.iter().find(|linked| std::ptr::eq(linked.source, unit.source)) {
        imp.binding.clone_from(&linked.module);
        return Ok(());
    }
    if stack.iter().any(|source| std::ptr::eq(*source, unit.source)) {
        return Err(err(imp.pos, "E_IMPORT", "library import cycle"));
    }
    if done.len() >= MAX_UNITS {
        return Err(err(imp.pos, "E_SOURCE_LIMIT", "too many library units"));
    }
    stack.push(unit.source);
    let mut deps = library_imports(unit.source)?;
    for dep in &mut deps {
        visit(Some(layer), dep, os, stack, done)?;
    }
    stack.pop();
    let spans: Vec<_> = deps.iter().map(|d| (d.start, d.end)).collect();
    let mut text = blank(unit.source, &spans);
    if deps.iter().any(LibImport::is_renamed) {
        text = rewrite_v2(&text, &deps, &[], false)?;
    }
    // Two files of one name, such as std/reactive and core/reactive, are two modules.
    let mut module = unit.name.to_string();
    if done.iter().any(|linked| linked.module == module) {
        if declared_module(unit.source).is_some() {
            return Err(err(imp.pos, "E_UNSUPPORTED", format!(
                "this compiler cannot link two library modules named '{module}' yet")));
        }
        module = format!("{}_{}", layer.name().trim_start_matches("atto."), unit_name.replace('/', "_"));
        if done.iter().any(|linked| linked.module == module) {
            return Err(err(imp.pos, "E_DUPLICATE", format!("two library modules are named '{module}'")));
        }
    }
    if declared_module(unit.source).is_none() {
        text = format!("define module {module} as\n{text}\nend\n");
    }
    imp.binding.clone_from(&module);
    done.push(Linked { source: unit.source, module, text });
    Ok(())
}

fn reserved_layer_name(selector: &str) -> &'static str {
    if selector.starts_with("alloc") || selector.starts_with("atto.alloc") {
        "atto.alloc"
    } else if selector.starts_with("atto.actor") {
        "atto.actor"
    } else if selector.starts_with("std") || selector.starts_with("atto.std") || selector.starts_with("ores.std") {
        "atto.std"
    } else {
        "atto.core"
    }
}

/// Bounded source rewrite for direct calls only. All user spellings map
/// to the same existing checked module identity. Never expose the generated
/// natural module name when only a qualified or explicit alias was requested.
/// Reject shadowing, runtime namespace values, and mixed linker domains until
/// the full lexical export graph can represent them.
// Parse a complete contextual define alias declaration with no I/O.
pub(crate) fn parse_alias_declaration(tokens: &[Token], i: usize) -> R<(String, String, Pos, usize)> {
    let pos = tokens[i].pos;
    let start = i + 2;
    let mut end = start;
    while tokens.get(end).is_some_and(|t| !matches!(t.tok, Tok::Semi | Tok::Eof)) { end += 1; }
    if tokens.get(end).is_none_or(|t| t.tok != Tok::Semi) {
        return Err(err(pos, "E_SYNTAX", "unterminated namespace alias"));
    }
    // Normalize both spellings into (new name, existing reference):
    // NAME = PATH, or PATH as NAME. Exactly one separator is allowed.
    let body = &tokens[start..end];
    let mut separators = body.iter().enumerate().filter(|(_, t)|
        t.tok == Tok::Assign || ident(Some(t)) == Some("as"));
    let (at, separator) = separators.next().ok_or_else(||
        err(pos, "E_SYNTAX", "expected define alias NAME = PATH or PATH as NAME"))?;
    if separators.next().is_some() {
        return Err(err(pos, "E_SYNTAX", "namespace alias requires exactly one separator"));
    }
    let (left, right) = (&body[..at], &body[at + 1..]);
    let (name_tokens, reference_tokens) = if separator.tok == Tok::Assign {
        (left, right)
    } else { (right, left) };
    if name_tokens.len() != 1 {
        return Err(err(pos, "E_SYNTAX", "namespace alias name must be a single identifier"));
    }
    let name = binding_path(name_tokens, pos)?;
    let reference = binding_path(reference_tokens, pos)?;
    Ok((name, reference, pos, end + 1))
}

// Check the entire leading alias inventory on original input, before any
// builtin expansion or caller-supplied source loader can run. Unsupported
// alias-bearing external source graphs remain fail-closed.
fn alias_header_preflight(source: &str) -> R<Option<Pos>> {
    if !source.contains("alias") { return Ok(None); }
    if source.len() > crate::SOURCE_CAP {
        return Err(err(Pos::default(), "E_SOURCE_LIMIT", "source exceeds byte limit"));
    }
    let tokens = lexer::lex(source)?;
    let mut i = 0;
    if ident(tokens.first()) == Some("use") {
        while tokens.get(i).is_some_and(|t| !matches!(t.tok, Tok::Semi | Tok::Eof)) { i += 1; }
        if tokens.get(i).is_some_and(|t| t.tok == Tok::Semi) { i += 1; }
    }
    while ident(tokens.get(i)) == Some("import") {
        while tokens.get(i).is_some_and(|t| !matches!(t.tok, Tok::Semi | Tok::Eof)) { i += 1; }
        if tokens.get(i).is_some_and(|t| t.tok == Tok::Semi) { i += 1; }
        else { break; }
    }
    let mut first = None;
    let mut decls = Vec::new();
    while ident(tokens.get(i)) == Some("define") && ident(tokens.get(i + 1)) == Some("alias") {
        let (name, reference, pos, next) = parse_alias_declaration(&tokens, i)?;
        first.get_or_insert(pos);
        if decls.len() >= crate::import_v2::MAX_ITEMS {
            return Err(err(pos, "E_SOURCE_LIMIT", "too many namespace aliases"));
        }
        decls.push((name, reference));
        i = next;
    }
    // Explicitly reject out-of-lane alias declarations rather than let an
    // earlier valid import reach a loader before discovering late syntax.
    if tokens[i..].windows(2).any(|w| ident(w.first()) == Some("define")
        && ident(w.get(1)) == Some("alias")) {
        return Err(err(tokens[i].pos, "E_UNSUPPORTED", "namespace aliases must precede other declarations in this backend"));
    }
    let refs: Vec<_> = decls.iter().map(|(n,r)| (n.as_str(),r.as_str())).collect();
    crate::static_import_graph::precheck_alias_declarations(&refs)?;
    Ok(first)
}

fn rewrite_v2(
    source: &str, imports: &[LibImport], units: &[Linked], project_entry: bool,
) -> R<String> {
    let mut aliases = BTreeMap::<Vec<String>, (String,Option<String>)>::new();
    let mut protected = BTreeSet::<String>::new();
    for unit in units { protected.insert(unit.module.clone()); }
    for imp in imports {
        for alias in &imp.aliases {
            let parts: Vec<_> = alias.split('.').map(str::to_string).collect();
            protected.insert(parts[0].clone());
            if aliases.keys().any(|prior| prior.starts_with(&parts) || parts.starts_with(prior)) {
                return Err(err(imp.pos, "E_DUPLICATE", "duplicate or overlapping builtin binding"));
            }
            aliases.insert(parts, (imp.binding.clone(),imp.member.clone()));
        }
    }
    let tokens = lexer::lex(source)?;
    // Map line/column to byte offsets once, including Unicode source.
    let mut offsets = BTreeMap::new();
    let (mut line, mut col) = (1u32, 1u32);
    for (offset, ch) in source.char_indices() {
        offsets.insert((line, col), offset);
        if ch == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    let mut i = 0usize;
    if ident(tokens.first()) == Some("use") {
        while i < tokens.len() && !matches!(tokens[i].tok, Tok::Semi | Tok::Eof) { i += 1; }
        if tokens.get(i).is_some_and(|t| t.tok == Tok::Semi) { i += 1; }
    }
    if project_entry {
        // Builtin clauses have already been blanked. Keep the remaining
        // leading import declarations for the manifest linker's path and
        // visibility checks. Never allow one to rebind a builtin alias.
        while ident(tokens.get(i)) == Some("import") {
            i += 1;
            while !matches!(tokens.get(i).map(|t| &t.tok), Some(Tok::Semi | Tok::Eof) | None) {
                if ident(tokens.get(i)).is_some_and(|name| protected.contains(name)) {
                    return Err(err(tokens[i].pos, "E_DUPLICATE", "project import conflicts with a builtin binding"));
                }
                i += 1;
            }
            if tokens.get(i).is_none_or(|t| t.tok != Tok::Semi) {
                return Err(err(tokens[i-1].pos, "E_SYNTAX", "unterminated project import"));
            }
            i += 1;
        }
    }
    let mut edits = Vec::new();
    // This bounded lane admits only leading file-scope namespace aliases,
    // after imports and an optional validated namespace header. Ordinary
    // typed constants and other declarations stay in the production parser.
    // Resolve all aliases before erasing any of their declarations.
    let mut constants = Vec::<(String, String, Pos)>::new();
    while ident(tokens.get(i)) == Some("define")
        && ident(tokens.get(i + 1)) == Some("alias")
    {
        let (name, reference, pos, next) = parse_alias_declaration(&tokens, i)?;
        let end = next - 1;
        if constants.len() >= crate::import_v2::MAX_ITEMS {
            return Err(err(pos, "E_SOURCE_LIMIT", "too many namespace aliases"));
        }
        // Conservative subset: do not shadow existing imported aliases or
        // hidden natural module names until full lexical binding is wired.
        if protected.contains(&name) || constants.iter().any(|(prior, _, _)| prior == &name) {
            return Err(err(pos, "E_DUPLICATE", "namespace alias collides with builtin binding"));
        }
        let start_byte = byte_offset(source, pos);
        let end_byte = byte_offset(source, tokens[end].pos) + 1;
        let span = source.get(start_byte..end_byte)
            .ok_or_else(|| err(pos, "E_INTERNAL", "invalid namespace alias source span"))?;
        let replacement: String = span.bytes().map(|b| if b == b'\n' { '\n' } else { ' ' }).collect();
        edits.push((start_byte, end_byte, replacement));
        constants.push((name, reference, pos));
        i = end + 1;
    }
    if !constants.is_empty() {
        use crate::static_import_graph::{Origin, Scope, Target, Tier};
        use crate::import_v2::Kind;
        let mut scope = Scope::new();
        for imp in imports {
            let (layer, name) = normalize(&imp.selector)
                .ok_or_else(|| err(imp.pos, "E_INTERNAL", "invalid admitted builtin identity"))?;
            let identity = format!("{}.{}", layer.name().trim_start_matches("atto."), name.replace('/', "."));
            let name = module_name(&name);
            for alias in &imp.aliases {
                scope.bind_verified(alias, Tier::Deliberate, Target {
                    origin: Origin::Builtin(identity.clone()),
                    declaration: imp.member.as_ref().map_or_else(||name.to_string(),|m|format!("{name}.{m}")),
                    kind: if imp.member.is_some(){Kind::Fnc}else{Kind::Namespace},
                })?;
            }
        }
        let declarations: Vec<_> = constants.iter().map(|(n,r,_)| (n.as_str(),r.as_str())).collect();
        scope.namespace_aliases(&declarations, &[])?;
        for (name, _, pos) in constants {
            let target = scope.resolve(&name)?.target;
            if !matches!(target.origin, Origin::Builtin(_)) {
                return Err(err(pos, "E_IMPORT_KIND", "namespace alias must resolve to admitted builtin"));
            }
            protected.insert(name.clone());
            aliases.insert(vec![name], (target.declaration,None));
        }
    }
    while i < tokens.len() {
        let token = &tokens[i];
        if ident(Some(token)) == Some("import") {
            return Err(err(token.pos, "E_UNSUPPORTED", "mixed builtin and external/late imports require full lexical linker"));
        }
        let Some(name) = ident(Some(token)) else { i += 1; continue; };
        if !protected.contains(name) { i += 1; continue; }
        if i > 0 && ident(tokens.get(i - 1)) == Some("fnc") {
            return Err(err(token.pos, "E_DUPLICATE", "local function collides with builtin binding"));
        }
        if i > 0 && tokens[i - 1].tok == Tok::Dot {
            return Err(err(token.pos, "E_UNSUPPORTED", "namespace binding cannot be a runtime object member"));
        }
        let mut matched = None;
        for (parts, (unit,member)) in &aliases {
            if parts[0] != name { continue; }
            let n = parts.len();
            if !parts.iter().enumerate().all(|(j,p)| ident(tokens.get(i + j*2)) == Some(p.as_str())
                && (j == 0 || tokens.get(i + j*2 - 1).is_some_and(|t| t.tok == Tok::Dot))) {continue;}
            if let Some(member)=member {
                if tokens.get(i+n*2-1).is_some_and(|t|t.tok==Tok::LParen) {
                    matched=Some((n,format!("{unit}.{member}"),true));break;
                }
            }else if tokens.get(i + n*2 - 1).is_some_and(|t| t.tok == Tok::Dot)
                && ident(tokens.get(i + n*2)).is_some()
                && tokens.get(i + n*2 + 1).is_some_and(|t| t.tok == Tok::LParen) {
                matched=Some((n,unit.clone(),false));break;
            }
        }
        let (n, unit, direct) = matched.ok_or_else(|| err(token.pos, "E_UNSUPPORTED",
            "unbound, shadowed or non-call builtin static reference"))?;
        let last = &tokens[i + (n-1)*2];
        let start = *offsets.get(&(token.pos.line, token.pos.col))
            .ok_or_else(|| err(token.pos, "E_INTERNAL", "missing import alias source offset"))?;
        let end = offsets.get(&(last.pos.line, last.pos.col)).copied()
            .and_then(|offset| offset.checked_add(ident(Some(last))?.len()))
            .filter(|end| *end <= source.len() && *end >= start && source.is_char_boundary(*end))
            .ok_or_else(|| err(last.pos, "E_INTERNAL", "invalid import alias source span"))?;
        // Preserve original line count and, when the alias span is long
        // enough, byte columns. The replacement is placed at the first
        // token; comments/whitespace in the span become whitespace.
        let mut replacement = unit.clone();
        let span = source.get(start..end).ok_or_else(|| err(token.pos, "E_INTERNAL", "invalid alias UTF-8 span"))?;
        let mut skipped = 0usize;
        for ch in span.chars() {
            if ch == '\n' { replacement.push('\n'); }
            else if skipped < unit.len() { skipped += ch.len_utf8(); }
            else { for _ in 0..ch.len_utf8() { replacement.push(' '); } }
        }
        edits.push((start, end, replacement));
        i += if direct {n*2-1}else{n*2+1};
    }
    let mut result = source.to_string();
    for (start, end, replacement) in edits.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    Ok(result)
}

/// Expand library imports. Sources without them are returned unchanged.
pub fn expand(source: &str) -> R<String> { expand_inner(source, false) }
pub(crate) fn expand_for_file_linker(source: &str) -> R<String> { expand_inner(source, true) }
fn expand_inner(source: &str, allow_local: bool) -> R<String> {
    let alias_pos = alias_header_preflight(source)?;
    if !source.contains("import") {
        if let Some(pos) = alias_pos {
            return Err(err(pos, "E_UNBOUND", "namespace alias requires an admitted namespace"));
        }
        return Ok(source.to_string());
    }
    crate::import_v2::preflight_with_local(source, allow_local)?;
    // Preserve only the closed scoped-resource guest profile for the v2
    // checker. Its exact named exports are checked there, not resolved as
    // ordinary compiler library units or external filesystem packages.
    // All other explicit package selectors retain their existing rejection.
    if !allow_local && alias_pos.is_none()
        && crate::is_scoped_span_guest(&lexer::lex(source)?)? {
        return Ok(source.to_string());
    }
    let mut imports = library_imports(source)?;
    if imports.is_empty() {
        if let Some(pos) = alias_pos {
            return Err(err(pos, "E_UNSUPPORTED", "namespace aliases require the authenticated external linker"));
        }
        return Ok(source.to_string());
    }
    let (expanded, _) = expand_builtins(source, &mut imports, alias_pos.is_some(), false)?;
    Ok(expanded)
}

/// Expand compiler-owned imports in the entry of an editable package.
/// Callers must close the returned namespaces to the other source files.
pub(crate) fn expand_project_entry(source: &str) -> R<(String, BTreeSet<String>)> {
    let alias_pos = alias_header_preflight(source)?;
    let mut imports = library_imports(source)?;
    if imports.is_empty() {
        return Ok((source.to_owned(), BTreeSet::new()));
    }
    expand_builtins(source, &mut imports, alias_pos.is_some(), true)
}

fn expand_builtins(
    source: &str, imports: &mut [LibImport], aliases: bool, project_entry: bool,
) -> R<(String, BTreeSet<String>)> {
    let os = target_os();
    let mut done = Vec::new();
    let mut seen = BTreeSet::new();
    for imp in imports.iter_mut() {
        if seen.len().saturating_add(imp.aliases.len()) > crate::import_v2::MAX_ITEMS {
            return Err(err(imp.pos, "E_SOURCE_LIMIT", "too many builtin import bindings"));
        }
        for alias in &imp.aliases {
            if !seen.insert(alias.clone()) {
                return Err(err(imp.pos, "E_DUPLICATE", format!("duplicate imported module binding '{alias}'")));
            }
        }
        visit(None, imp, os, &mut Vec::new(), &mut done)?;
    }
    let spans: Vec<_> = imports.iter().map(|i| (i.start, i.end)).collect();
    let mut out = blank(source, &spans);
    if project_entry || aliases || imports.iter().any(LibImport::is_renamed) {
        out = rewrite_v2(&out, imports, &done, project_entry)?;
    }
    let module_names = done.iter().map(|linked| linked.module.clone()).collect();
    for linked in &done {
        out.push('\n');
        out.push_str(&linked.text);
    }
    Ok((out, module_names))
}
