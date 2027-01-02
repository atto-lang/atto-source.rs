//! Bounded, in-memory multi-hop namespace/module linking for the browser guest.
//!
//! Deterministic static source linker. The host-side package resolver is separate.
//! The caller must provide source units and trusted canonical package identities;
//! no symlinks, network fetches or host capabilities are consulted. Reject
//! import cycles, conflicting local bindings and untrusted re-exports before Wasm.
use crate::borrow_export::{self, LinkedOrigins, SourceOrigin};
use crate::diag::{Diagnostic, Pos};
use crate::import_v2::Kind;
use crate::lexer::{self, Tok, Token};
use crate::{module_lower, package_graph, parser, visibility_lower};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type R<T> = Result<T, Diagnostic>;
const MAX_UNITS: usize = 64;
const MAX_IMPORTS: usize = 32;
const BUILTIN_ALLOC_PREFIX: &str = "__atto_builtin/alloc/";
pub(crate) const BUILTIN_ALIGNED_PATH: &str = "__atto_builtin/alloc/aligned.atto";
/// Prefix of every linked module identity; source cannot spell it.
pub(crate) const MODULE_ID: &str = "__atto_q_";
/// Stands for the type of a name that `import const` binds:
/// `define const AttoConstImport limit = Edge.max;`.
pub(crate) const CONSTANT_IMPORT: &str = "AttoConstImport";
const MANIFEST_BINDING_PREFIX: &str = "__atto_manifest_import_";

#[derive(Clone, Copy, Debug)]
pub struct LinkUnit<'a> {
    /// Normalized, project-relative POSIX path such as "src/main.atto".
    pub path: &'a str,
    /// Canonical package identity supplied by an already trusted resolver.
    pub package: &'a str,
    pub source: &'a str,
}

#[derive(Clone, Debug)]
pub(crate) struct Import {
    pub(crate) name: String,
    /// Local binding in the importing file (`as` alias, else `name`).
    pub(crate) local: String,
    pub(crate) path: String,
    pub(crate) pos: Pos,
    /// Explicit namespace import is never an ambient package or host lookup.
    pub(crate) namespace: bool,
    /// `import * as Local`: `name` is bound to the target's namespace leaf.
    pub(crate) star: bool,
}

#[derive(Clone)]
pub(crate) struct ExtensionImport {
    pub(crate) path: String, pub(crate) export: String, pub(crate) local: String, pub(crate) pos: Pos,
}

#[derive(Clone)]
pub(crate) struct Header {
    /// Declared namespace, or the folder-derived default when undeclared.
    pub(crate) namespace: Option<String>,
    /// True only for an explicit `use [default] namespace` header.
    pub(crate) explicit_namespace: bool,
    pub(crate) imports: Vec<Import>,
    /// Typed selections: (provider path, export, kind, pos).
    /// Checked against the provider's real declarations even when unused.
    pub(crate) selected: Vec<(String, String, Kind, Pos)>,
    /// `import extension` bindings. They never enter the binding table.
    pub(crate) extensions: Vec<ExtensionImport>,
    /// Names from the older `import fnc { a }` form: (provider path, name, pos).
    pub(crate) braced: Vec<(String, String, Pos)>,
    pub(crate) body: String,
}

fn err(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

fn word(t: &[Token], i: usize, val: &str) -> bool {
    matches!(t.get(i).map(|x| &x.tok), Some(Tok::Ident(s)) if s == val)
}
fn ident(t: &[Token], i: usize) -> R<String> {
    match t.get(i) {
        Some(Token {
            tok: Tok::Ident(s),
            pos: _,
        }) if s.len() <= 64
            && !s.is_empty()
            && s.is_ascii()
            && (s.as_bytes()[0].is_ascii_alphabetic() || s.starts_with('_'))
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') =>
        {
            Ok(s.clone())
        }
        Some(t) => Err(err(t.pos, "E_SYNTAX", "expected bounded ASCII namespace/module identifier")),
        None => Err(err(Pos::default(), "E_EOF", "expected identifier")),
    }
}

/// Token positions are Unicode scalar columns, not bytes. Calculate the
/// original byte offset explicitly; never byte-slice using a column directly.
pub(crate) fn byte_at(source: &str, pos: Pos) -> R<usize> {
    let (mut line, mut col) = (1u32, 1u32);
    for (offset, c) in source.char_indices() {
        if line == pos.line && col == pos.col {
            return Ok(offset);
        }
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    if line == pos.line && col == pos.col {
        return Ok(source.len());
    }
    Err(err(pos, "E_SYNTAX", "invalid source token boundary"))
}
fn erase(mut source: String, mut spans: Vec<(usize, usize)>) -> String {
    spans.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
    for (start, end) in spans {
        // Blank, not cut: an error in the rest keeps its line and column.
        let blank: String = source[start..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
        source.replace_range(start..end, &blank);
    }
    source
}
pub(crate) fn span(source: &str, toks: &[Token], start: usize, semi: usize) -> R<(usize, usize)> {
    if toks.get(semi).map(|t| &t.tok) != Some(&Tok::Semi) {
        return Err(err(toks[start].pos, "E_SYNTAX", "missing semicolon"));
    }
    Ok((byte_at(source, toks[start].pos)?, byte_at(source, toks[semi].pos)? + 1))
}

pub(crate) fn path_ok(path: &str) -> bool {
    path.len() <= 256
        && !path.is_empty()
        && path.is_ascii()
        && path.ends_with(".atto")
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}
fn package_ok(package: &str) -> bool {
    if package.starts_with('@') { return crate::package_resolver::scoped_identity_ok(package); }
    !package.is_empty()
        && package.len() <= 128
        && package.is_ascii()
        && package
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'@'))
}
/// Resolve an import path to a linked path. A dependency's files live below
/// their own root, so `+` and `../` never leave the package they are written in.
fn relative_path(from: &str, rel: &str, pos: Pos) -> R<String> {
    // Only `package_imports::lower` writes this prefix; it refuses it in sources.
    if let Some(linked) = package_graph::imported_path(rel) {
        if path_ok(linked) { return Ok(linked.to_owned()); }
        return Err(err(pos, "E_IMPORT_PATH", "invalid linked package path"));
    }
    let (package, file) = package_graph::split(from);
    let path = path_in_package(file, rel, pos)?;
    match package {
        Some(name) if !path.starts_with(BUILTIN_ALLOC_PREFIX) => {
            let linked = format!("{}{name}/{path}", package_graph::PREFIX);
            if path_ok(&linked) { Ok(linked) } else { Err(err(pos, "E_IMPORT_PATH", "the import path is too long")) }
        }
        _ => Ok(path),
    }
}
fn path_in_package(from: &str, rel: &str, pos: Pos) -> R<String> {
    // Only authenticated compiler-bundled alloc source can own this reserved
    // namespace. A local file named "atto.alloc" never grants import rights.
    if rel.starts_with("atto.alloc/") || rel.starts_with("alloc/") {
        return match rel {
            "atto.alloc/aligned" | "atto.alloc/aligned.atto"
            | "alloc/aligned" | "alloc/aligned.atto" => {
                Ok(BUILTIN_ALIGNED_PATH.to_string())
            }
            "atto.alloc/stats" | "atto.alloc/stats.atto"
            | "alloc/stats" | "alloc/stats.atto"
            | "atto.alloc/secure" | "atto.alloc/secure.atto"
            | "alloc/secure" | "alloc/secure.atto" => {
                Err(err(pos, "E_UNSUPPORTED",
                    "alloc/stats and alloc/secure require unimplemented owned-class and secure wipe lowering"))
            }
            _ => Err(err(pos, "E_IMPORT_PATH", "unknown compiler-owned alloc module")),
        };
    }
    let rel = &*crate::project_root_import::with_extension(rel);
    // `../` walks up from the importing file's folder; it may never leave
    // the supplied source root.
    if rel.starts_with("../") {
        let mut dir: Vec<&str> = from.rsplit_once('/').map(|(d, _)| d.split('/').collect()).unwrap_or_default();
        let mut rest = rel;
        while let Some(next) = rest.strip_prefix("../") {
            if dir.pop().is_none() {
                return Err(err(pos, "E_IMPORT_PATH", "import path escapes the source root"));
            }
            rest = next;
        }
        if !path_ok(rest) {
            return Err(err(pos, "E_IMPORT_PATH", "import path has noncanonical components or traversal"));
        }
        let resolved = if dir.is_empty() { rest.to_string() } else { format!("{}/{rest}", dir.join("/")) };
        if !path_ok(&resolved) || resolved.starts_with(BUILTIN_ALLOC_PREFIX) {
            return Err(err(pos, "E_IMPORT_PATH", "invalid or reserved canonical import destination"));
        }
        return Ok(resolved);
    }
    let (prefix, suffix) = if let Some(rest) = rel.strip_prefix("./") {
        ("relative", rest)
    } else if let Some(rest) = rel.strip_prefix('+') {
        ("root", rest)
    } else {
        return Err(err(
            pos,
            "E_IMPORT_PATH",
            "imports require './name.atto', '../dir/name.atto' or '+name.atto' canonical paths",
        ));
    };
    if !path_ok(suffix) {
        return Err(err(pos, "E_IMPORT_PATH", "import path has noncanonical components or traversal"));
    }
    let dir = from.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("");
    let resolved = if prefix == "root" || dir.is_empty() {
        suffix.to_string()
    } else {
        format!("{dir}/{suffix}")
    };
    if !path_ok(&resolved) || resolved.starts_with(BUILTIN_ALLOC_PREFIX) {
        return Err(err(pos, "E_IMPORT_PATH", "invalid or reserved canonical import destination"));
    }
    Ok(resolved)
}

/// Consume only a first-position namespace header and following import module
/// declarations. No import is executable merely because its name occurs in a
/// namespace. The path must resolve exactly among provided input units.
pub(crate) fn header(source: &str, file: &str) -> R<Header> {
    unit_memo::header(source, file, header_uncached).map_err(|d| d.in_file(file))
}

/// `AttoFnImport<n>` names the hidden edge of a function import. `header` writes
/// it into bodies that are read again, so only the supplied source is checked.
pub(crate) fn refuse_hidden_names(source: &str, constants: bool) -> R<()> {
    if !source.contains("AttoFnImport") && !source.contains(CONSTANT_IMPORT) { return Ok(()); }
    let hidden = |name: &str| constants && name == CONSTANT_IMPORT || name.strip_prefix("AttoFnImport")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|ch| ch.is_ascii_digit()));
    match lexer::lex(source)?.iter().find(|t| matches!(&t.tok, Tok::Ident(s) if hidden(s))) {
        Some(token) => Err(err(token.pos, "E_RESERVED", "compiler-owned import binding in source")),
        None => Ok(()),
    }
}
fn header_uncached(source: &str, file: &str) -> R<Header> {
    // Normalize explicit/dotted and folder-derived namespace spellings using
    // the same production grammar as the single-file compiler.
    let raw = lexer::lex(source)?;
    crate::std_buffer_gate::preflight(&raw)?;
    let t = crate::namespace::normalize(&raw, Some(std::path::Path::new(package_graph::split(file).1)))?;
    let mut i = 0;
    let mut namespace = None;
    let mut imports = Vec::new();
    let mut spans = Vec::new();
    // `normalize` drops a header that names no namespace.
    if crate::namespace::is_scope_header(&raw) { spans.push(span(source, &raw, 0, 3)?); }
    if word(&t, i, "use") {
        if !word(&t, i + 1, "namespace") {
            return Err(err(t[i].pos, "E_SYNTAX", "expected namespace header before imports"));
        }
        let mut at = i + 2;
        let mut parts = vec![ident(&t, at)?];
        at += 1;
        while t.get(at).map(|x| &x.tok) == Some(&Tok::Dot) {
            parts.push(ident(&t, at + 1)?);
            at += 2;
            if parts.len() > 32 {
                return Err(err(t[i].pos, "E_NAMESPACE_DEPTH", "namespace has more than 32 components"));
            }
        }
        if t.get(at).map(|x| &x.tok) != Some(&Tok::Semi) {
            return Err(err(t[i].pos, "E_SYNTAX", "namespace must end with a semicolon"));
        }
        namespace = Some(parts.join("."));
        // For a default namespace, the normalized token sequence is longer
        // or shorter than the original header. Erase the span using *raw*
        // token offsets, not synthetic token positions.
        let raw_semi = raw.iter().position(|token| token.tok == Tok::Semi)
            .ok_or_else(|| err(t[i].pos, "E_SYNTAX", "missing namespace semicolon"))?;
        spans.push(span(source, &raw, 0, raw_semi)?);
        i = at + 1;
    }
    let mut braced_names: Vec<(String, String, Pos)> = Vec::new();
    let mut fnc_bindings: Vec<(Vec<String>, String)> = Vec::new();
    // Typed v2 selections (atto-spec static-imports-v2 §2/§2.1) that bind a
    // member of a file's namespace view: (path, kind, export, local, pos).
    let mut member_bindings: Vec<(String, Kind, String, String, Pos)> = Vec::new();
    while word(&t, i, "import") {
        let pos = t[i].pos;
        // Spec v2 typed, homogeneous-list, aliased and mixed forms, e.g.
        //   import fnc double as d, one from './math.atto';
        //   import class Point as P from './point.atto';
        //   import namespace math, fnc one from './math.atto';
        //   import (module Lib as L) from './lib.atto';
        // and the namespace shorthand `import math [as m] from './math.atto';`.
        // All lower onto the same checked module/namespace edges below.
        let braced_fnc = word(&t, i + 1, "fnc") && t.get(i + 2).map(|x| &x.tok) == Some(&Tok::LBrace);
        let delimited = matches!(t.get(i + 1).map(|x| &x.tok), Some(Tok::LParen | Tok::LBracket));
        // Plain single `module`/`namespace` imports keep the established
        // branch below (it also owns '+' project-root paths); only typed
        // fnc/class selections and genuinely mixed lists use the v2 parser.
        let kind_led = (["fnc", "class", "struct", "type", "enum", "const", "trait", "interface", "actor"].iter().any(|k| word(&t, i + 1, k))
                && !matches!(t.get(i + 2).map(|x| &x.tok), Some(Tok::Ident(s)) if s == "from" || s == "as"))
            || (["module", "namespace"].iter().any(|k| word(&t, i + 1, k))
                && crate::import_v2::is_mixed(&t, i + 1))
            || crate::import_v2::extension_kind(&t, i + 1);
        let shorthand = matches!(t.get(i + 1).map(|x| &x.tok), Some(Tok::Ident(s))
                if !matches!(s.as_str(), "fnc" | "class" | "module" | "namespace" | "pkg" | "const"
                    | "actor" | "enum" | "struct" | "type" | "trait" | "interface"))
            && (word(&t, i + 2, "from") || (word(&t, i + 2, "as") && word(&t, i + 4, "from")));
        if !braced_fnc && (delimited || kind_led || shorthand) {
            use crate::import_v2::Source;
            let (parsed, end) = if shorthand {
                let mut sel = vec![ident(&t, i + 1)?];
                let alias = word(&t, i + 2, "as");
                if alias { sel.push(ident(&t, i + 3)?); }
                let from_at = if alias { i + 4 } else { i + 2 };
                let Some(Tok::Str(s)) = t.get(from_at + 1).map(|x| &x.tok) else {
                    return Err(err(pos, "E_SYNTAX", "namespace shorthand import requires a quoted relative path"));
                };
                if t.get(from_at + 2).map(|x| &x.tok) != Some(&Tok::Semi) {
                    return Err(err(pos, "E_SYNTAX", "import must end with a semicolon"));
                }
                let binding = sel.last().cloned().unwrap_or_default();
                (crate::import_v2::MixedImport {
                    selectors: vec![crate::import_v2::Selection {
                        kind: Kind::Namespace, path: sel[0].clone(), binding, explicit_alias: alias }],
                    source: Source::Local(s.clone()),
                }, from_at + 3)
            } else {
                crate::import_v2::parse_linked(&t, i + 1)?
            };
            let Source::Local(requested) = &parsed.source else {
                return Err(err(pos, "E_UNSUPPORTED",
                    "this project linker resolves only quoted relative './' or '../' source files"));
            };
            let path = relative_path(file, requested, pos)?;
            for sel in &parsed.selectors {
                if sel.path.contains('.') || sel.binding.contains('.') {
                    return Err(err(pos, "E_UNSUPPORTED", "dotted import selectors and aliases are not linked yet"));
                }
                match sel.kind {
                    Kind::Namespace | Kind::Module => {
                        if imports.len() >= MAX_IMPORTS {
                            return Err(err(pos, "E_SOURCE_LIMIT", "too many module imports"));
                        }
                        if imports.iter().any(|x: &Import| x.local == sel.binding || x.path == path) {
                            return Err(err(pos, "E_DUPLICATE", "duplicate imported module alias or path"));
                        }
                        imports.push(Import { name: sel.path.clone(), local: sel.binding.clone(), path: path.clone(),
                            pos, namespace: sel.kind == Kind::Namespace, star: false });
                    }
                    Kind::Fnc | Kind::Class | Kind::Type | Kind::Enum | Kind::Const | Kind::Trait | Kind::Interface | Kind::Actor | Kind::Extension => member_bindings.push(
                        (path.clone(), sel.kind, sel.path.clone(), sel.binding.clone(), pos)),
                    _ => return Err(err(pos, "E_UNSUPPORTED",
                        "only namespace, module, fnc, class, type, enum, const, trait, interface, actor and extension selections are linked in projects")),
                }
            }
            spans.push(span(source, &t, i, end - 1)?);
            i = end;
            continue;
        }
        // `import fnc a, b from "./file.atto";` (braces optional): a hidden
        // namespace import; bare calls a(...) are rewritten to Hidden.a(...).
        if word(&t, i + 1, "fnc") {
            let mut j = i + 2;
            let braced = t.get(j).map(|x| &x.tok) == Some(&Tok::LBrace);
            if braced {
                j += 1;
            }
            let mut fnames = Vec::new();
            loop {
                fnames.push(ident(&t, j)?);
                j += 1;
                if t.get(j).map(|x| &x.tok) == Some(&Tok::Comma) {
                    j += 1;
                    continue;
                }
                break;
            }
            if braced {
                if t.get(j).map(|x| &x.tok) != Some(&Tok::RBrace) {
                    return Err(err(pos, "E_SYNTAX", "expected '}' after imported function names"));
                }
                j += 1;
            }
            if !word(&t, j, "from") {
                return Err(err(pos, "E_SYNTAX", "expected 'from' in function import"));
            }
            let path = match t.get(j + 1).map(|x| &x.tok) {
                Some(Tok::Str(s)) => relative_path(file, s, pos)?,
                _ => return Err(err(pos, "E_SYNTAX", "function import requires quoted relative path")),
            };
            if t.get(j + 2).map(|x| &x.tok) != Some(&Tok::Semi) {
                return Err(err(pos, "E_SYNTAX", "function import must end with a semicolon"));
            }
            if imports.iter().any(|x: &Import| x.path == path) {
                return Err(err(pos, "E_DUPLICATE", "duplicate imported module alias or path"));
            }
            braced_names.extend(fnames.iter().map(|name| (path.clone(), name.clone(), pos)));
            let local = format!("AttoFnImport{}", imports.len());
            imports.push(Import { name: String::new(), local: local.clone(), path, pos,
                namespace: true, star: true });
            fnc_bindings.push((fnames, local));
            spans.push(span(source, &t, i, j + 2)?);
            i = j + 3;
            continue;
        }
        // Accepted forms (file paths use '/', namespace names use '.'):
        //   import module Name [as Alias] from "./file.atto";
        //   import namespace Name from "./file.atto";
        //   import * as Name from "./file.atto";   (same as import namespace)
        let star = t.get(i + 1).map(|x| &x.tok) == Some(&Tok::Star) && word(&t, i + 2, "as");
        let namespace_import = star || word(&t, i + 1, "namespace");
        if !(namespace_import || word(&t, i + 1, "module")) {
            return Err(err(pos, "E_SYNTAX",
                "expected 'import module Name [as Alias] from \"./file.atto\";', \
                 'import namespace Name from ...' or 'import * as Name from ...'"));
        }
        let name_at = if star { i + 3 } else { i + 2 };
        // Only a module may have a dotted name. An alias is one identifier.
        // A package import may bind a dotted name, as in `net.tools.run()`.
        let from_package = |at: usize| matches!(t.get(at + 1).map(|x| &x.tok),
            Some(Tok::Str(s)) if package_graph::imported_path(s).is_some());
        let (name, mut from_at) = if namespace_import {
            ident(&t, name_at)?;
            let (dotted, next) = crate::module_names::header_name(&t, name_at)?;
            if from_package(next) { (dotted, next) } else { (ident(&t, name_at)?, name_at + 1) }
        } else {
            ident(&t, name_at)?;
            crate::module_names::header_name(&t, name_at)?
        };
        let mut local = name.clone();
        if !star && word(&t, from_at, "as") {
            local = ident(&t, from_at + 1)?;
            let (dotted, next) = crate::module_names::header_name(&t, from_at + 1)?;
            if from_package(next) { local = dotted; from_at = next; } else { from_at += 2; }
        }
        if !word(&t, from_at, "from") {
            return Err(err(pos, "E_SYNTAX", "expected 'from' in module import"));
        }
        let path = match t.get(from_at + 1).map(|x| &x.tok) {
            Some(Tok::Str(s)) => relative_path(file, s, pos)?,
            _ => return Err(err(pos, "E_SYNTAX", "module import requires quoted relative path")),
        };
        if t.get(from_at + 2).map(|x| &x.tok) != Some(&Tok::Semi) {
            return Err(err(pos, "E_SYNTAX", "module import must end with a semicolon"));
        }
        if imports.len() >= MAX_IMPORTS {
            return Err(err(pos, "E_SOURCE_LIMIT", "too many module imports"));
        }
        if imports.iter().any(|x: &Import| x.local == local || x.path == path) {
            return Err(err(pos, "E_DUPLICATE", "duplicate imported module alias or path"));
        }
        imports.push(Import { name, local, path, pos, namespace: namespace_import, star });
        spans.push(span(source, &t, i, from_at + 2)?);
        i = from_at + 3;
    }
    // Both forms are declarations, not expressions. A second header or
    // import (including an attempted nested one) must never be silently lost.
    for token in &t[i..] {
        if let Tok::Ident(s) = &token.tok {
            if s == "import" || s == "namespace" {
                return Err(err(
                    token.pos,
                    "E_SYNTAX",
                    "namespace headers and module imports must precede all declarations",
                ));
            }
        }
    }
    // Bind typed fnc/class selections to exactly one checked namespace edge
    // per source file: reuse an explicit namespace import of the same path,
    // otherwise add one hidden edge. A module-owning file is not a namespace
    // view; selecting its members by kind fails closed in imported_module.
    let mut local_bindings = BTreeSet::new();
    for import in &imports {
        if !local_bindings.insert(import.local.as_str()) {
            return Err(err(import.pos, "E_DUPLICATE", "duplicate imported module alias"));
        }
    }
    let mut members: Vec<MemberBinding> = Vec::new();
    let mut selected = Vec::new();
    let mut extensions = Vec::new();
    // `import const` becomes a declaration where the import stood, so that
    // locals can hide the name as they hide any other constant.
    let mut constants: Vec<(Pos, String, String)> = Vec::new();
    for (path, kind, export, local, pos) in member_bindings {
        selected.push((path.clone(), export.clone(), kind, pos));
        let edge = match imports.iter().find(|x| x.path == path) {
            Some(existing) if existing.namespace => existing.local.clone(),
            Some(_) => return Err(err(pos, "E_UNSUPPORTED",
                "fnc, class, type, enum, const, trait, interface, actor and extension selections cannot be combined with a module import of the same file")),
            None => {
                if imports.len() >= MAX_IMPORTS {
                    return Err(err(pos, "E_SOURCE_LIMIT", "too many module imports"));
                }
                let hidden = format!("AttoFnImport{}", imports.len());
                imports.push(Import { name: String::new(), local: hidden.clone(), path: path.clone(), pos,
                    namespace: true, star: true });
                hidden
            }
        };
        if kind == Kind::Extension {
            extensions.push(ExtensionImport { path, export, local, pos });
            continue;
        }
        if members.iter().any(|m| m.local == local) || constants.iter().any(|(_, _, name)| *name == local)
            || imports.iter().any(|x| x.local == local)
            || fnc_bindings.iter().any(|(names, _)| names.contains(&local)) {
            return Err(err(pos, "E_DUPLICATE", format!("duplicate import binding '{local}'")));
        }
        if kind == Kind::Const { constants.push((pos, format!("define const {CONSTANT_IMPORT} {local} = {edge}.{export};"), local)); continue; }
        members.push(MemberBinding { local, export, edge, kind });
    }
    let explicit_namespace = namespace.is_some();
    let mut body = erase(source.to_string(), spans);
    if !fnc_bindings.is_empty() {
        body = qualify_function_imports(&body, &fnc_bindings)?;
    }
    if !members.is_empty() {
        body = qualify_member_imports(&body, &members)?;
    }
    if !constants.is_empty() {
        // Rewritten names stand after the imports, which are blank by now.
        for (pos, text, _) in constants.iter().rev() { body.insert_str(byte_at(source, *pos)?, text); }
    }
    Ok(Header {
        namespace: namespace.or_else(|| default_namespace(file)),
        explicit_namespace,
        imports,
        selected,
        extensions,
        braced: braced_names,
        body,
    })
}

/// Top-level declarations of a namespace-file body: name -> (kind, public).
/// Class bodies are skipped so their members never look like file exports.
fn top_level_declarations(body: &str) -> R<BTreeMap<String, (Kind, bool)>> {
    let mut tokens = lexer::lex(body)?;
    crate::extension_methods::lower(&mut tokens)?;
    crate::module_names::define_actors(&mut tokens);
    declarations(&tokens)
}

fn declarations(t: &[Token]) -> R<BTreeMap<String, (Kind, bool)>> {
    let mut out = BTreeMap::new();
    let (mut i, mut depth) = (0usize, 0usize);
    while i < t.len() {
        match t[i].tok {
            Tok::LBrace => { depth += 1; i += 1; continue; }
            Tok::RBrace => { depth = depth.saturating_sub(1); i += 1; continue; }
            _ => {}
        }
        if depth == 0 {
            let public = word(t, i, "pub");
            let at = if public { i + 1 } else { i };
            let nominal = |at| if word(t, at, "class") { Some((at + 1, Kind::Class)) }
                else if word(t, at, "struct") { Some((at + 1, Kind::Type)) }
                else if word(t, at, "enum") { Some((at + 1, Kind::Enum)) }
                else if word(t, at, "trait") { Some((at + 1, Kind::Trait)) }
                else if word(t, at, "interface") { Some((at + 1, Kind::Interface)) }
                else if word(t, at, "actor") { Some((at + 1, Kind::Actor)) }
                else if word(t, at, "serial") && word(t, at + 1, "actor") { Some((at + 2, Kind::Actor)) } else { None };
            let class_at = if !word(t, at, "define") { None }
                else if !public && word(t, at + 1, "pub") { nominal(at + 2) }
                else { nominal(at + 1) };
            if let Some((name_at, kind)) = class_at {
                let public = public || word(t, at + 1, "pub");
                if let Some(Tok::Ident(name)) = t.get(name_at).map(|x| &x.tok) {
                    out.insert(name.clone(), (kind, public));
                }
                if let Some((end, _)) = (kind == Kind::Enum).then(|| crate::enum_scope::own_names(t, name_at)).flatten() {
                    i = end;
                    continue;
                }
                // Skip to the type's own `end` at brace depth zero.
                let (mut j, mut d) = (name_at + 1, 0usize);
                while j < t.len() {
                    match t[j].tok { Tok::LBrace => d += 1, Tok::RBrace => d = d.saturating_sub(1), _ => {} }
                    if d == 0 && word(t, j, "end") { break; }
                    j += 1;
                }
                i = j + 1;
                continue;
            }
            let const_at = if !word(t, at, "define") { None } else if word(t, at + 1, "const") { Some(at + 1) }
                else if !public && word(t, at + 1, "pub") && word(t, at + 2, "const") { Some(at + 2) } else { None };
            if let Some(const_at) = const_at {
                // `const T name = value;` or `const T name as value;`
                let ends = |j: usize| matches!(t[j].tok, Tok::Assign | Tok::Semi) || word(t, j, "as");
                let Some(after) = (const_at..t.len()).find(|&j| ends(j)) else { break };
                if let Tok::Ident(name) = &t[after - 1].tok { out.insert(name.clone(), (Kind::Const, public || const_at == at + 2)); }
                i = after;
                continue;
            }
            if word(t, at, "fnc") {
                if let Some(Tok::Ident(name)) = t.get(at + 1).map(|x| &x.tok) {
                    let (name, kind) = match crate::extension_methods::method_name(name) {
                        Some(method) => (method, Kind::Extension),
                        None => (name.as_str(), Kind::Fnc),
                    };
                    out.insert(name.to_owned(), (kind, public));
                }
                i = at + 2; // never re-read `fnc` as a second, non-public head
                continue;
            }
        }
        i += 1;
    }
    Ok(out)
}

/// Check every typed fnc/class selection of one file against its provider's
/// actual declarations: missing, wrong kind and private selections fail even
/// when the binding is never used.
fn check_selections(hdr: &Header, files: &BTreeMap<&str, &LinkUnit<'_>>) -> R<()> {
    for (path, name, pos) in &hdr.braced {
        let Some(dep) = files.get(path.as_str()).filter(|dep| dep.source.contains("extension")) else { continue };
        if matches!(top_level_declarations(&header(dep.source, path)?.body)?.get(name), Some((Kind::Extension, _))) {
            return Err(err(*pos, "E_IMPORT_KIND", format!("'{name}' in '{path}' is not a function")));
        }
    }
    for (path, export, wanted, pos) in &hdr.selected {
        let dep = files.get(path.as_str())
            .ok_or_else(|| err(*pos, "E_UNBOUND", format!("missing imported source '{path}'")))?;
        let decls = top_level_declarations(&header(dep.source, path)?.body)?;
        let what = match wanted { Kind::Class => "class", Kind::Type => "struct", Kind::Enum => "enum", Kind::Const => "constant",
            Kind::Trait => "trait", Kind::Interface => "interface", Kind::Actor => "actor", Kind::Extension => "extension method", _ => "function" };
        match decls.get(export) {
            None => return Err(err(*pos, "E_UNBOUND", format!("'{path}' declares no {what} '{export}'"))),
            Some((kind, _)) if kind != wanted => return Err(err(*pos, "E_IMPORT_KIND",
                format!("'{export}' in '{path}' is not {} {what}", if matches!(wanted, Kind::Enum | Kind::Interface | Kind::Actor | Kind::Extension) { "an" } else { "a" }))),
            Some((_, false)) => return Err(err(*pos, "E_PRIVATE",
                format!("{what} '{export}' in '{path}' is not public"))),
            Some(_) => {}
        }
    }
    Ok(())
}

/// One typed selection of a function or type, bound through a namespace edge.
struct MemberBinding {
    local: String,
    export: String,
    edge: String,
    kind: Kind,
}

/// Whether the name at `i` stands in the `extends` or `implements` list of a
/// class, as all three do in `class A extends B implements C, D as`.
fn in_parent_list(t: &[Token], mut i: usize) -> bool {
    while i >= 2 && matches!(t[i - 1].tok, Tok::Comma | Tok::Dot) && matches!(t[i - 2].tok, Tok::Ident(_)) { i -= 2; }
    i > 0 && (word(t, i - 1, "extends") || word(t, i - 1, "implements"))
}

/// Rewrite uses of typed fnc/class selections to `Edge.export`, which the
/// ordinary module qualification then resolves and visibility-checks.
/// Functions: direct calls only. Classes: constructor (`new P(...)`) and type
/// positions. Structs: also literals (`P{x: 1}`). Enums: types and variants
/// (`P.Ready`). Traits and interfaces: what a class implements, and `Dyn<P>`.
/// Actors: `spawn P()` and `ActorRef<P>`.
/// A same-named local declaration, a non-call function use, or a
/// value-position class use fails closed instead of being guessed.
fn qualify_member_imports(body: &str, bindings: &[MemberBinding]) -> R<String> {
    let tokens = lexer::lex(body)?;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let enum_names = crate::enum_scope::all_own_names(&tokens);
    for (i, token) in tokens.iter().enumerate() {
        let Tok::Ident(name) = &token.tok else { continue };
        if enum_names.contains(&i) { continue; }
        let Some(b) = bindings.iter().find(|b| &b.local == name) else { continue };
        // Extension names have their own table.
        if i > 0 && tokens[i - 1].tok == Tok::Dot || crate::extension_methods::is_header_name(&tokens, i) { continue; }
        // `let P p = ...` uses P as a type; `let P = ...` / `let P: T` binds it.
        let binder = i > 0 && ["let", "val", "var"].iter().any(|w| word(&tokens, i - 1, w))
            && !matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_) | Tok::Lt));
        let declared = binder || (i > 0 && ["fnc", "class", "module"].iter()
            .any(|w| word(&tokens, i - 1, w)));
        if declared || i > 0 && ["struct", "enum", "trait", "interface", "actor"].iter().any(|w| word(&tokens, i - 1, w)) {
            return Err(err(token.pos, "E_DUPLICATE",
                format!("local declaration '{name}' conflicts with an imported binding")));
        }
        let next = tokens.get(i + 1).map(|t| &t.tok);
        if b.kind != Kind::Fnc {
            let contract = matches!(b.kind, Kind::Trait | Kind::Interface);
            let parent = in_parent_list(&tokens, i);
            let constructor = b.kind != Kind::Enum && !contract && i > 0
                && word(&tokens, i - 1, if b.kind == Kind::Actor { "spawn" } else { "new" });
            // Type position: `P p`, `P p =`, `: P`, `-> P`, `(P p,`, `<P>`.
            let typed_name = !contract && b.kind != Kind::Actor && matches!(next, Some(Tok::Ident(_)));
            let after_colon = i > 0 && matches!(tokens[i - 1].tok, Tok::Colon | Tok::Lt | Tok::Comma)
                && !matches!(next, Some(Tok::LParen | Tok::Dot));
            let literal = b.kind == Kind::Type && next == Some(&Tok::LBrace);
            // `P.Ready`, and `P<int>.Ready` or `P<int> p` of a generic enum.
            let variant = b.kind == Kind::Enum && matches!(next, Some(Tok::Dot | Tok::Lt));
            if !(constructor || typed_name || after_colon || literal || variant || parent) {
                let (what, uses) = match b.kind {
                    Kind::Type => ("struct", "constructor or type"),
                    Kind::Enum => ("enum", "type or before a variant"),
                    Kind::Trait => ("trait", "trait that a class implements"),
                    Kind::Actor => ("actor", "actor to spawn or in an ActorRef type"),
                    Kind::Interface => ("interface", "interface that a class implements, or in a Dyn type"),
                    _ => ("class", "constructor or type"),
                };
                return Err(err(token.pos, "E_UNSUPPORTED",
                    format!("imported {what} '{name}' is usable only as {} {uses}", if matches!(b.kind, Kind::Actor | Kind::Interface) { "an" } else { "a" })));
            }
        } else if next != Some(&Tok::LParen) {
            return Err(err(token.pos, "E_UNSUPPORTED",
                format!("imported function '{name}' supports direct calls only")));
        }
        let at = byte_at(body, token.pos)?;
        edits.push((at, at + name.len(), format!("{}.{}", b.edge, b.export)));
    }
    let mut out = body.to_string();
    for (start, end, text) in edits.into_iter().rev() {
        out.replace_range(start..end, &text);
    }
    Ok(out)
}

/// Rewrite bare calls to `import fnc` bindings as calls through their hidden
/// namespace binding. A local declaration of the same name is a conflict.
fn qualify_function_imports(body: &str, bindings: &[(Vec<String>, String)]) -> R<String> {
    let tokens = lexer::lex(body)?;
    let mut edits: Vec<(usize, String)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let Tok::Ident(name) = &token.tok else { continue };
        let Some((_, local)) = bindings.iter().find(|(names, _)| names.contains(name)) else { continue };
        if i > 0 && word(&tokens, i - 1, "fnc") {
            return Err(err(token.pos, "E_DUPLICATE",
                format!("local function '{name}' conflicts with an imported function")));
        }
        let call = tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::LParen)
            && (i == 0 || tokens[i - 1].tok != Tok::Dot)
            && !crate::extension_methods::is_header_name(&tokens, i);
        if call {
            edits.push((byte_at(body, token.pos)?, format!("{local}.")));
        }
    }
    let mut out = body.to_string();
    for (at, text) in edits.into_iter().rev() {
        out.insert_str(at, &text);
    }
    Ok(out)
}

/// Namespace of a file without a header: its folder path joined with '.'
/// (`src/net/http/a.atto` -> `src.net.http`), or the file stem for a file at
/// the root. None when a component is not a valid identifier.
fn default_namespace(file: &str) -> Option<String> {
    let stem = package_graph::split(file).1.strip_suffix(".atto")?;
    // `net/http` and `net.http` are one name, and `-` is written `_`.
    let name = match stem.rsplit_once('/') {
        Some((dir, _)) => dir.replace('/', ".").replace('-', "_"),
        None => stem.to_owned(),
    };
    let valid = |p: &str| {
        let mut chars = p.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !p.starts_with("__")
    };
    name.split('.').all(valid).then_some(name)
}

/// Header with each `import * as` bound to its target's namespace leaf.
fn header_bound(source: &str, file: &str, files: &BTreeMap<&str, &LinkUnit<'_>>) -> R<Header> {
    let mut hdr = header(source, file)?;
    for imp in hdr.imports.iter_mut().filter(|imp| imp.star) {
        let target = files
            .get(imp.path.as_str())
            .ok_or_else(|| err(imp.pos, "E_UNBOUND", format!("missing imported source '{}'", imp.path)))?;
        let target_header = header(target.source, &imp.path)?;
        let leaf = target_header.namespace.as_deref().and_then(|ns| ns.rsplit('.').next())
            .ok_or_else(|| err(imp.pos, "E_UNBOUND",
                "import * needs a target with a declared or folder-derived namespace"))?;
        imp.name = leaf.to_string();
    }
    Ok(hdr)
}

/// Validate a provider's declared namespace using the same header grammar
/// as the actual linker, not just the filename or manifest label.
pub(crate) fn declared_namespace(source: &str, file: &str) -> R<Option<String>> {
    let hdr = header(source, file)?;
    Ok(if hdr.explicit_namespace { hdr.namespace } else { None })
}

/// A bounded lexical path, never a runtime namespace object.
fn manifest_binding(tokens: &[Token], at: &mut usize, limit: usize) -> R<Vec<String>> {
    let mut parts = Vec::new();
    loop {
        if *at >= limit { return Err(err(tokens[limit].pos, "E_SYNTAX", "missing namespace binding")); }
        parts.push(ident(tokens, *at)?);
        *at += 1;
        if *at >= limit || tokens[*at].tok != Tok::Dot { break; }
        *at += 1;
        if parts.len() >= 8 { return Err(err(tokens[*at - 1].pos, "E_SOURCE_LIMIT", "qualified binding depth exceeds budget")); }
    }
    if !crate::package_resolver::namespace_name_ok(&parts.join(".")) {
        return Err(err(tokens[*at - 1].pos, "E_SYNTAX", "invalid or reserved manifest namespace binding"));
    }
    Ok(parts)
}

/// Resolve explicitly selected local manifest exports into canonical source
/// edges. Raw bytes are authenticated by the caller before this rewrite.
/// Non-natural lexical bindings use a conservative direct-call bridge, not
/// runtime objects or general lexical scope resolution. A hidden provider
/// name cannot be used as an alternative binding in that file.
pub(crate) fn resolve_manifest_imports(source: &str, file: &str,
    manifest: &crate::package_resolver::PackageManifest) -> R<String> {
    let raw = lexer::lex(source)?;
    crate::namespace::normalize(&raw, Some(std::path::Path::new(file)))?;
    if let Some(token) = raw.iter().find(|token|
        matches!(&token.tok, Tok::Ident(name) if name.starts_with(MANIFEST_BINDING_PREFIX)))
    {
        return Err(err(token.pos, "E_RESERVED", "compiler-owned manifest binding in source"));
    }
    let mut i = 0;
    if word(&raw, 0, "use") {
        i = raw.iter().position(|t| t.tok == Tok::Semi)
            .ok_or_else(|| err(raw[0].pos, "E_SYNTAX", "missing namespace semicolon"))? + 1;
    }
    let mut edits = Vec::new();
    let mut bindings = BTreeMap::<Vec<String>, String>::new();
    let mut providers = BTreeSet::new();
    let mut protected = BTreeSet::new();
    let mut nonnatural = false;
    let mut other_import = false;
    while word(&raw, i, "import") {
        let end = raw[i..].iter().position(|t| matches!(t.tok, Tok::Semi | Tok::Eof))
            .map(|n| i + n).ok_or_else(|| err(raw[i].pos, "E_SYNTAX", "missing import terminator"))?;
        if raw[end].tok != Tok::Semi {
            return Err(err(raw[i].pos, "E_SYNTAX", "missing import semicolon"));
        }
        let from = (i + 1..end).find(|at| word(&raw, *at, "from"));
        if let Some(from) = from.filter(|at| word(&raw, *at + 1, "pkg")) {
            let explicit = word(&raw, i + 1, "namespace");
            let mut at = i + if explicit { 2 } else { 1 };
            if !explicit && matches!(raw.get(at).map(|t| &t.tok),
                Some(Tok::Ident(kind)) if matches!(kind.as_str(),
                    "fnc" | "class" | "actor" | "enum" | "struct" | "type" | "const" | "module" | "trait" | "interface" | "pkg")) {
                return Err(err(raw[i].pos, "E_UNSUPPORTED", "manifest resolver supports namespace selections only"));
            }
            let selector = match raw.get(from + 2).map(|t| &t.tok) {
                Some(Tok::Str(s)) if end == from + 3 => s,
                _ => return Err(err(raw[i].pos, "E_SYNTAX", "expected one quoted manifest package selector")),
            };
            let mut replacement = String::new();
            loop {
                let selected = manifest_binding(&raw, &mut at, from)?;
                let binding = if at < from && word(&raw, at, "as") {
                    at += 1;
                    manifest_binding(&raw, &mut at, from)?
                } else { selected.clone() };
                if bindings.keys().any(|prior| prior.starts_with(&binding) || binding.starts_with(prior)) {
                    return Err(err(raw[i].pos, "E_DUPLICATE", "duplicate or overlapping manifest namespace binding"));
                }
                if bindings.len() >= MAX_IMPORTS {
                    return Err(err(raw[i].pos, "E_SOURCE_LIMIT", "too many manifest namespace selections"));
                }
                let (canonical, target) = manifest.select_local_namespace(selector, &selected.join("."))?;
                let leaf = canonical.rsplit('.').next().unwrap_or(canonical).to_string();
                if !providers.insert(target) {
                    return Err(err(raw[i].pos, "E_DUPLICATE", "namespace provider path already imported"));
                }
                let needs_alias = binding.len() != 1 || binding[0] != leaf;
                nonnatural |= needs_alias;
                protected.insert(binding[0].clone());
                protected.insert(leaf.clone());
                let lowered = if needs_alias {
                    let alias = format!("{MANIFEST_BINDING_PREFIX}{}", bindings.len());
                    replacement.push_str(&format!("import namespace {leaf} as {alias} from \"+{target}\";"));
                    alias
                } else {
                    replacement.push_str(&format!("import namespace {leaf} from \"+{target}\";"));
                    leaf
                };
                bindings.insert(binding, lowered);
                if at == from { break; }
                if raw.get(at).map(|t| &t.tok) != Some(&Tok::Comma) {
                    return Err(err(raw[at].pos, "E_UNSUPPORTED", "manifest resolver requires natural or explicitly aliased namespace selectors"));
                }
                at += 1;
            }
            let (start, finish) = span(source, &raw, i, end)?;
            for _ in source[start..finish].bytes().filter(|b| *b == b'\n') { replacement.push('\n'); }
            edits.push((start, finish, replacement));
        } else { other_import = true; }
        i = end + 1;
    }
    if nonnatural {
        // This bridge cannot distinguish a shadowing local/object binding
        // from a namespace at arbitrary expression sites. Reject those
        // cases, including other import kinds, instead of silently changing
        // authority or making the provider leaf visible.
        if other_import {
            return Err(err(Pos::default(), "E_UNSUPPORTED", "aliased manifest namespaces cannot mix with legacy import clauses in this profile"));
        }
        let mut offsets = BTreeMap::new();
        let (mut line, mut col) = (1u32, 1u32);
        for (offset, ch) in source.char_indices() {
            offsets.insert((line, col), offset);
            if ch == '\n' { line += 1; col = 1; } else { col += 1; }
        }
        while i < raw.len() {
            let Tok::Ident(name) = &raw[i].tok else { i += 1; continue; };
            if name == "import" {
                return Err(err(raw[i].pos, "E_SYNTAX", "manifest import must precede declarations"));
            }
            if !protected.contains(name) { i += 1; continue; }
            if i > 0 && raw[i - 1].tok == Tok::Dot {
                return Err(err(raw[i].pos, "E_UNSUPPORTED", "namespace binding cannot be an object member"));
            }
            let matched = bindings.iter().find(|(parts, _)| {
                let n = parts.len();
                parts.iter().enumerate().all(|(j,p)| word(&raw, i+j*2, p)
                    && (j == 0 || raw.get(i+j*2-1).is_some_and(|t| t.tok == Tok::Dot)))
                    && raw.get(i+n*2-1).is_some_and(|t| t.tok == Tok::Dot)
                    && matches!(raw.get(i+n*2).map(|t| &t.tok), Some(Tok::Ident(_)))
                    && raw.get(i+n*2+1).is_some_and(|t| t.tok == Tok::LParen)
            });
            let (parts, lowered) = matched.ok_or_else(|| err(raw[i].pos, "E_UNSUPPORTED",
                "unbound, shadowed or non-call manifest namespace reference"))?;
            let n = parts.len();
            let last = &raw[i+(n-1)*2];
            let start = *offsets.get(&(raw[i].pos.line, raw[i].pos.col))
                .ok_or_else(|| err(raw[i].pos, "E_INTERNAL", "invalid manifest binding source offset"))?;
            let end = offsets.get(&(last.pos.line, last.pos.col)).copied()
                .and_then(|offset| offset.checked_add(parts[n-1].len()))
                .filter(|end| *end >= start && *end <= source.len() && source.is_char_boundary(*end))
                .ok_or_else(|| err(last.pos, "E_INTERNAL", "invalid manifest binding source span"))?;
            let mut replacement = lowered.clone();
            for _ in source[start..end].bytes().filter(|b| *b == b'\n') { replacement.push('\n'); }
            if edits.len() >= 2048 {
                return Err(err(raw[i].pos, "E_SOURCE_LIMIT", "too many manifest namespace references"));
            }
            edits.push((start, end, replacement));
            i += n*2+1;
        }
    }
    let mut result = source.to_string();
    for (start, end, replacement) in edits.into_iter().rev() {
        result.replace_range(start..end, &replacement);
    }
    if result.len() > crate::SOURCE_CAP {
        return Err(err(Pos::default(), "E_SOURCE_LIMIT", "resolved manifest source exceeds byte budget"));
    }
    Ok(result)
}

/// Only a file owns extensions: classes and modules do not.
fn check_extension_scope(hdr: &Header) -> R<()> {
    let mut tokens = unit_memo::lex_body(&hdr.body)?;
    let headers = crate::extension_methods::lower(&mut tokens)?;
    if headers.is_empty() { return Ok(()); }
    // Flattening renames every member of a module, so a generated name that
    // is still a top-level function belongs to the file itself.
    let tokens = module_lower::lower(tokens)?;
    let declared = declared_extensions(&tokens);
    match headers.into_iter().find(|(name, _)| !declared.contains_key(name)) {
        Some((_, pos)) => Err(err(pos, "E_SCOPE", "extension methods must be declared at file level")),
        None => Ok(()),
    }
}

/// Generated extension names declared outside any class -> public.
fn declared_extensions(t: &[Token]) -> BTreeMap<String, bool> {
    let mut out = BTreeMap::new();
    let (mut depth, mut class) = (0usize, false);
    for (i, token) in t.iter().enumerate() {
        match &token.tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth = depth.saturating_sub(1),
            Tok::Ident(s) if depth == 0 => match s.as_str() {
                "class" => class = true,
                "end" => class = false,
                "fnc" if !class => if let Some(Tok::Ident(name)) = t.get(i + 1).map(|t| &t.tok) {
                    if crate::extension_methods::is_generated(name) {
                        out.insert(name.clone(), i > 0 && word(t, i - 1, "pub"));
                    }
                },
                _ => {}
            },
            _ => {}
        }
    }
    out
}

/// One file of the linked program, for resolving `import extension`.
struct ExtensionScope { path: String, header: Header, declared: BTreeMap<String, bool> }

/// Names a file's linked text declares as extensions, with final identities.
fn linked_extensions(piece: &str) -> R<BTreeMap<String, bool>> {
    if !piece.contains("extension") { return Ok(BTreeMap::new()); }
    let mut tokens = lexer::lex(piece)?;
    crate::extension_methods::lower(&mut tokens)?;
    Ok(declared_extensions(&tokens))
}

/// Records that tell the checker which extensions each file named.
fn extension_activations(scopes: &[ExtensionScope], identities: &BTreeMap<&str, String>) -> R<Vec<Token>> {
    let mut out = Vec::new();
    for file in scopes {
        let scope = identities.get(file.path.as_str()).map_or("", String::as_str);
        let mut active = crate::extension_methods::declared(file.declared.keys());
        for import in &file.header.extensions {
            let provider = scopes.iter().find(|s| s.path == import.path)
                .ok_or_else(|| err(import.pos, "E_INTERNAL", "validated extension import has no linked provider"))?;
            out.extend(crate::extension_methods::activate(scope, &identities[import.path.as_str()],
                &provider.declared, &[(import.export.clone(), import.local.clone())], &mut active, import.pos)?);
        }
    }
    Ok(out)
}

/// A file's body tokens, with its declared and imported module names joined.
fn body_tokens(hdr: &Header) -> R<Vec<Token>> {
    let mut tokens = crate::module_names::join(unit_memo::lex_body(&hdr.body)?, hdr.imports.iter().map(|i| i.local.as_str()))?;
    crate::extension_methods::lower(&mut tokens)?;
    crate::module_names::define_actors(&mut tokens);
    Ok(tokens)
}

fn check_import_visibility(imp: &Import, public: bool, provider: &str, entry_package: &str) -> R<()> {
    if !public && provider != entry_package {
        return Err(err(
            imp.pos,
            "E_VISIBILITY",
            "a module that is not public cannot be imported by a different package",
        ));
    }
    Ok(())
}

fn imported_module(imp: &Import, dependency: &LinkUnit<'_>, files: &BTreeMap<&str, &LinkUnit<'_>>, entry_package: &str) -> R<String> {
    let hdr = header(dependency.source, dependency.path)?;
    if imp.namespace {
        // A namespace is a file-scoped source declaration, not an implicit
        // importable module and not ambient authority over sibling files.
        // Only this explicit, canonical import edge may link its functions.
        let qualified = hdr.namespace.as_deref().ok_or_else(|| err(
            imp.pos, "E_UNBOUND", "imported namespace source has no namespace header"))?;
        if qualified.rsplit('.').next() != Some(imp.name.as_str()) {
            return Err(err(imp.pos, "E_UNBOUND",
                "imported namespace alias must match the declared namespace leaf"));
        }
        // Compiler-library namespace spelling must match an explicit
        // package-relative tier and source path. A declaration saying
        // 'atto.core.slice' inside 'other/slice.atto' has no core authority.
        // The package identity still comes exclusively from the trusted
        // source-graph caller, never this lexical namespace string.
        let path_stem = package_graph::split(dependency.path).1.strip_suffix(".atto")
            .ok_or_else(|| err(imp.pos, "E_IMPORT_PATH",
                "namespace provider must be a canonical .atto source file"))?;
        let tier = path_stem.split('/').next().unwrap_or("");
        if matches!(tier, "core" | "alloc" | "std") {
            let expected = format!("atto.{}", path_stem.replace('/', "."));
            if qualified != expected {
                return Err(err(imp.pos, "E_NAMESPACE_PATH",
                    "library namespace must match its canonical package-relative tier path"));
            }
        } else if qualified.starts_with("atto.core.")
            || qualified.starts_with("atto.alloc.")
            || qualified.starts_with("atto.std.") {
            return Err(err(imp.pos, "E_NAMESPACE_PATH",
                "compiler-library namespace cannot be declared outside its tier path"));
        }
        // Refuse namespace source with no public callable, or any non-function
        // declaration. The established module lowering validates functions,
        // visibility, private helpers and safe, braced source bodies.
        let here = |d: Diagnostic| d.in_file(dependency.path);
        let source_tokens = body_tokens(&hdr).map_err(here)?;
        // Inside the module below, every unmarked name is private anyway.
        let marks = crate::namespace_units::internal_marks(&source_tokens).into_keys().map(|at| {
            let start = byte_at(&hdr.body, source_tokens[at].pos)?;
            Ok((start, start + "internal".len()))
        }).collect::<R<Vec<_>>>()?;
        let body = erase(hdr.body.clone(), marks);
        let any_public = top_level_declarations(&hdr.body).map_err(here)?.values().any(|(_, public)| *public);
        if !any_public {
            return Err(err(imp.pos, "E_VISIBILITY",
                "imported namespace must explicitly publish a function, class, struct, enum, constant, trait, interface or actor"));
        }
        // Internal executable bridge only. No new user-facing module
        // declaration or runtime namespace value is manufactured.
        let bridged = format!("define pub module {} as\n{}\nend\n", imp.name, body);
        let synthetic_import = Import {
            star: false,
            name: imp.name.clone(),
            local: imp.local.clone(),
            path: imp.path.clone(),
            pos: imp.pos,
            namespace: false,
        };
        // Built here, not read back from text: the body may already name the
        // hidden bindings of this file's own imports.
        let bridge = Header { namespace: None, explicit_namespace: false, imports: Vec::new(), selected: Vec::new(),
            extensions: Vec::new(), braced: Vec::new(), body: bridged };
        return linked_module(&synthetic_import, &bridge, 1, &hdr.imports, dependency, files, entry_package);
    }
    linked_module(imp, &hdr, 0, &hdr.imports, dependency, files, entry_package)
}

/// The token after the literal that `t[open]` starts, as in `P{x: 1}`.
fn struct_literal_end(t: &[Token], open: usize) -> Option<usize> {
    if !crate::shape_lower::is_keyed_literal(t, open) { return None; }
    let mut depth = 0usize;
    for (i, token) in t.iter().enumerate().skip(open) {
        match token.tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => { depth -= 1; if depth == 0 { return Some(i + 1); } }
            _ => {}
        }
    }
    None
}

/// Spell `Import.Class` type names as one identifier. The class itself lives in
/// another file, which the check of a single file does not see. An enum's
/// variant follows its name: `Import.Enum.Variant`. The literals of a struct
/// become `new` calls: only the linked program knows the fields.
fn name_imported_types(tokens: Vec<Token>, imports: &[Import], files: &BTreeMap<&str, &LinkUnit<'_>>) -> Vec<Token> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let pair = match (&tokens[i].tok, tokens.get(i + 1).map(|t| &t.tok), tokens.get(i + 2).map(|t| &t.tok)) {
            (Tok::Ident(owner), Some(Tok::Dot), Some(Tok::Ident(name)))
                if imports.iter().any(|import| &import.local == owner)
                    && (i == 0 || tokens[i - 1].tok != Tok::Dot)
                    && (i > 0 && (word(&tokens, i - 1, "new") || word(&tokens, i - 1, "spawn"))
                        || !matches!(tokens.get(i + 3).map(|t| &t.tok), Some(Tok::LParen))) =>
                Some(module_lower::member_name(owner, name)),
            _ => None,
        };
        match pair {
            Some(name) => {
                i = push_imported_type(&mut out, &tokens, i, name, imports, files);
            }
            None => { out.push(tokens[i].clone()); i += 1; }
        }
    }
    out
}

/// `Dyn<Area>` becomes a plain type name. Which class stands behind it is
/// known in the linked program only, and the check of one file needs no more.
fn without_dyn(tokens: Vec<Token>) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let erased = word(&tokens, i, "Dyn") && tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::Lt)
            && matches!(tokens.get(i + 2).map(|t| &t.tok), Some(Tok::Ident(_)))
            && tokens.get(i + 3).map(|t| &t.tok) == Some(&Tok::Gt);
        let token = &tokens[i];
        out.push(if erased { Token { tok: Tok::Ident("ImportedLinkType".into()), pos: token.pos } } else { token.clone() });
        i += if erased { 4 } else { 1 };
    }
    out
}

/// The type arguments of `Poll<int>` start at `at`: the token after them. Only
/// names of types may stand in them, so `limit < n` is not read as one.
fn type_arguments_end(tokens: &[Token], mut at: usize) -> Option<usize> {
    let mut depth = 0i32;
    loop {
        match &tokens.get(at)?.tok {
            Tok::Lt => depth += 1,
            Tok::Gt => depth -= 1,
            Tok::Ident(name) if matches!(name.as_str(), "int" | "bool" | "float" | "string")
                || module_lower::own_name(name).starts_with(|c: char| c.is_ascii_uppercase())
                || tokens.get(at + 1).map(|t| &t.tok) == Some(&Tok::Dot) => {}
            Tok::Comma | Tok::Dot if depth > 0 => {}
            _ => return None,
        }
        at += 1;
        if depth <= 0 { return (depth == 0).then_some(at); }
    }
}

/// Does the file behind the import `owner` declare a constant `name`?
fn is_imported_constant(owner: &Tok, name: &Tok, imports: &[Import], files: &BTreeMap<&str, &LinkUnit<'_>>) -> bool {
    let Tok::Ident(owner) = owner else { return false };
    let source = imports.iter().find(|import| &import.local == owner || &import.name == owner)
        .and_then(|import| files.get(import.path.as_str())).and_then(|unit| unit_memo::lex_body(unit.source).ok());
    source.is_some_and(|t| (1..t.len()).any(|i| word(&t, i, "const") && (word(&t, i - 1, "define") || word(&t, i - 1, "pub"))
        && t.get(i + 2).is_some_and(|t| &t.tok == name)))
}

/// Write the type of an import at `tokens[i..i + 3]` as `name`. Returns the next
/// token. The file that declares a generic enum knows its type parameters, so
/// the arguments are checked after linking and left out here. A constant has
/// none: `limits.LOW < limits.HIGH, limits.HIGH > 3` are two comparisons.
fn push_imported_type(
    out: &mut Vec<Token>, tokens: &[Token], i: usize, name: String, imports: &[Import],
    files: &BTreeMap<&str, &LinkUnit<'_>>,
) -> usize {
    let pos = tokens[i].pos;
    let mut push = |tok| out.push(Token { tok, pos });
    let Some(end) = struct_literal_end(tokens, i + 3) else {
        push(Tok::Ident(name));
        return type_arguments_end(tokens, i + 3)
            .filter(|_| !is_imported_constant(&tokens[i].tok, &tokens[i + 2].tok, imports, files)).unwrap_or(i + 3);
    };
    for tok in [Tok::Ident("new".into()), Tok::Ident(name), Tok::LParen, Tok::RParen] { push(tok); }
    end
}

/// `added` lines stand before the file's own text in `hdr.body`.
fn linked_module(
    imp: &Import, hdr: &Header, added: u32, imports: &[Import], dependency: &LinkUnit<'_>,
    files: &BTreeMap<&str, &LinkUnit<'_>>, entry_package: &str,
) -> R<String> {
    // An error in the imported text belongs to that file. One about the import
    // itself has `imp.pos`, which the caller places in the importing file.
    let here = |mut d: Diagnostic| {
        if d.pos.line > added { d.pos.line -= added; }
        d.in_file(dependency.path)
    };
    // Cache only source-local facts. Package identity belongs to the current
    // import edge, so always recheck it, even on an exact body hit.
    if let Some((source, public)) = unit_memo::module(&hdr.body, &imp.name) {
        check_import_visibility(imp, public, dependency.package, entry_package)?;
        return Ok(source);
    }

    // Each import edge was validated against the whole graph before this
    // function is called. Module imports in the header are not declarations
    // and are erased before local parsing; no transitive runtime authority.
    let tokens = body_tokens(hdr).map_err(here)?;
    // Only a real, file-owned module declaration may satisfy an import.
    let mut visible = visibility_lower::lower(tokens.clone()).map_err(here)?;
    let lowered = module_lower::lower_with_manifest(visible.tokens).map_err(here)?;
    if lowered.modules.len() != 1 || lowered.modules[0].name != imp.name {
        return Err(err(
            imp.pos,
            "E_UNBOUND",
            format!("import '{}' does not match exactly one declared module in its source", imp.name),
        ));
    }
    let parsed = crate::shape_lower::lower(without_dyn(name_imported_types(lowered.tokens, imports, files)))
        .and_then(|tokens| parser::Parser::new(tokens).parse_program()).map_err(here)?;
    // Its body would see the constants of the entry and not those of this file.
    if let Some(actor) = parsed.actors.iter().find(|a| parser::is_inline_actor(&a.name)) {
        return Err(here(err(actor.pos, "E_ANONYMOUS_ACTOR_UNSUPPORTED", "an actor in an imported file needs a name")));
    }
    // Module-owned classes and enums are flattened with the module prefix; any
    // other top-level type would be ambient authority outside the import.
    if parsed.classes.iter().any(|c| !c.name.starts_with("__atto_internal_module_"))
        || parsed.actors.iter().any(|a| !a.name.starts_with("__atto_internal_module_"))
        || parsed.enums.iter().any(|e| !e.name.starts_with("__atto_internal_module_"))
        || parsed.contracts.iter().any(|c| !c.name.starts_with("__atto_internal_module_"))
        || parsed.funcs.iter().any(|f| !f.name.starts_with("__atto_internal_module_"))
        || parsed.consts.iter().any(|c| !c.name.starts_with("__atto_internal_module_"))
    {
        return Err(err(
            imp.pos,
            "E_UNSUPPORTED",
            "imported source must contain only the requested module and its functions",
        ));
    }
    if visible.exports.iter().any(|e| e.name != imp.name) {
        return Err(err(
            imp.pos,
            "E_UNSUPPORTED",
            "imported module source cannot expose unrelated file-level symbols",
        ));
    }
    visibility_lower::resolve_exports_with_modules(&mut visible.exports, &parsed, &lowered.modules).map_err(here)?;
    let module = &lowered.modules[0];
    let allowed = visible.exports.iter().find(|e| e.name == imp.name);
    // A module that is neither `pub` nor exported belongs to its package, like
    // `pub[pkg]`: another file of the package may import it.
    let public = module.inline_public || allowed.is_some_and(|e| e.visibility == visibility_lower::Visibility::Public);
    check_import_visibility(imp, public, dependency.package, entry_package)?;
    let cache_key = unit_memo::module_key(&hdr.body, &imp.name);
    // Erase all file export directives: a referenced module's visibility is
    // checked above, but must NOT be serialized as an entry-file re-export.
    let mut spans = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if word(&tokens, i, "export") {
            let (_, next) = visibility_lower::parse_export_directive(&tokens, i).map_err(here)?;
            spans.push(span(&hdr.body, &tokens, i, next - 1)?);
            i = next;
            continue;
        }
        // Nothing outside the file can name an `internal` declaration, and the
        // module around it keeps every unmarked name private.
        if word(&tokens, i, "internal") {
            let start = byte_at(&hdr.body, tokens[i].pos)?;
            spans.push((start, start + "internal".len()));
            i += 1;
            continue;
        }
        if word(&tokens, i, "external") || word(&tokens, i, "protected") {
            return Err(here(err(
                tokens[i].pos,
                "E_UNSUPPORTED",
                "imported module cannot contain unresolved foreign/protected modifiers",
            )));
        }
        // An imported inline-public module is made file-local in the
        // combined guest, so it cannot become an accidental re-export.
        if word(&tokens, i, "define") && word(&tokens, i + 1, "pub") && word(&tokens, i + 2, "module") {
            let start = byte_at(&hdr.body, tokens[i + 1].pos)?;
            spans.push((start, start + 3)); // exact ASCII 'pub'
            i += 3;
            continue;
        }
        i += 1;
    }
    let source = erase(hdr.body.clone(), spans);
    if let Some(key) = cache_key {
        unit_memo::remember_module(key, &source, public);
    }
    Ok(source)
}

/// Read only the declared import graph; the filesystem resolver uses this
/// API to resolve physical source paths without scanning unrelated files.
pub(crate) fn import_paths(source: &str, file: &str) -> R<Vec<String>> {
    Ok(header(source, file)?.imports.into_iter().map(|i| i.path).collect())
}

/// Detect cycles and resolve all reachable modules before a single guest is
/// emitted. Postorder ensures that imported declarations precede their users.
/// Every edge checks visibility against its immediate *consumer's* package,
/// never against a globally trusted entry-package string.
/// Visit a file and what it imports. An error names the file it is in.
/// `joined` units may form a circle: their files were checked before.
#[allow(clippy::too_many_arguments)]
fn visit<'a>(
    path: &'a str,
    files: &BTreeMap<&'a str, &'a LinkUnit<'a>>,
    states: &mut BTreeMap<&'a str, u8>,
    providers: &mut BTreeMap<&'a str, String>,
    ordered: &mut Vec<(String, String)>,
    edges: &mut usize,
    entry: &'a str,
    joined: bool,
) -> R<()> {
    visit_file(path, files, states, providers, ordered, edges, entry, joined).map_err(|d| d.in_file(path))
}

#[allow(clippy::too_many_arguments)]
fn visit_file<'a>(
    path: &'a str,
    files: &BTreeMap<&'a str, &'a LinkUnit<'a>>,
    states: &mut BTreeMap<&'a str, u8>,
    providers: &mut BTreeMap<&'a str, String>,
    ordered: &mut Vec<(String, String)>,
    edges: &mut usize,
    entry: &'a str,
    joined: bool,
) -> R<()> {
    match states.get(path).copied() {
        Some(1) if joined => return Ok(()),
        Some(1) => return Err(err(Pos::default(), "E_IMPORT_CYCLE", format!("cyclic module import at '{path}'"))),
        Some(2) => return Ok(()),
        _ => {}
    }
    let unit = files
        .get(path)
        .ok_or_else(|| err(Pos::default(), "E_UNBOUND", format!("missing source file '{path}'")))?;
    states.insert(path, 1);
    let hdr = header_bound(unit.source, path, files)?;
    check_selections(&hdr, files)?;
    check_extension_scope(&hdr)?;
    // A file may import different file-local modules, but this executable
    // profile permits exactly one module declaration per imported source.
    let provider = if path != entry {
        let source = body_tokens(&hdr)?;
        let vis = visibility_lower::lower(source)?;
        let module = module_lower::lower_with_manifest(vis.tokens)?;
        // One declared module OR one file-scoped namespace whose leaf
        // becomes the strictly internal module-lowering bridge.
        if module.modules.len() > 1 ||
            (module.modules.is_empty() && hdr.namespace.is_none()) {
            return Err(err(Pos::default(), "E_UNSUPPORTED",
                "imported files must own exactly one module or namespace"));
        }
        let declared = module.modules.first();
        let name = declared.map(|m| m.name.as_str())
            .or_else(|| hdr.namespace.as_deref().and_then(|s| s.rsplit('.').next()))
            .ok_or_else(|| err(Pos::default(), "E_UNBOUND", "imported namespace missing owner"))?;
        Some(Import {
            star: false,
            local: name.to_string(),
            name: name.to_string(),
            path: path.to_string(),
            pos: declared.map(|m| m.pos).unwrap_or_default(),
            namespace: declared.is_none(),
        })
    } else { None };
    for imp in &hdr.imports {
        *edges += 1;
        if *edges > MAX_UNITS * MAX_IMPORTS {
            return Err(err(imp.pos, "E_SOURCE_LIMIT", "module import graph edge budget exceeded"));
        }
        if imp.path == path {
            return Err(err(imp.pos, "E_IMPORT_CYCLE", "module cannot import itself"));
        }
        let dep = files
            .get(imp.path.as_str())
            .ok_or_else(|| err(imp.pos, "E_UNBOUND", format!("missing imported source '{}'", imp.path)))?;
        // Module visibility and real ownership must be checked on every
        // edge, even when another parent already traversed this dependency.
        imported_module(imp, dep, files, unit.package)?;
        visit(dep.path, files, states, providers, ordered, edges, entry, joined)?;
    }
    states.insert(path, 2);
    if let Some(provider) = provider {
        ordered.push((path.to_string(), imported_module(&provider, unit, files, unit.package)?));
        providers.insert(path, provider.name);
    }
    Ok(())
}

/// Whether the name at `i` is one that this file gives to something of its own,
/// even if the entry has a type of that name: a type that the file declares, a
/// member after a dot, or a parameter or local. Everything else may be a use of
/// the entry's type.
fn names_own(t: &[Token], i: usize) -> bool {
    let Some(Tok::Ident(name)) = t.get(i).map(|t| &t.tok) else { return false };
    let named = |at: usize| word(t, at, name);
    let before = |at: usize| at.checked_sub(1).map(|at| &t[at].tok);
    let declares = |at: usize| named(at) && ["class", "struct", "record", "enum", "trait", "interface", "actor"].iter().any(|kind| at > 0 && word(t, at - 1, kind))
        && (at > 1 && ["define", "pub", "serial"].iter().any(|before| word(t, at - 2, before)));
    if before(i) == Some(&Tok::Dot) || (0..t.len()).any(declares) { return true; }
    if crate::enum_scope::all_own_names(t).contains(&i) { return true; }
    // `int Extra`, where a comma, parenthesis, semicolon or value follows.
    let binds = |at: usize| named(at)
        && matches!(before(at), Some(Tok::Ident(ty)) if matches!(ty.as_str(), "int" | "bool" | "float" | "string"))
        && matches!(t.get(at + 1).map(|t| &t.tok), Some(Tok::Comma | Tok::RParen | Tok::Semi | Tok::Assign));
    let as_type = word(t, i.wrapping_sub(1), "new") || word(t, i.wrapping_sub(1), "spawn")
        || matches!(before(i), Some(Tok::Colon | Tok::Lt))
        || matches!(t.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_) | Tok::LBrace | Tok::Gt));
    !as_type && (0..t.len()).any(binds)
}

/// Whether the name at `i` can only be a class of the entry. Classes are often
/// called like a file, a variable or an enum case of another author. So except
/// after `new` and `extends`, this needs a file in which nothing can give the
/// name to something else: each use is a type or stands before a dot. `modules`
/// are the file's own, which no `new` can mean.
fn class_use(t: &[Token], i: usize, imported: &BTreeSet<&str>, modules: &BTreeSet<&str>) -> bool {
    let Some(Tok::Ident(name)) = t.get(i).map(|t| &t.tok) else { return false };
    let named = |at: &usize| word(t, *at, name);
    let before = |at: usize| at.checked_sub(1).map(|at| &t[at].tok);
    let after = |at: usize| t.get(at + 1).map(|t| &t.tok);
    let follows = |at: usize, words: &[&str]| matches!(before(at), Some(Tok::Ident(word)) if words.contains(&word.as_str()));
    let kinds = ["class", "struct", "record", "enum", "trait", "interface", "actor"];
    if before(i) == Some(&Tok::Dot) || imported.contains(name.as_str())
        || (0..t.len()).filter(named).any(|at| follows(at, &kinds)) { return false; }
    // `new Pc`, `extends Pc`, `extends Base, Pc`
    let constructs = |at: usize| follows(at, &["new"]) || (0..at).rev().map(|at| &t[at].tok)
        .find(|tok| !matches!(tok, Tok::Comma | Tok::Dot) && !matches!(tok, Tok::Ident(word) if !["extends", "implements", "as"].contains(&word.as_str())))
        .is_some_and(|tok| matches!(tok, Tok::Ident(word) if word == "extends"));
    // `fnc same<A, B>(…)`
    let type_parameter = |at: usize| (0..at).rev().find(|&open| !matches!(t[open].tok, Tok::Ident(_) | Tok::Comma))
        .is_some_and(|open| t[open].tok == Tok::Lt && open > 1 && (follows(open - 1, &kinds) || follows(open - 1, &["fnc", "mtd", "type"])));
    let only_a_use = |at: usize| constructs(at) || before(at) == Some(&Tok::Dot) || !type_parameter(at)
        && (matches!(before(at), Some(Tok::Colon | Tok::Lt)) || match after(at) {
            Some(Tok::Dot | Tok::Gt) => true,
            // `Pc name`, but not `let Pc as int` or `for int Pc in`
            Some(Tok::Ident(next)) => !["as", "in", "of"].contains(&next.as_str()) && !follows(at, &["for", "on", "fnc", "mtd", "module"]),
            _ => false,
        });
    constructs(i) || !modules.contains(name.as_str()) && !crate::enum_scope::all_own_names(t).iter().any(named) && (0..t.len()).filter(named).all(only_a_use)
}

/// Whether every call of `name` in this file reaches the function of that name
/// that the file declares. `module_lower` gives up on a name that the file also
/// uses in another way, and the call could then reach the entry's function.
fn calls_own(t: &[Token], name: &str) -> bool {
    let uses = || (0..t.len()).filter(|&at| word(t, at, name) && (at == 0 || t[at - 1].tok != Tok::Dot));
    uses().any(|at| at > 0 && word(t, at - 1, "fnc"))
        && uses().all(|at| t.get(at + 1).map(|t| &t.tok) == Some(&Tok::LParen))
}

/// Whether the name at `i` can only be a function that is used as a value: it
/// stands where a value does, and nothing before it gives the name to a variable,
/// a parameter or a field, and nothing in the file to an enum case.
fn function_value(t: &[Token], i: usize) -> bool {
    let Some(Tok::Ident(name)) = t.get(i).map(|t| &t.tok) else { return false };
    let before = |at: usize| at.checked_sub(1).map(|at| &t[at].tok);
    let after = |at: usize| t.get(at + 1).map(|t| &t.tok);
    let ends = |at: usize| matches!(after(at), Some(Tok::Comma | Tok::RParen | Tok::Semi | Tok::RBracket | Tok::RBrace));
    let operand = |at: usize| match before(at) {
        Some(Tok::Ident(word)) => ["return", "and", "or", "not", "do", "then", "else", "in", "is", "if", "over"].contains(&word.as_str()),
        Some(Tok::LParen) if at > 1 && word(t, at - 2, "catch") => false,
        // `Array<int> name`, `int[] name`, `int? name`, `x.name`
        Some(Tok::Gt | Tok::RBracket | Tok::Question | Tok::Dot) | None => false,
        _ => true,
    };
    // The names in `(a, b) -> …`, `Some(a) when …` and `let [a, b] = …`, also nested.
    let in_pattern = |at: usize| {
        let mut depth = 0i32;
        for (end, token) in t.iter().enumerate().skip(at + 1) {
            match token.tok {
                Tok::LParen | Tok::LBracket | Tok::LBrace => depth += 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace if depth > 0 => depth -= 1,
                Tok::RParen | Tok::RBracket | Tok::RBrace => match after(end) {
                    Some(Tok::Arrow | Tok::FatArrow | Tok::Assign | Tok::LeftArrow | Tok::Colon | Tok::Pipe) => return true,
                    Some(Tok::Ident(word)) => return ["when", "if", "in", "of"].contains(&word.as_str()),
                    Some(Tok::Comma | Tok::RParen | Tok::RBracket | Tok::RBrace) => {}
                    _ => return false,
                },
                Tok::Semi | Tok::Eof => return false,
                _ => {}
            }
        }
        false
    };
    // `|a, b| -> …`: the next `|` stands behind a name or a type, and closes the list.
    let closure_parameter = |at: usize| (0..at).rev().take_while(|&start| !matches!(t[start].tok, Tok::Semi | Tok::LBrace | Tok::RBrace))
        .any(|start| t[start].tok == Tok::Pipe) && (at + 1..t.len()).take_while(|&end| !matches!(t[end].tok, Tok::Semi | Tok::LBrace | Tok::RBrace))
        .find(|&end| t[end].tok == Tok::Pipe)
        .is_some_and(|end| matches!(before(end), Some(Tok::Ident(_) | Tok::Gt | Tok::RBracket | Tok::Question)));
    let uses = |at: usize| before(at) == Some(&Tok::Question) && after(at) == Some(&Tok::Colon)
        || operand(at) && ends(at) && !in_pattern(at) && !closure_parameter(at);
    let harmless = |at: usize| before(at) == Some(&Tok::Dot) || after(at) == Some(&Tok::LParen) || uses(at);
    uses(i) && !crate::enum_scope::all_own_names(t).iter().any(|&at| word(t, at, name))
        && (0..i).filter(|&at| word(t, at, name)).all(harmless)
}

/// Validate file-local import authority before flattening source scopes.
/// Concatenation MUST NOT turn an import in A into ambient authority in B.
/// In this module profile, each file can use only its own named module
/// or modules it explicitly imports, even if another file imports the name.
fn preflight_file_authority(
    path: &str,
    source: &str,
    provider_names: &BTreeSet<&str>,
    entry_modules: &BTreeSet<&str>,
    root_funcs: &BTreeMap<String, ()>,
    // Whether each type of the entry is a class.
    entry_types: &BTreeMap<String, bool>,
    // What an imported file takes from the entry's unit; `None` is the entry.
    taken: Option<&BTreeSet<String>>,
) -> R<()> {
    let is_entry = taken.is_none();
    let hdr = header(source, path)?;
    let tokens = body_tokens(&hdr)?;
    let lexical = visibility_lower::lower(tokens.clone())?;
    let modules = module_lower::lower_with_manifest(lexical.tokens)?;
    let imported: std::collections::BTreeSet<&str> = hdr.imports.iter().map(|i| i.local.as_str()).collect();
    let mut owned: std::collections::BTreeSet<&str> =
        modules.modules.iter().map(|m| m.name.as_str()).collect();
    if !is_entry && modules.modules.is_empty() {
        if let Some(name) = hdr.namespace.as_deref().and_then(|ns| ns.rsplit('.').next()) {
            owned.insert(name);
        }
    }
    for import in &hdr.imports {
        if owned.contains(import.local.as_str()) {
            return Err(err(import.pos, "E_DUPLICATE", "import conflicts with a module owned by this file"));
        }
    }
    // `let counter = …` beside a file counter.atto: a name that also stands
    // without a dot or a call after it is a variable of this file. Linked
    // files have internal names, so it cannot reach one of them.
    let variable = |name: &str| (0..tokens.len()).any(|at| word(&tokens, at, name)
        && (at == 0 || tokens[at - 1].tok != Tok::Dot)
        && !matches!(tokens.get(at + 1).map(|t| &t.tok), Some(Tok::Dot | Tok::LParen)));
    for (i, token) in tokens.iter().enumerate() {
        let Tok::Ident(ref name) = token.tok else { continue };
        if name.starts_with(MODULE_ID) {
            return Err(err(
                token.pos,
                "E_RESERVED",
                "source must not forge a compiler-owned module identity",
            ));
        }
        if taken.is_some_and(|names| names.contains(name)) { continue; }
        let taken_type = |&class: &bool| if class { class_use(&tokens, i, &imported, &owned) } else { !names_own(&tokens, i) };
        if !is_entry && entry_types.get(name).is_some_and(taken_type) {
            return Err(err(
                token.pos,
                "E_VISIBILITY",
                format!("imported source cannot reference entry-local type '{name}'"),
            ));
        }
        // A direct call to a root-level function cannot become visible to an
        // imported module just because the final guest has one symbol table.
        if !is_entry
            && root_funcs.contains_key(name)
            && (tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::LParen)
                && (i == 0 || tokens[i - 1].tok != Tok::Dot)
                && (i == 0 || !word(&tokens, i - 1, "fnc"))
                && !calls_own(&tokens, name)
                || function_value(&tokens, i))
        {
            return Err(err(
                token.pos,
                "E_VISIBILITY",
                format!("imported source cannot capture entry-local function '{name}'"),
            ));
        }
        // All module-qualified callsites must be owned or explicitly
        // imported in this file, not in another parent of the graph.
        let imported_provider_call = provider_names.contains(name.as_str())
            && tokens.get(i + 3).map(|t| &t.tok) == Some(&Tok::LParen);
        let entry_module_reference = !is_entry && entry_modules.contains(name.as_str());
        if (imported_provider_call || entry_module_reference)
            && (i == 0 || tokens[i - 1].tok != Tok::Dot)
            && tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::Dot)
            && matches!(tokens.get(i + 2).map(|t| &t.tok), Some(Tok::Ident(_)))
            && !owned.contains(name.as_str())
            && !imported.contains(name.as_str())
            && (entry_module_reference || !variable(name))
        {
            return Err(err(
                token.pos,
                "E_VISIBILITY",
                format!("module '{name}' is not explicitly imported in '{path}'"),
            ));
        }
    }
    Ok(())
}

/// Rewrite only checked module declarations and direct qualified callsites
/// to a source-owned internal ID. Source files are scanned independently;
/// strings and comments never become symbol sites, and all user-authored
/// reserved prefixes were rejected before this rewrite.
fn qualify_bound_modules(source: &str, aliases: &BTreeMap<String, String>) -> R<String> {
    let tokens = lexer::lex(source)?;
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    for i in 0..tokens.len() {
        let declaration = (i >= 2 && word(&tokens, i - 2, "define") && word(&tokens, i - 1, "module"))
            || (i >= 3 && word(&tokens, i - 3, "define") && word(&tokens, i - 2, "pub") && word(&tokens, i - 1, "module"));
        // `Module.member(...)` calls and `Module.Class` type/constructor
        // positions; never a member of some other value (`x.Module`).
        let (alias, last) = if declaration {
            let (name, end) = crate::module_names::header_name(&tokens, i)?;
            let Some(alias) = aliases.get(&name) else { continue };
            (alias, end - 1)
        } else {
            let Some((name, count)) = crate::module_names::qualifier(&tokens, i, |name| aliases.contains_key(name))
                else { continue };
            if !matches!(tokens.get(i + 2 * count).map(|t| &t.tok), Some(Tok::Ident(_))) { continue; }
            (&aliases[&name], i + 2 * count - 2)
        };
        let Tok::Ident(ref component) = tokens[last].tok else { continue };
        if edits.len() >= 2048 {
            return Err(err(
                tokens[i].pos,
                "E_SOURCE_LIMIT",
                "too many source-owned module symbol references",
            ));
        }
        let end = byte_at(source, tokens[last].pos)? + component.len();
        edits.push((byte_at(source, tokens[i].pos)?, end, alias.as_str()));
    }
    let mut rewritten = source.to_owned();
    for (start, end, alias) in edits.into_iter().rev() {
        rewritten.replace_range(start..end, alias);
    }
    Ok(rewritten)
}

/// Compile a bounded, explicit source graph into one linked guest Wasm module.
/// The package identity of each LinkUnit must be authenticated by its trusted
/// caller; this function does not read the filesystem or package manifests.
/// Root '+' and local './' imports both resolve within the supplied file map.
/// Cyclic edges, duplicate module identities and re-exports fail closed.
pub fn compile_linked(entry_path: &str, units: &[LinkUnit<'_>]) -> R<Vec<u8>> {
    compile_linked_impl(entry_path, units, None, None)
}

/// Compile units that `namespace_units::join` wrote and checked. `entry_names`
/// lists what each unit uses of the entry's unit, which it cannot import.
pub(crate) fn compile_joined(
    entry_path: &str, units: &[LinkUnit<'_>], original_digests: &BTreeMap<String, String>,
    entry_names: &BTreeMap<String, BTreeSet<String>>,
) -> R<Vec<u8>> {
    compile_linked_impl(entry_path, units, Some(original_digests), Some(entry_names))
}

pub(crate) fn compile_linked_with_digests(
    entry_path: &str, units: &[LinkUnit<'_>], original_digests: &BTreeMap<String, String>,
) -> R<Vec<u8>> {
    compile_linked_impl(entry_path, units, Some(original_digests), None)
}

fn compile_linked_impl(
    entry_path: &str, units: &[LinkUnit<'_>], original_digests: Option<&BTreeMap<String, String>>,
    joined: Option<&BTreeMap<String, BTreeSet<String>>>,
) -> R<Vec<u8>> {
    let _session = crate::attributes::session();
    if units.is_empty() || units.len() > MAX_UNITS {
        return Err(err(Pos::default(), "E_SOURCE_LIMIT", "invalid linked source-unit count"));
    }
    if !path_ok(entry_path) || entry_path.starts_with(BUILTIN_ALLOC_PREFIX) {
        return Err(err(Pos::default(), "E_IMPORT_PATH", "entry source path is not canonical"));
    }
    let mut files = BTreeMap::new();
    for unit in units {
        if !path_ok(unit.path) || unit.path.starts_with(BUILTIN_ALLOC_PREFIX)
            || !package_ok(unit.package) {
            return Err(err(
                Pos::default(),
                "E_IMPORT_PATH",
                "source path or package identity is not canonical",
            ));
        }
        // Reject untrusted oversized inputs before any lexing or graph
        // traversal. The combined browser guest cannot exceed this cap.
        if unit.source.len() > crate::SOURCE_CAP {
            return Err(err(
                Pos { line: 1, col: 1 },
                "E_SOURCE_LIMIT",
                "source unit exceeds browser source limit",
            ));
        }
        // `namespace_units` checked the files of a joined unit one by one.
        refuse_hidden_names(unit.source, joined.is_none())?;
        if files.insert(unit.path, unit).is_some() {
            return Err(err(Pos::default(), "E_DUPLICATE", "duplicate canonical source file path"));
        }
    }
    // Never accept a caller-supplied bundle. The only compiler-owned source
    // is embedded at build time and is admitted solely when an import names it.
    const ALIGNED: &str = include_str!("../stdlib/alloc/aligned.atto");
    let bundled_aligned = LinkUnit {
        path: BUILTIN_ALIGNED_PATH,
        package: "atto-alloc@1.0.0",
        source: ALIGNED,
    };
    let mut needs_aligned = false;
    for unit in units {
        let parsed_header = header(unit.source, unit.path)?;
        if parsed_header.imports.iter().any(|imp| imp.path == BUILTIN_ALIGNED_PATH) {
            needs_aligned = true;
        }
    }
    if needs_aligned {
        files.insert(BUILTIN_ALIGNED_PATH, &bundled_aligned);
    }
    let root = files.get(entry_path).ok_or_else(|| {
        err(
            Pos::default(),
            "E_UNBOUND",
            "entry file does not exist in the supplied source graph",
        )
    })?;
    let hdr = header_bound(root.source, entry_path, &files)?;
    let mut ordered = Vec::new();
    let mut states = BTreeMap::new();
    let mut providers = BTreeMap::new();
    let mut edges = 0;
    visit(entry_path, &files, &mut states, &mut providers, &mut ordered, &mut edges, entry_path, joined.is_some())?;
    // The caller must supply precisely the reachable source graph. Never
    // silently ignore a source unit that was included in a verified snapshot:
    // it may hide stale, malicious, or unauthorized package content.
    for path in files.keys() {
        if states.get(*path).copied() != Some(2) {
            return Err(err(
                Pos { line: 1, col: 1 },
                "E_UNBOUND",
                format!("unreachable source unit '{path}' in linked package graph"),
            ));
        }
    }
    // Entry exports must resolve locally. Direct imports cannot be used as
    // either a declaration name or an export alias in this linker profile.
    let own = visibility_lower::lower(body_tokens(&hdr)?)?;
    let entry_imports: BTreeSet<_> = hdr.imports.iter().map(|import| import.local.as_str()).collect();
    for export in &own.exports {
        if entry_imports.contains(export.name.as_str()) {
            return Err(err(
                export.pos,
                "E_VISIBILITY",
                "imported module is not re-exportable in this linker profile",
            ));
        }
    }
    let local = module_lower::lower_with_manifest(own.tokens)?;
    let provider_names: BTreeSet<_> = providers.values().map(String::as_str).collect();
    let entry_modules: BTreeSet<_> = local.modules.iter().map(|m| m.name.as_str()).collect();
    // Identify entry-owned top-level functions before concatenation, then
    // reject cross-file free-function capture and ambient module authority.
    // `Imported.Class` type positions are resolved only after qualification;
    // this pre-parse just collects entry-owned functions, so fold each such
    // reference into one placeholder type name.
    let mut pre = Vec::with_capacity(local.tokens.len());
    let mut k = 0;
    while k < local.tokens.len() {
        let folds = matches!(&local.tokens[k].tok,
                Tok::Ident(n) if provider_names.contains(n.as_str()) || entry_imports.contains(n.as_str()))
            && (k == 0 || local.tokens[k - 1].tok != Tok::Dot)
            && local.tokens.get(k + 1).map(|t| &t.tok) == Some(&Tok::Dot)
            && matches!(local.tokens.get(k + 2).map(|t| &t.tok), Some(Tok::Ident(_)))
            && (local.tokens.get(k + 3).map(|t| &t.tok) != Some(&Tok::LParen)
                || (k > 0 && (word(&local.tokens, k - 1, "new") || word(&local.tokens, k - 1, "spawn"))));
        if folds {
            // A class may implement several, and names each of them once.
            let name = if in_parent_list(&local.tokens, k) { format!("ImportedLinkType{k}") } else { "ImportedLinkType".into() };
            k = push_imported_type(&mut pre, &local.tokens, k, name, &hdr.imports, &files);
        } else {
            pre.push(local.tokens[k].clone());
            k += 1;
        }
    }
    if hdr.imports.is_empty() && !borrow_export::enabled() && crate::typed_overflow_wasm_v1::division_handler(&pre) {
        return crate::compile_inner(root.source, Some(std::path::Path::new(entry_path)));
    }
    // Record and struct lowering rewrites declarations before the parser sees them.
    // Keep their source names for the file-local authority check.
    let entry_records: BTreeSet<String> = pre.windows(3)
        .filter_map(|tokens| match &tokens[2].tok {
            Tok::Ident(name) if word(tokens, 0, "define") && (word(tokens, 1, "record") || word(tokens, 1, "struct")) => Some(name.clone()),
            _ => None,
        })
        .collect();
    // These need no lowering, but they belong to their file in the same way.
    let entry_types: BTreeMap<String, bool> = entry_records.iter().map(|name| (name.clone(), false)).chain(pre.windows(3).filter_map(|tokens| match &tokens[2].tok {
        // `class` is no name, and more words than these can stand before it.
        Tok::Ident(name) if word(tokens, 1, "class") || ["enum", "trait", "interface", "actor"].iter().any(|kind| word(tokens, 1, kind))
            && ["define", "pub", "serial"].iter().any(|before| word(tokens, 0, before)) => Some((name.clone(), word(tokens, 1, "class"))),
        _ => None,
    })).collect();
    // The discovery parse must see the same concrete functions as the
    // compiler. Keep generated names out of cross-file visibility checks.
    let pre = if hdr.imports.is_empty() { crate::scalar_generic::lower(pre)? } else { pre };
    let pre = if hdr.imports.is_empty() && pre.windows(2)
        .any(|tokens| word(tokens, 0, "mtd") && tokens[1].tok == Tok::LParen) {
        let headers = crate::target_syntax::parse_target_declarations(&pre)?;
        crate::target_syntax::lower_class_receivers(&pre, &headers)?
    } else { pre };
    let pre = if entry_records.is_empty() { pre } else { crate::shape_lower::lower(pre)? };
    let root_parsed = parser::Parser::new(without_dyn(pre)).parse_program()?;
    let mut root_funcs = BTreeMap::new();
    for function in root_parsed.funcs {
        if !function.name.starts_with("__atto_internal_module_") {
            root_funcs.insert(function.name, ());
        }
    }
    let nothing = BTreeSet::new();
    for (path, unit) in &files {
        if states.get(*path) == Some(&2) {
            preflight_file_authority(path, unit.source, &provider_names, &entry_modules, &root_funcs, &entry_types,
                (*path != entry_path).then(|| joined.and_then(|names| names.get(*path)).unwrap_or(&nothing)))
                .map_err(|d| d.in_file(path))?;
        }
    }
    // Translate source-owned qualified module identities to deterministic
    // backend-safe aliases before lowering. This is an intermediate bridge;
    // future backends should directly consume typed linked IR instead.
    let mut identities = BTreeMap::new();
    let mut diagnostic_names = BTreeMap::new();
    for (&path, name) in &providers {
        let dep = files
            .get(path)
            .ok_or_else(|| err(Pos::default(), "E_UNBOUND", "module owner vanished during linking"))?;
        let owner_header = header(dep.source, path)?;
        let namespace = owner_header.namespace.unwrap_or_else(|| "_file".into());
        let key = crate::linked_symbols::QualifiedModuleId::new(dep.package, &namespace, path, name)?;
        let alias = key.internal_name();
        if diagnostic_names.insert(alias.clone(), name.as_str()).is_some() {
            return Err(err(
                Pos::default(),
                "E_SYMBOL_ID",
                "two distinct modules collide after qualified symbol mangling",
            ));
        }
        identities.insert(path, alias);
    }
    // Bindings are local to this source file. Resolve an import by its
    // validated provider path, including when multiple providers share a leaf.
    let file_aliases = |path: &str, file_header: &Header| -> R<BTreeMap<String, String>> {
        let mut map = BTreeMap::new();
        if let Some(name) = providers.get(path) {
            map.insert(name.clone(), identities[path].clone());
        }
        for imp in &file_header.imports {
            let internal = identities.get(imp.path.as_str()).ok_or_else(|| {
                err(imp.pos, "E_INTERNAL", "validated import has no linked provider identity")
            })?;
            if map.insert(imp.local.clone(), internal.clone()).is_some() {
                return Err(err(imp.pos, "E_DUPLICATE", "module binding collides with an owned or imported identity"));
            }
        }
        Ok(map)
    };
    let capture = borrow_export::enabled();
    let mut origins = LinkedOrigins::new();
    let mut end_line = 0u32;
    let mut pieces: Vec<String> = Vec::with_capacity(ordered.len() + 1);
    let mut places = Vec::with_capacity(ordered.len() + 1);
    let mut push_piece = |piece: String, unit: &LinkUnit<'_>, unit_id: usize| -> R<()> {
        places.push((piece.bytes().filter(|b| *b == b'\n').count() as u32 + 1, unit.path.to_owned(), unit.source.to_owned()));
        if capture {
            let sha256 = match original_digests {
                Some(digests) if unit.path != BUILTIN_ALIGNED_PATH => {
                    digests.get(unit.path).cloned().ok_or_else(|| {
                        err(Pos::default(), "E_INTERNAL", "linked unit lacks original source digest")
                    })?
                }
                _ => crate::sha256::hex_digest(unit.source.as_bytes()),
            };
            end_line += 1 + piece.bytes().filter(|b| *b == b'\n').count() as u32;
            origins.push((end_line, Arc::new(SourceOrigin {
                path: unit.path.to_string(), sha256, unit_id,
            })));
        }
        pieces.push(piece);
        Ok(())
    };
    let mut scopes = Vec::new();
    for (index, (path, data)) in ordered.into_iter().enumerate() {
        let unit = files
            .get(path.as_str())
            .ok_or_else(|| err(Pos::default(), "E_UNBOUND", "linked unit vanished"))?;
        let file_header = header_bound(unit.source, path.as_str(), &files)?;
        let map = file_aliases(&path, &file_header)?;
        let piece = qualify_bound_modules(&data, &map)?;
        scopes.push(ExtensionScope { path, header: file_header, declared: linked_extensions(&piece)? });
        push_piece(piece, unit, index + 2)?;
    }
    let piece = qualify_bound_modules(&hdr.body, &file_aliases(entry_path, &hdr)?)?;
    scopes.push(ExtensionScope { path: entry_path.to_owned(), header: hdr.clone(), declared: linked_extensions(&piece)? });
    push_piece(piece, root, 1)?;
    let activations = extension_activations(&scopes, &identities)?;
    let uses_extensions = scopes.iter().any(|s| !s.declared.is_empty());
    let linked = pieces.join("\n");
    if linked.len() > crate::SOURCE_CAP {
        return Err(err(
            Pos::default(),
            "E_SOURCE_LIMIT",
            "linked guest source exceeds browser source limit",
        ));
    }
    let _entry_namespace = hdr.namespace;
    let compiled = if capture {
        crate::library::expand(&linked).and_then(|expanded| {
            // The segment map is valid only for the linked source itself.
            if expanded != linked { origins.clear(); }
            borrow_export::with_linked_origins(origins, || if uses_extensions {
                compile_with_extensions(&expanded, activations)
            } else { crate::compile_inner(&expanded, None) })
        })
    } else if uses_extensions {
        crate::library::expand(&linked).and_then(|expanded| compile_with_extensions(&expanded, activations))
    } else { crate::compile(&linked) };
    compiled.map_err(|mut diagnostic| {
        original_place(&mut diagnostic, &linked, &places);
        diagnostic.message = demangle_linked_names(&diagnostic.message, &diagnostic_names);
        diagnostic
    })
}

/// Turn a position in the linked text into one in the file that holds it.
/// `places` lists each piece: its line count, its file and that file's text.
pub(crate) fn original_place(diagnostic: &mut Diagnostic, linked: &str, places: &[(u32, String, String)]) {
    if diagnostic.file.is_some() || diagnostic.pos.line == 0 { return; }
    let mut line = diagnostic.pos.line;
    for (count, file, source) in places {
        if line > *count { line -= count; continue; }
        // `imported_module` puts a namespace's body inside a module, one line down.
        let added = (*count).saturating_sub(source.bytes().filter(|b| *b == b'\n').count() as u32 + 1).min(1);
        let Some(line) = line.checked_sub(added).filter(|line| *line > 0) else { break };
        let text = |source: &str, line: u32| source.split('\n').nth(line as usize - 1).unwrap_or_default().to_owned();
        let col = same_token(&text(linked, diagnostic.pos.line), diagnostic.pos.col, &text(source, line));
        diagnostic.pos = Pos { line, col };
        diagnostic.file = Some(file.as_str().into());
        return;
    }
}

/// The column in `original` of the word at `col` of `linked`. Linking changes
/// only the names of modules in a line, so the word is the same one among its
/// equals. A word that linking itself wrote has no equal: then the line's start.
fn same_token(linked: &str, col: u32, original: &str) -> u32 {
    let words = |line: &str| -> Vec<(u32, String)> {
        lexer::lex(line).map(|tokens| tokens.into_iter().map(|t| (t.pos.col, format!("{:?}", t.tok))).collect()).unwrap_or_default()
    };
    let found = words(linked);
    let first = || original.chars().take_while(|c| c.is_whitespace()).count() as u32 + 1;
    let Some(at) = found.iter().position(|(c, _)| *c == col) else {
        // Not a word of a complete line, as inside a string over several lines.
        return if linked == original { col } else { first() };
    };
    let before = found[..at].iter().filter(|(_, word)| *word == found[at].1).count();
    words(original).into_iter().filter(|(_, word)| *word == found[at].1).nth(before).map_or_else(first, |(c, _)| c)
}

/// Generated extension names and activation records exist only as tokens.
fn compile_with_extensions(linked: &str, activations: Vec<Token>) -> R<Vec<u8>> {
    // The pieces were lexed on their own before; only the linked source counts.
    crate::attributes::begin();
    let mut tokens = lexer::lex(linked)?;
    // Each file already proved that its extensions are file-level.
    crate::extension_methods::lower(&mut tokens)?;
    let eof = tokens.iter().rposition(|t| t.tok == Tok::Eof).unwrap_or(tokens.len());
    tokens.splice(eof..eof, activations);
    crate::compile_prelexed(tokens, None)
}

/// Rewrite flattened `__atto_internal_module_<n>_<owner>_<m>_<member>` names
/// in a diagnostic back to the user's `Module.member` spelling.
fn demangle_linked_names(message: &str, owners: &BTreeMap<String, &str>) -> String {
    const PREFIX: &str = "__atto_internal_module_";
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find(PREFIX) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + PREFIX.len()..];
        let parsed = (|| {
            let (owner_len, after) = tail.split_once('_')?;
            let owner_len: usize = owner_len.parse().ok()?;
            let owner = after.get(..owner_len)?;
            let after = after.get(owner_len..)?.strip_prefix('_')?;
            let (member_len, after) = after.split_once('_')?;
            let member_len: usize = member_len.parse().ok()?;
            let member = after.get(..member_len)?;
            let consumed = tail.len() - after.len() + member_len;
            Some((owner, member, consumed))
        })();
        match parsed {
            Some((owner, member, consumed)) => {
                out.push_str(owners.get(owner).copied().unwrap_or(owner));
                out.push('.');
                out.push_str(member);
                rest = &tail[consumed..];
            }
            None => {
                out.push_str(PREFIX);
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    // Only exact generated identities are demangled, never arbitrary prefixes.
    for (alias, name) in owners { out = out.replace(alias.as_str(), name); }
    crate::extension_methods::written_names(&out)
}

/// Interface and source identity of one unit in a linked package graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitInterface {
    pub path: String,
    pub package: String,
    /// Declared namespace, or the folder-derived default.
    pub namespace: String,
    pub source_digest: String,
    /// Digest of the unit with every callable body removed: what importers see.
    pub interface_digest: String,
    /// Canonical paths this unit imports.
    pub imports: Vec<String>,
}

impl UnitInterface {
    /// `package#namespace`, the unit of re-checking.
    pub fn namespace_key(&self) -> String {
        format!("{}#{}", self.package, self.namespace)
    }
}

/// Re-check plan for an edited package graph (namespace/package incremental
/// model, atto-spec language/stdlib-parity-and-runtime-integration-v2.md §4).
#[derive(Clone, Debug, Default)]
pub struct RecheckPlan {
    /// `package#namespace` groups that must be type-checked again.
    pub namespaces: std::collections::BTreeSet<String>,
    /// Interface digest per namespace and per package after the edit.
    pub namespace_interfaces: BTreeMap<String, String>,
    pub package_interfaces: BTreeMap<String, String>,
}

/// Source and interface digests for every supplied unit.
pub fn unit_interfaces(units: &[LinkUnit<'_>]) -> R<Vec<UnitInterface>> {
    let mut out = Vec::with_capacity(units.len());
    for unit in units {
        let hdr = header(unit.source, unit.path)?;
        out.push(UnitInterface {
            path: unit.path.to_string(),
            package: unit.package.to_string(),
            namespace: hdr.namespace.clone().unwrap_or_else(|| "_file".into()),
            source_digest: crate::sha256::hex_digest(unit.source.as_bytes()),
            interface_digest: crate::sha256::hex_digest(interface_text(unit.source)?.as_bytes()),
            imports: hdr.imports.iter().map(|imp| imp.path.clone()).collect(),
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Token text with every brace-delimited block (callable bodies) elided:
/// declarations, signatures, fields and exports remain.
fn interface_text(source: &str) -> R<String> {
    let tokens = lexer::lex(source)?;
    let mut out = String::new();
    let mut depth = 0usize;
    for token in &tokens {
        if token.tok == Tok::LBrace {
            depth += 1;
            continue;
        }
        if token.tok == Tok::RBrace && depth > 0 {
            depth -= 1;
            continue;
        }
        if depth == 0 && token.tok != Tok::Eof {
            out.push_str(&format!("{:?} ", token.tok));
        }
    }
    Ok(out)
}

fn group_digest(rows: impl Iterator<Item = String>) -> String {
    let mut text = String::new();
    for row in rows {
        text.push_str(&row);
        text.push('\n');
    }
    crate::sha256::hex_digest(text.as_bytes())
}

/// What an edit must re-check: namespaces with a changed source, plus,
/// transitively, namespaces importing a unit whose interface digest changed.
/// Other namespaces and packages keep their previous results.
pub fn plan_recheck(previous: &[UnitInterface], current: &[UnitInterface]) -> RecheckPlan {
    let before: BTreeMap<&str, &UnitInterface> = previous.iter().map(|u| (u.path.as_str(), u)).collect();
    let mut changed_interface: std::collections::BTreeSet<&str> = Default::default();
    let mut recheck: std::collections::BTreeSet<&str> = Default::default();
    for unit in current {
        match before.get(unit.path.as_str()) {
            Some(old) if old.source_digest == unit.source_digest => {}
            Some(old) => {
                recheck.insert(&unit.path);
                if old.interface_digest != unit.interface_digest {
                    changed_interface.insert(&unit.path);
                }
            }
            None => {
                recheck.insert(&unit.path);
                changed_interface.insert(&unit.path);
            }
        }
    }
    // Propagate interface changes to importers until nothing new changes.
    let mut frontier: Vec<&str> = changed_interface.iter().copied().collect();
    while let Some(path) = frontier.pop() {
        for importer in current.iter().filter(|u| u.imports.iter().any(|p| p == path)) {
            recheck.insert(&importer.path);
        }
    }
    let mut plan = RecheckPlan::default();
    for unit in current {
        if recheck.contains(unit.path.as_str()) {
            plan.namespaces.insert(unit.namespace_key());
        }
    }
    let mut by_namespace: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for unit in current {
        by_namespace.entry(unit.namespace_key()).or_default()
            .push(format!("{}={}", unit.path, unit.interface_digest));
    }
    for (key, rows) in &by_namespace {
        plan.namespace_interfaces.insert(key.clone(), group_digest(rows.iter().cloned()));
    }
    let mut by_package: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, digest) in &plan.namespace_interfaces {
        let package = key.split_once('#').map(|(p, _)| p).unwrap_or(key).to_string();
        by_package.entry(package).or_default().push(format!("{key}={digest}"));
    }
    for (package, rows) in by_package {
        plan.package_interfaces.insert(package, group_digest(rows.into_iter()));
    }
    plan
}

/// Per-unit front-end reuse (incremental-compilation-unit-boundaries-v1,
/// slice 2). Every linked unit was lexed for its header, and its body lexed
/// again, at many independent call sites per build, and again on every build
/// of an edit loop. Both are pure functions of their exact inputs, so they
/// are memoized by full content: the key is the complete source/body text
/// plus the unit path (namespace normalization reads the path), never a
/// digest alone, so a hit is byte-identical by construction. Only successful
/// results are kept; failures re-run and re-report with their exact
/// diagnostic. The memo is thread-local and bounded by entries and retained
/// bytes; eviction clears it (correct, merely cold), keeping no LRU state.
pub(crate) mod unit_memo {
    use super::{Header, R};
    use crate::lexer::{self, Token};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    const MAX_ENTRIES: usize = 512;
    const MAX_BYTES: usize = 32 << 20;

    #[derive(Default)]
    struct Memo {
        headers: HashMap<(String, String), Header>,
        bodies: HashMap<String, Vec<Token>>,
        modules: HashMap<(String, String), (String, bool)>,
        bytes: usize,
        /// What `#[cfg(...)]` read when these entries were made.
        config: crate::build_config::BuildConfig,
    }

    /// Whether the memo is used. Forgets the entries of another build configuration.
    fn usable() -> bool {
        if !ENABLED.with(Cell::get) { return false; }
        let config = crate::build_config::current();
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            if m.config != config { *m = Memo { config, ..Memo::default() }; }
        });
        true
    }

    thread_local! {
        static MEMO: RefCell<Memo> = RefCell::new(Memo::default());
        static MODULE_MISSES: Cell<u64> = const { Cell::new(0) };
        static HEADER_MISSES: Cell<u64> = const { Cell::new(0) };
        static BODY_MISSES: Cell<u64> = const { Cell::new(0) };
        static ENABLED: Cell<bool> = const { Cell::new(true) };
    }

    fn admit(m: &mut Memo, bytes: usize) -> bool {
        if bytes > MAX_BYTES / 4 { return false; }
        if m.headers.len() + m.bodies.len() + m.modules.len() >= MAX_ENTRIES || m.bytes + bytes > MAX_BYTES {
            *m = Memo { config: std::mem::take(&mut m.config), ..Memo::default() };
        }
        m.bytes += bytes;
        true
    }

    pub(super) fn header(source: &str, file: &str, compute: fn(&str, &str) -> R<Header>) -> R<Header> {
        if !usable() { return compute(source, file); }
        let key = (file.to_owned(), source.to_owned());
        if let Some(h) = MEMO.with(|m| m.borrow().headers.get(&key).cloned()) {
            return Ok(h);
        }
        HEADER_MISSES.with(|c| c.set(c.get() + 1));
        let h = compute(source, file)?;
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            if admit(&mut m, 2 * source.len() + file.len()) { m.headers.insert(key, h.clone()); }
        });
        Ok(h)
    }

    pub(super) fn module_key(body: &str, name: &str) -> Option<(String, String)> {
        (usable() && body.len() + name.len() <= MAX_BYTES / 4)
            .then(|| (body.to_owned(), name.to_owned()))
    }

    pub(super) fn module(body: &str, name: &str) -> Option<(String, bool)> {
        let key = module_key(body, name)?;
        let hit = MEMO.with(|m| m.borrow().modules.get(&key).cloned());
        if hit.is_none() {
            MODULE_MISSES.with(|c| c.set(c.get() + 1));
        }
        hit
    }

    pub(super) fn remember_module(key: (String, String), source: &str, public: bool) {
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            if admit(&mut m, key.0.len() + key.1.len() + source.len()) {
                m.modules.insert(key, (source.to_owned(), public));
            }
        });
    }

    /// Source-local import cache misses on this thread, excluding bypasses.
    pub fn module_misses() -> u64 {
        MODULE_MISSES.with(Cell::get)
    }

    pub(super) fn lex_body(body: &str) -> R<Vec<Token>> {
        if !usable() { return lexer::lex(body); }
        if let Some(t) = MEMO.with(|m| m.borrow().bodies.get(body).cloned()) {
            return Ok(t);
        }
        BODY_MISSES.with(|c| c.set(c.get() + 1));
        let t = lexer::lex(body)?;
        MEMO.with(|m| {
            let mut m = m.borrow_mut();
            if admit(&mut m, 8 * body.len()) { m.bodies.insert(body.to_owned(), t.clone()); }
        });
        Ok(t)
    }

    /// (header computations, body lexes) actually performed on this thread.
    pub fn misses() -> (u64, u64) {
        (HEADER_MISSES.with(Cell::get), BODY_MISSES.with(Cell::get))
    }

    /// Clean-build mode for equivalence checks: bypass and drop the memo.
    pub fn set_enabled(on: bool) {
        ENABLED.with(|e| e.set(on));
        MEMO.with(|m| *m.borrow_mut() = Memo::default());
    }
}

/// Public observation of per-unit front-end reuse (tests, `--explain-rebuild`).
pub use unit_memo::module_misses as unit_module_misses;
pub use unit_memo::{misses as unit_frontend_misses, set_enabled as set_unit_frontend_memo};
