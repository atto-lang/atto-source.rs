//! Files of one namespace see each other's top-level declarations.
//!
//! Rules: atto-spec decisions/2026-12-31-folder-namespaces.md and
//! decisions/2026-12-31-same-namespace-access.md.
//!
//! A program is first compiled from the files that it imports. Only when that
//! fails does the package resolver look for other files of the same namespaces
//! and call `join`. So a program that needs no other file never reads one.
//!
//! `join` checks every name against the file that declares it, and then writes
//! the files of each namespace as one linked unit. The linker needs no second
//! notion of visibility for that: inside a unit every name is in scope.
use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{Diagnostic, Pos};
use crate::import_v2::Kind;
use crate::lexer::{self, Tok, Token};
use crate::linker::{self, Import};
use crate::namespace::{self, NamespaceModeV2};
use crate::package_graph::{self, PackageGraph};

type R<T> = Result<T, Diagnostic>;

fn err(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}
fn text(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) { Some(Tok::Ident(s)) => Some(s), _ => None }
}
fn is(t: &[Token], i: usize, tok: &Tok) -> bool { t.get(i).is_some_and(|t| t.tok == *tok) }
/// A name that stands by itself, not a member of something.
fn bare(t: &[Token], i: usize) -> bool { i == 0 || !is(t, i - 1, &Tok::Dot) }

/// The namespace of a file: its package and dotted name, which is empty for the
/// package's default namespace. `None` is a scope of the file's own.
pub(crate) type Scope = Option<(String, String)>;

pub(crate) fn scope(path: &str, source: &str, graph: &PackageGraph) -> R<Scope> {
    let (owner, file) = graph.owner(path);
    let manifest = &owner.manifest;
    // The older project manifest knows no folder namespaces.
    if manifest.is_project_v1() { return Ok(None); }
    let tokens = lexer::lex(source)?;
    let header = text(&tokens, 0) == Some("use");
    let name = if header && text(&tokens, 1) == Some("default") && is(&tokens, 3, &Tok::Semi) {
        String::new()
    } else if header && text(&tokens, 1) != Some("folder") {
        match namespace::resolve_mode_v2(&tokens, Some(std::path::Path::new(file)))? {
            NamespaceModeV2::Named(names) => names.join("."),
            _ => return Ok(None),
        }
    } else if !header && manifest.namespace_entries().any(|(key, entry)| key == "default" && entry == file) {
        String::new()
    } else {
        file.rsplit_once('/').map_or(String::new(), |(folder, _)| folder.replace('/', ".").replace('-', "_"))
    };
    Ok(Some((manifest.name.clone(), name)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access { Public, Shared, Internal }

#[derive(Clone, Debug)]
struct Decl {
    /// The whole name; only a module's may hold dots.
    name: String,
    kind: String,
    access: Access,
    /// Token of the name, and of its visibility when there is one.
    at: usize,
    public_at: Option<usize>,
    internal_at: Option<usize>,
    /// The types of a function's parameters, as written.
    params: String,
    /// Written by the linker for an `import const`.
    imported: bool,
}

impl Decl {
    fn first(&self) -> &str { self.name.split('.').next().unwrap_or(&self.name) }
}

const NAMED: [&str; 10] = ["class", "record", "struct", "enum", "interface", "trait", "actor", "type", "module", "state"];

/// The top-level declarations of a file, without checking them: the compiler
/// has the last word about what is well formed.
fn declarations(t: &[Token]) -> Vec<Decl> {
    let mut out = Vec::new();
    let (mut i, mut depth) = (0usize, 0usize);
    // The first token of the declaration that is being read.
    let mut head = 0;
    // In the body of a function that is not in braces.
    let mut loose = false;
    while i < t.len() {
        match &t[i].tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => { depth = depth.saturating_sub(1); if depth == 0 { head = i + 1; } }
            Tok::Semi if depth == 0 => head = i + 1,
            // An actor inside a spawn expression declares no name.
            Tok::Ident(word) if depth == 0 && word == "actor" && crate::module_names::spawned(t, i) => {}
            Tok::Ident(word) if depth == 0 => {
                let function = matches!(word.as_str(), "fnc" | "routine");
                let named = NAMED.contains(&word.as_str());
                let constant = word == "const" && !loose;
                let name_at = if constant {
                    // `const Type name = …` or `const Type name as …`
                    (i + 1..t.len()).find(|&at| matches!(t[at].tok, Tok::Assign | Tok::Semi) || text(t, at) == Some("as")).map_or(t.len(), |at| at - 1)
                } else if function && is(t, i + 1, &Tok::Star) && text(t, i + 2) == Some("gen") {
                    i + 3
                } else if word == "state" && text(t, i + 1) == Some("container") {
                    i + 2
                } else {
                    i + 1
                };
                let Some(name) = text(t, name_at).filter(|_| function || named || constant) else { i += 1; continue };
                // `fnc string.shout()` is an extension method, not a name.
                if function && is(t, name_at + 1, &Tok::Dot) { i += 2; continue; }
                let modifiers = head..i;
                let has = |what: &str| modifiers.clone().find(|&at| text(t, at) == Some(what));
                let public_at = has("pub");
                let scoped = public_at.is_some_and(|at| is(t, at + 1, &Tok::LBracket));
                let internal_at = has("internal");
                // A name that `import const` binds belongs to its file.
                let imported = constant && text(t, i + 1) == Some(linker::CONSTANT_IMPORT);
                let access = if internal_at.is_some() || imported { Access::Internal }
                    else if public_at.is_some() && !scoped { Access::Public }
                    else { Access::Shared };
                let (mut full, mut end) = (name.to_owned(), name_at + 1);
                while word == "module" && is(t, end, &Tok::Dot) {
                    let Some(part) = text(t, end + 1) else { break };
                    full = format!("{full}.{part}");
                    end += 2;
                }
                out.push(Decl { name: full, kind: word.clone(), access, at: name_at, public_at, internal_at,
                    params: if function { parameter_types(t, end) } else { String::new() }, imported });
                i = end;
                if function { loose = !braced_body(t, i); }
                if named { i = skip_body(t, i, word); head = i; }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// A file that declares a type, a module or a constant, or imports one by its kind.
pub(crate) fn names_types(source: &str) -> bool {
    lexer::lex(source).is_ok_and(|t| declarations(&t).iter().any(|d| d.kind == "const" || NAMED.contains(&d.kind.as_str()))
        || (1..t.len()).any(|i| text(&t, i) == Some("const") && text(&t, i - 1) == Some("import")))
}

/// The body of the function whose parameters start at `i` is `{ … }`.
fn braced_body(t: &[Token], i: usize) -> bool {
    (i..t.len()).find(|&at| matches!(t[at].tok, Tok::LBrace | Tok::Semi | Tok::ColonColon) || text(t, at) == Some("end"))
        .is_some_and(|at| is(t, at, &Tok::LBrace))
}

/// Where the file marks a declaration of its own `internal`, and its name.
pub(crate) fn internal_marks(t: &[Token]) -> BTreeMap<usize, String> {
    declarations(t).into_iter().filter_map(|d| Some((d.internal_at?, d.name))).collect()
}

/// Past the body of a type or module: `as … end`, `{ … }`, or up to a semicolon.
fn skip_body(t: &[Token], mut i: usize, kind: &str) -> usize {
    let alias = kind == "type";
    // `actor Echo receive(…) … end` has neither `as` nor braces.
    if kind == "actor" { i = crate::module_names::actor_contract_end(t, i); }
    while kind != "actor" && i < t.len() && !is(t, i, &Tok::LBrace) && !is(t, i, &Tok::Semi) && !is(t, i, &Tok::ColonColon)
        && text(t, i) != Some("as") { i += 1; }
    if is(t, i, &Tok::Semi) { return i + 1; }
    let braced = is(t, i, &Tok::LBrace);
    let mut depth = 0usize;
    while i < t.len() {
        // A type in a module has an `end` of its own.
        if kind == "module" && depth == 0 && matches!(text(t, i), Some("define" | "pub" | "serial")) {
            let next = if is(t, i + 1, &Tok::LBracket) { i + 4 } else { i + 1 }; // after `pub[pkg]`
            if let Some(inner) = text(t, next).filter(|word| NAMED.contains(word)) {
                i = skip_body(t, next + 1 + usize::from(inner == "actor"), inner);
                continue;
            }
        }
        match t[i].tok {
            Tok::LBrace => depth += 1,
            Tok::RBrace => { depth = depth.saturating_sub(1); if braced && depth == 0 { return i + 1; } }
            Tok::Semi if alias && depth == 0 => return i + 1,
            _ if depth == 0 && !alias && text(t, i) == Some("end") => return i + 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Every `pub[pkg]` on a declaration of this file or on a member of one of its
/// modules: the token of `pub`, the name as an importer writes it, and whether
/// it is a member. Fields of classes have their own rules.
fn package_marks(t: &[Token]) -> Vec<(usize, String, bool)> {
    let mut out = Vec::new();
    for decl in declarations(t) {
        let marked = |d: &Decl, from: usize| d.public_at.map(|at| from + at).filter(|&at| is(t, at + 1, &Tok::LBracket)
            && text(t, at + 2) == Some("pkg") && is(t, at + 3, &Tok::RBracket)
            // `export pub[pkg] module M;` is a line of its own, which the linker checks.
            && (at == 0 || !matches!(text(t, at - 1), Some("export" | "pub")))
            // A second visibility is an error, which a later step reports.
            && !matches!(text(t, at + 4), Some("internal" | "external" | "pub")));
        if let Some(at) = marked(&decl, 0) { out.push((at, decl.name.clone(), false)); }
        if decl.kind != "module" { continue; }
        let end = skip_body(t, decl.at, &decl.kind);
        let Some(from) = (decl.at..end).find(|&i| is(t, i, &Tok::LBrace) || text(t, i) == Some("as")) else { continue };
        for member in declarations(&t[from + 1..end.saturating_sub(1).max(from + 1)]) {
            if let Some(at) = marked(&member, from + 1) { out.push((at, format!("{}.{}", decl.name, member.name), true)); }
        }
    }
    out
}

/// A file by itself has no package around it: `pub[pkg]` says nothing there,
/// except that the rest of the file can use a member of a module.
pub(crate) fn without_package_marks(mut t: Vec<Token>) -> Vec<Token> {
    if !(0..t.len()).any(|i| text(&t, i) == Some("pkg")) { return t; }
    for (at, _, member) in package_marks(&t).into_iter().rev() { t.drain(at + usize::from(member)..at + 4); }
    t
}

/// The same files with `pub[pkg]` written as what it means inside its package
/// (atto-spec decisions/2026-12-31-module-import-visibility.md), after a check
/// of every import by another package. Positions stay as they are.
pub(crate) fn open_package_marks(files: &BTreeMap<String, String>, entry: &str, graph: &PackageGraph) -> R<BTreeMap<String, String>> {
    let mut out = files.clone();
    let mut marked: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (path, source) in files.iter().filter(|(_, source)| source.contains("pkg")) {
        // Every other step reports a file that cannot be read.
        let Ok(t) = lexer::lex(source) else { continue };
        let at = offsets(source, &t);
        for (pub_at, name, member) in package_marks(&t) {
            let (start, end) = (at[pub_at], at[pub_at + 3] + 1);
            // The program's own file must not export it from the program.
            let keep = if path == entry && !member { "" } else { "pub" };
            if let Some(text) = out.get_mut(path) { text.replace_range(start..end, &format!("{keep:0$}", end - start)); }
            marked.entry(path).or_default().insert(name);
        }
    }
    if marked.is_empty() { return Ok(out); }
    let package = |path: &str| graph.owner(path).0.manifest.name.as_str();
    for (path, source) in files {
        let Ok(header) = linker::header(source, path) else { continue };
        let allowed = |target: &str, name: &str, pos: Pos| match marked.get(target) {
            Some(names) if package(target) != package(path) && names.contains(name) => Err(err(pos, "E_PRIVATE", format!(
                "'{name}' in '{}/{}' is pub[pkg]: only files of its own package can use it", package(target), graph.owner(target).1)).in_file(path)),
            _ => Ok(()),
        };
        for (target, name, _, pos) in &header.selected { allowed(target, name, *pos)?; }
        for (target, name, pos) in &header.braced { allowed(target, name, *pos)?; }
        let Ok(t) = lexer::lex(&header.body) else { continue };
        for import in &header.imports {
            if !marked.contains_key(import.path.as_str()) { continue; }
            if !import.namespace { allowed(&import.path, &import.name, import.pos)?; }
            for (at, count) in qualified(&t, &import.local) {
                let mut name = if import.namespace { String::new() } else { import.name.clone() };
                let mut next = at + count + 1;
                while let Some(part) = text(&t, next) {
                    if !name.is_empty() { name.push('.'); }
                    name.push_str(part);
                    allowed(&import.path, &name, t[at].pos)?;
                    if !is(&t, next + 1, &Tok::Dot) { break; }
                    next += 2;
                }
            }
        }
    }
    Ok(out)
}

/// Two functions of one name clash when these are equal.
fn parameter_types(t: &[Token], mut i: usize) -> String {
    let mut depth = 0i32;
    while i < t.len() && !is(t, i, &Tok::LParen) { i += 1; }
    let (mut out, mut one) = (Vec::new(), Vec::new());
    for token in &t[(i + 1).min(t.len())..] {
        let level = depth;
        match token.tok {
            Tok::LParen | Tok::Lt | Tok::LBracket | Tok::LBrace => depth += 1,
            Tok::RParen if depth == 0 => break,
            Tok::RParen | Tok::Gt | Tok::RBracket | Tok::RBrace => depth -= 1,
            _ => {}
        }
        if level == 0 && token.tok == Tok::Comma { out.push(one_type(&one)); one.clear(); } else { one.push(token); }
    }
    if !one.is_empty() { out.push(one_type(&one)); }
    out.join(",")
}

fn one_type(parameter: &[&Token]) -> String {
    let end = parameter.iter().position(|t| t.tok == Tok::Assign).unwrap_or(parameter.len());
    let parameter = &parameter[..end];
    let typed = match parameter.iter().position(|t| t.tok == Tok::Colon) {
        Some(colon) => &parameter[colon + 1..],
        None => &parameter[..parameter.len().saturating_sub(1)],
    };
    typed.iter().filter(|t| !matches!(&t.tok, Tok::Ident(s) if s == "mut"))
        .map(|t| match &t.tok { Tok::Ident(s) => s.clone(), other => format!("{other:?}") }).collect::<Vec<_>>().join(" ")
}

/// What one file offers and needs.
struct File {
    scope: Scope,
    header: linker::Header,
    tokens: Vec<Token>,
    decls: Vec<Decl>,
}

impl File {
    fn read(path: &str, source: &str, graph: &PackageGraph) -> R<Self> {
        let here = |d: Diagnostic| d.in_file(path);
        let header = linker::header(source, path)?;
        let tokens = lexer::lex(&header.body).map_err(here)?;
        let decls = declarations(&tokens);
        Ok(Self { scope: scope(path, source, graph).map_err(here)?, header, tokens, decls })
    }
    fn declares(&self, name: &str) -> bool { self.decls.iter().any(|d| d.first() == name) }
    /// The linker takes a file that holds one module as it is.
    fn only_a_module(&self) -> bool {
        matches!(&self.decls[..], [one] if one.kind == "module")
    }
    /// Names that other files of the namespace can use. `main` is the program's.
    fn shared(&self) -> impl Iterator<Item = &Decl> {
        self.decls.iter().filter(|d| d.access != Access::Internal && d.name != "main")
    }
    fn offers(&self) -> BTreeSet<&str> { self.shared().map(Decl::first).collect() }
    /// Names that this file neither declares nor imports. Locals and words of
    /// the language are among them: nothing declares those.
    fn open_names(&self) -> BTreeSet<&str> {
        let bound: BTreeSet<&str> = self.header.imports.iter().filter_map(|i| i.local.split('.').next())
            .chain(self.decls.iter().map(Decl::first)).collect();
        (0..self.tokens.len()).filter(|&i| bare(&self.tokens, i)).filter_map(|i| text(&self.tokens, i))
            .filter(|name| !bound.contains(name)).collect()
    }
    /// Uses names of `other` without an import.
    fn needs(&self, other: &File) -> bool { !self.open_names().is_disjoint(&other.offers()) }
}

/// What a file adds to its namespace, and what it takes from it.
pub(crate) struct Names { scope: Scope, offered: BTreeSet<String>, open: BTreeSet<String> }

impl Names {
    pub(crate) fn read(path: &str, source: &str, graph: &PackageGraph) -> R<Self> {
        let file = File::read(path, source, graph)?;
        let owned = |names: BTreeSet<&str>| names.into_iter().map(str::to_owned).collect();
        Ok(Self { offered: owned(file.offers()), open: owned(file.open_names()), scope: file.scope })
    }
    /// Whether this file uses a name of `other` without an import.
    pub(crate) fn need(&self, other: &Names) -> bool {
        self.scope.is_some() && self.scope == other.scope && !self.open.is_disjoint(&other.offered)
    }
}

/// A namespace holds a name once. Functions may differ in their parameters, and
/// an `internal` name belongs to its file.
pub(crate) fn check_names(files: &BTreeMap<String, String>, graph: &PackageGraph) -> R<()> {
    let mut seen: BTreeMap<(Scope, String), Vec<(String, Decl)>> = BTreeMap::new();
    for (path, source) in files {
        // Every other step reports a file that cannot be read.
        let Ok(file) = File::read(path, source, graph) else { continue };
        if file.scope.is_none() { continue; }
        for decl in file.decls.iter().filter(|d| !d.imported) {
            let others = seen.entry((file.scope.clone(), decl.name.clone())).or_default();
            let clash = others.iter().find(|(other, d)| other != path
                && !(d.access == Access::Internal && decl.access == Access::Internal)
                && (d.params == decl.params || d.kind != decl.kind || !matches!(d.kind.as_str(), "fnc" | "routine")));
            if let Some((other, _)) = clash {
                return Err(err(file.tokens[decl.at].pos, "E_DUPLICATE", format!(
                    "'{}' is also declared in '{other}', which is in the same namespace. Rename one, mark it internal, or start a file with 'use file namespace;'",
                    decl.name)).in_file(path));
            }
            others.push((path.clone(), decl.clone()));
        }
    }
    Ok(())
}

/// One file declares one extension method of a name. An extension may not
/// target a type of its own namespace, also when the type
/// comes from another file by an import (atto-spec extension-methods-v1, D2).
pub(crate) fn check_extension_owners(files: &BTreeMap<String, String>, graph: &PackageGraph) -> R<()> {
    for (path, source) in files {
        // Every other step reports a file that cannot be read.
        let Ok(file) = File::read(path, source, graph) else { continue };
        // Joining files tells equal names apart, so look at the file as written.
        let mut extensions = BTreeSet::new();
        for (at, token) in file.tokens.iter().enumerate() {
            if !crate::extension_methods::is_header_name(&file.tokens, at) { continue; }
            let name = text(&file.tokens, at).unwrap_or_default();
            if !extensions.insert(name) {
                return Err(err(token.pos, "E_DUPLICATE", format!("this file already declares an extension method named '{name}'")).in_file(path));
            }
        }
        if file.scope.is_none() { continue; }
        for import in &file.header.imports {
            let Some(target) = files.get(&import.path) else { continue };
            if scope(&import.path, target, graph).ok() != Some(file.scope.clone()) { continue; }
            for (at, count) in qualified(&file.tokens, &import.local) {
                if !crate::extension_methods::is_receiver(&file.tokens, at) { continue; }
                let name = text(&file.tokens, at + count + 1).unwrap_or_default();
                return Err(err(file.tokens[at].pos, "E_EXTENSION_OWNED", format!(
                    "'{name}' is declared in '{}', which is in the same namespace; declare an ordinary 'mtd ({name} self)' method",
                    import.path)).in_file(path));
            }
        }
    }
    Ok(())
}

/// The program with one unit for the files of each namespace.
pub(crate) struct Joined {
    pub(crate) files: BTreeMap<String, String>,
    /// Names of the entry's unit that a file of another namespace imports.
    pub(crate) entry_names: BTreeMap<String, BTreeSet<String>>,
    entry: String,
    units: BTreeMap<String, Parts>,
    /// Internal names that had to be told apart: new name, name as written.
    renamed: Vec<(String, String)>,
}

/// Where the text of a unit comes from.
struct Parts {
    /// Imports on the first line: first column, file, position there.
    imports: Vec<(u32, String, Pos)>,
    /// Lines, file and text, in order; the first line of the unit is not here.
    bodies: Vec<(u32, String, String)>,
}

impl Joined {
    /// Turn a place in a joined unit into the one in the file that was written.
    pub(crate) fn original(&self, mut d: Diagnostic) -> Diagnostic {
        for (new, old) in &self.renamed {
            if d.message.contains(new.as_str()) { d.message = d.message.replace(new.as_str(), old); }
        }
        // An error without a file is in the entry's unit.
        let file = d.file.as_deref().unwrap_or(&self.entry);
        let Some((unit, parts)) = self.units.get_key_value(file) else { return d };
        if d.pos.line == 0 { return d; }
        if d.pos.line == 1 {
            if let Some((_, file, pos)) = parts.imports.iter().rev().find(|(col, _, _)| *col <= d.pos.col) {
                d.pos = *pos;
                d.file = Some(file.as_str().into());
            }
            return d;
        }
        let (_, body) = self.files[unit].split_once('\n').unwrap_or_default();
        d.pos.line -= 1;
        d.file = None;
        linker::original_place(&mut d, body, &parts.bodies);
        d
    }
}

/// Words that stand before an expression, never before the name of a new local.
const BEFORE_USE: [&str; 32] = ["return", "new", "do", "if", "while", "until", "and", "or", "not", "in", "is", "else", "elif",
    "throw", "raise", "await", "yield", "spawn", "when", "case", "on", "match", "then", "for", "extends", "implements",
    "with", "defer", "as", "of", "from", "where"];

/// Whether the name at `i` is a local, a parameter, a field or a method. Errs
/// on the side of yes: the callers then refuse instead of guessing.
fn binds(t: &[Token], i: usize) -> bool {
    if matches!(t.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_) | Tok::Lt)) { return false; }
    if is(t, i + 1, &Tok::Colon) { return true; }
    let Some(before) = i.checked_sub(1).map(|i| &t[i].tok) else { return false };
    match before {
        Tok::Ident(word) => !BEFORE_USE.contains(&word.as_str()),
        Tok::Gt | Tok::RBracket => !is(t, i + 1, &Tok::LParen),
        _ => false,
    }
}

/// Every `local.` in front of a name: the first token and how many to replace.
fn qualified(t: &[Token], local: &str) -> Vec<(usize, usize)> {
    let parts: Vec<&str> = local.split('.').collect();
    let count = 2 * parts.len() - 1;
    (0..t.len()).filter(|&i| bare(t, i)
        && parts.iter().enumerate().all(|(n, part)| text(t, i + 2 * n) == Some(part) && (n == 0 || is(t, i + 2 * n - 1, &Tok::Dot)))
        && is(t, i + count, &Tok::Dot) && text(t, i + count + 1).is_some()).map(|i| (i, count)).collect()
}

/// Byte offset of every token.
fn offsets(source: &str, t: &[Token]) -> Vec<usize> {
    let (mut line, mut col, mut out) = (1u32, 1u32, Vec::with_capacity(t.len()));
    for (offset, c) in source.char_indices() {
        while out.len() < t.len() && (t[out.len()].pos.line, t[out.len()].pos.col) <= (line, col) { out.push(offset); }
        if c == '\n' { line += 1; col = 1; } else { col += 1; }
    }
    out.resize(t.len(), source.len());
    out
}

/// The explicit imports of the files, which may not form a circle.
fn check_cycles(files: &BTreeMap<&str, File>) -> R<()> {
    fn visit<'a>(path: &'a str, files: &'a BTreeMap<&str, File>, states: &mut BTreeMap<&'a str, bool>) -> R<()> {
        match states.get(path) {
            Some(true) => return Ok(()),
            Some(false) => return Err(err(Pos::default(), "E_IMPORT_CYCLE", format!("cyclic module import at '{path}'")).in_file(path)),
            None => {}
        }
        states.insert(path, false);
        for import in files.get(path).map_or(&[][..], |f| &f.header.imports) { visit(&import.path, files, states)?; }
        states.insert(path, true);
        Ok(())
    }
    let mut states = BTreeMap::new();
    files.keys().try_for_each(|path| visit(path, files, &mut states))
}

/// Check what each file takes from another by an import, in the files as written.
fn check_imports(path: &str, files: &BTreeMap<&str, File>) -> R<()> {
    let file = &files[path];
    let allowed = |target: &str, name: &str, kind: Option<Kind>, pos: Pos| -> R<()> {
        let Some(other) = files.get(target) else { return Ok(()) };
        let same = other.scope.is_some() && other.scope == file.scope;
        let what = match kind { Some(Kind::Class) => "class", Some(Kind::Type) => "struct", Some(Kind::Enum) => "enum",
            Some(Kind::Const) => "constant", Some(Kind::Trait) => "trait", Some(Kind::Interface) => "interface", Some(Kind::Actor) => "actor",
            Some(Kind::Fnc) => "function", _ => "declaration" };
        let Some(decl) = other.decls.iter().find(|d| d.name == name) else {
            return Err(err(pos, "E_UNBOUND", format!("'{target}' declares no {what} '{name}'")));
        };
        let right = match kind { Some(Kind::Class) => decl.kind == "class", Some(Kind::Type) => decl.kind == "struct", Some(Kind::Enum) => decl.kind == "enum",
            Some(Kind::Const) => decl.kind == "const", Some(Kind::Trait) => decl.kind == "trait",
            Some(Kind::Interface) => decl.kind == "interface", Some(Kind::Actor) => decl.kind == "actor", Some(Kind::Fnc) => decl.kind == "fnc", _ => true };
        if !right { return Err(err(pos, "E_IMPORT_KIND", format!("'{name}' in '{target}' is not {} {what}", if matches!(what, "enum" | "interface" | "actor") { "an" } else { "a" }))); }
        match decl.access {
            Access::Internal => Err(err(pos, "E_PRIVATE", format!("{what} '{name}' is internal to '{target}'"))),
            Access::Shared if !same => Err(err(pos, "E_PRIVATE", format!("{what} '{name}' in '{target}' is not public"))),
            _ => Ok(()),
        }
    };
    for (target, name, kind, pos) in &file.header.selected {
        if *kind != Kind::Extension { allowed(target, name, Some(*kind), *pos)?; }
    }
    for (target, name, pos) in &file.header.braced { allowed(target, name, Some(Kind::Fnc), *pos)?; }
    for import in &file.header.imports {
        let Some(other) = files.get(import.path.as_str()) else { continue };
        if !import.namespace {
            match other.decls.iter().find(|d| d.kind == "module" && d.name == import.name) {
                None => return Err(err(import.pos, "E_UNBOUND", format!("'{}' declares no module '{}'", import.path, import.name))),
                Some(module) if module.access == Access::Internal =>
                    return Err(err(import.pos, "E_PRIVATE", format!("module '{}' is internal to '{}'", import.name, import.path))),
                Some(_) => continue,
            }
        }
        let leaf = other.header.namespace.as_deref().and_then(|name| name.rsplit('.').next());
        if !import.star && leaf != Some(import.name.as_str()) {
            return Err(err(import.pos, "E_UNBOUND", "imported namespace alias must match the declared namespace leaf"));
        }
        for (at, count) in qualified(&file.tokens, &import.local) {
            let name = text(&file.tokens, at + count + 1).unwrap_or_default();
            // `ints.is_even(n)`: the linker checks who may call an extension.
            if (0..other.tokens.len()).any(|i| text(&other.tokens, i) == Some(name)
                && crate::extension_methods::is_header_name(&other.tokens, i)) { continue; }
            allowed(&import.path, name, None, file.tokens[at].pos)?;
        }
    }
    Ok(())
}

/// A replacement in a file: first byte, end, new text.
type Edit = (usize, usize, String);

struct Joiner<'a> {
    files: BTreeMap<&'a str, File>,
    entry: &'a str,
    /// The file that gives a unit its path, for every file.
    unit: BTreeMap<&'a str, &'a str>,
    members: BTreeMap<&'a str, Vec<&'a str>>,
    /// A start for the names of hidden imports that no source contains.
    hidden: String,
    entry_names: BTreeMap<String, BTreeSet<String>>,
    renamed: Vec<(String, String)>,
}

/// `None` when no file needs another one of its namespace.
pub(crate) fn join(sources: &BTreeMap<String, String>, entry: &str, graph: &PackageGraph) -> R<Option<Joined>> {
    let mut files = BTreeMap::new();
    for (path, source) in sources {
        linker::refuse_hidden_names(source, true).map_err(|d| d.in_file(path))?;
        files.insert(path.as_str(), File::read(path, source, graph)?);
    }
    let related = files.iter().any(|(path, file)| file.scope.is_some() && files.iter().any(|(other_path, other)|
        path != other_path && other.scope == file.scope
            && (file.needs(other) || file.header.imports.iter().any(|i| i.path == *other_path))));
    if !related { return Ok(None); }
    check_cycles(&files)?;
    for path in files.keys() { check_imports(path, &files).map_err(|d| d.in_file(path))?; }

    // The entry's namespace is one unit, whatever its files declare. An imported
    // unit holds functions and classes, or is one module.
    let entry = files.get_key_value(entry).map(|(path, _)| *path)
        .ok_or_else(|| err(Pos::default(), "E_UNBOUND", "the entry file is not loaded"))?;
    let mut members: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut first: BTreeMap<(String, String), &str> = BTreeMap::new();
    if let Some(scope) = &files[entry].scope { first.insert(scope.clone(), entry); }
    members.insert(entry, Vec::new());
    for (path, file) in files.iter().filter(|(path, _)| **path != entry) {
        let unit = match &file.scope {
            Some(scope) if !file.only_a_module() || first.get(scope) == Some(&entry) =>
                first.entry(scope.clone()).or_insert(path),
            _ => path,
        };
        members.entry(unit).or_default().push(path);
    }
    // Last, like the linker does it: an alias must stand before its use.
    members.entry(entry).or_default().push(entry);
    let unit = members.iter().flat_map(|(unit, paths)| paths.iter().map(move |path| (*path, *unit))).collect();
    let mut hidden = "AttoUnit".to_owned();
    while sources.values().any(|source| source.contains(&hidden)) { hidden.push('X'); }
    let mut joiner = Joiner { files, entry, unit, members, hidden, entry_names: BTreeMap::new(), renamed: Vec::new() };
    let mut joined = BTreeMap::new();
    let mut units = BTreeMap::new();
    for path in joiner.members.keys().copied().collect::<Vec<_>>() {
        let (source, parts) = joiner.write(path, sources)?;
        joined.insert(path.to_owned(), source);
        units.insert(path.to_owned(), parts);
    }
    Ok(Some(Joined { files: joined, entry: entry.to_owned(), entry_names: joiner.entry_names, units, renamed: joiner.renamed }))
}

impl<'a> Joiner<'a> {
    fn write(&mut self, unit: &'a str, sources: &BTreeMap<String, String>) -> R<(String, Parts)> {
        let paths = self.members[unit].clone();
        let mut top = String::new();
        if self.files[unit].header.explicit_namespace {
            if let Some(name) = &self.files[unit].header.namespace { top = format!("use namespace {name};"); }
        }
        let mut imports: Vec<(u32, String, Pos)> = Vec::new();
        let mut written: BTreeMap<String, String> = BTreeMap::new();
        let mut bodies = Vec::new();
        let mut out = String::new();
        for path in &paths {
            let here = |d: Diagnostic| d.in_file(path);
            let mut edits = Vec::new();
            for (statement, pos) in self.imports(unit, path, &mut written, &mut edits).map_err(here)? {
                imports.push((top.chars().count() as u32 + 1, (*path).to_owned(), pos));
                top.push_str(&statement);
            }
            self.keep_apart(path, &paths, &mut edits).map_err(here)?;
            if unit == self.entry && *path != unit { self.hide_exports(path, &mut edits).map_err(here)?; }
            let mut body = self.files[path].header.body.clone();
            edits.sort_by_key(|edit| std::cmp::Reverse(edit.0));
            edits.dedup();
            for (start, end, text) in edits { body.replace_range(start..end, &text); }
            out.push('\n');
            out.push_str(&body);
            bodies.push((body.bytes().filter(|b| *b == b'\n').count() as u32 + 1, (*path).to_owned(), sources[*path].clone()));
        }
        Ok((top + &out, Parts { imports, bodies }))
    }

    /// The import statements that a file adds to its unit. Uses of what the
    /// unit itself holds, or the entry's unit, lose their qualifier.
    fn imports(&mut self, unit: &'a str, path: &'a str, written: &mut BTreeMap<String, String>, edits: &mut Vec<Edit>)
        -> R<Vec<(String, Pos)>> {
        let file = &self.files[path];
        let t = &file.tokens;
        let at = offsets(&file.header.body, t);
        let mut out = Vec::new();
        // A module of the same namespace needs no import either.
        let mut wanted: Vec<Import> = file.header.imports.clone();
        for (other_path, other) in &self.files {
            if self.unit[other_path] == unit || *other_path == path || other.scope.is_none() || other.scope != file.scope
                || !file.needs(other) { continue; }
            if other.only_a_module() {
                let name = other.decls[0].name.clone();
                wanted.push(Import { local: name.clone(), name, path: (*other_path).to_owned(), pos: Pos { line: 1, col: 1 },
                    namespace: false, star: false });
            } else if self.unit[other_path] != self.entry {
                let used = other.shared().find(|d| (0..t.len()).any(|i| bare(t, i) && text(t, i) == Some(d.first())));
                return Err(err(Pos { line: 1, col: 1 }, "E_UNSUPPORTED", format!(
                    "a file that holds only a module cannot use '{}' of '{other_path}' without an import yet. Make it pub and import it",
                    used.map_or("names", Decl::first))));
            }
        }
        for import in wanted {
            let target = self.unit.get(import.path.as_str()).copied();
            let uses = qualified(t, &import.local);
            if target == Some(unit) || target == Some(self.entry) {
                for (start, count) in uses {
                    let name_at = start + count + 1;
                    let name = if import.namespace { text(t, name_at).unwrap_or_default() } else { import.name.as_str() };
                    let first = name.split('.').next().unwrap_or(name);
                    // `define const AttoConstImport limit = Edge.limit;` stands
                    // outside every function, where no local can hide a name.
                    let constant = start >= 3 && text(t, start - 3) == Some(linker::CONSTANT_IMPORT);
                    // The unit is one file afterwards, so a name of any of its files counts.
                    let own = target != Some(unit) && !constant && self.members[unit].iter().any(|other| self.files[other].declares(first));
                    if let Some(clash) = (0..t.len()).find(|&i| bare(t, i) && text(t, i) == Some(first) && binds(t, i))
                        .filter(|_| !constant && (import.namespace || first != import.local)) {
                        return Err(taken(t[clash].pos, first, &import.path));
                    }
                    if own { return Err(taken(t[start].pos, first, &import.path)); }
                    if target != Some(unit) && import.namespace { self.entry_name_is_clear(unit, path, &import, name, t[start].pos)?; }
                    if target != Some(unit) { self.entry_names.entry(unit.to_owned()).or_default().insert(first.to_owned()); }
                    let (end, text) = if import.namespace { (at[name_at], String::new()) } else { (at[start + count], name.to_owned()) };
                    edits.push((at[start], end, text));
                }
                continue;
            }
            let target = target.unwrap_or(&import.path);
            let (package, place) = package_graph::split(target);
            let place = if target == linker::BUILTIN_ALIGNED_PATH { "alloc/aligned".to_owned() }
                else if package == package_graph::split(unit).0 { format!("+{place}") } else { package_graph::import_path(target) };
            let (local, statement) = if import.namespace {
                let next = format!("{}{}", self.hidden, written.len());
                let local = written.entry(target.to_owned()).or_insert_with(|| next.clone()).clone();
                let statement = (local == next).then(|| format!("import * as {local} from \"{place}\";"));
                (local, statement)
            } else {
                // A module keeps its name, so two files may not differ about it.
                match written.get(target) {
                    Some(local) if *local != import.local => return Err(err(import.pos, "E_UNSUPPORTED", format!(
                        "another file of this namespace imports this module as '{local}'. Use one name for it"))),
                    Some(local) => (local.clone(), None),
                    None => {
                        if written.values().any(|local| *local == import.local) {
                            return Err(err(import.pos, "E_UNSUPPORTED", format!(
                                "another file of this namespace imports a different module as '{}'. Give one of them another name with as", import.local)));
                        }
                        written.insert(target.to_owned(), import.local.clone());
                        (import.local.clone(), Some(format!("import module {} as {} from \"{place}\";", import.name, import.local)))
                    }
                }
            };
            if local != import.local {
                for (start, count) in uses { edits.push((at[start], at[start + count], local.clone())); }
            }
            out.extend(statement.map(|s| (s, import.pos)));
        }
        for import in &file.header.extensions {
            let target = self.unit.get(import.path.as_str()).copied().unwrap_or(&import.path);
            if target == unit { continue; }
            let (package, place) = package_graph::split(target);
            let place = if package == package_graph::split(unit).0 { format!("+{place}") } else { package_graph::import_path(target) };
            out.push((format!("import extension {} as {} from \"{place}\";", import.export, import.local), import.pos));
        }
        Ok(out)
    }

    /// A name of the entry's unit loses its qualifier in another unit. That may
    /// give neither an overload that the import cannot see, nor the name to a
    /// file of another package that does not import it.
    fn entry_name_is_clear(&self, unit: &str, path: &str, import: &Import, name: &str, pos: Pos) -> R<()> {
        let (scope, from) = (&self.files[path].scope, &self.files[import.path.as_str()].scope);
        if scope == from { return Ok(()); }
        let package = |scope: &Scope| scope.as_ref().map(|(package, _)| package.clone());
        let foreign = package(scope) != package(from);
        let overloads: Vec<&Decl> = self.members[self.entry].iter().flat_map(|member| &self.files[member].decls)
            .filter(|d| d.name == name && !d.imported && d.access != Access::Internal).collect();
        // `pub[pkg]` reads as `pub` here, so no overload is safe for another package.
        if overloads.len() > 1 && (foreign || overloads.iter().any(|d| d.access != Access::Public)) {
            return Err(err(pos, "E_UNSUPPORTED", format!(
                "the namespace of '{}' has more than one '{name}', and this compiler cannot tell yet which of them this file may use. Give this one its own name",
                import.path)));
        }
        if !foreign { return Ok(()); }
        for member in &self.members[unit] {
            let file = &self.files[member];
            if file.header.selected.iter().any(|(_, selected, _, _)| selected == name) { continue; }
            let t = &file.tokens;
            let uses = || (0..t.len()).filter(|&i| bare(t, i) && text(t, i) == Some(name));
            if let Some(at) = uses().next().filter(|_| !uses().any(|i| binds(t, i))) {
                return Err(err(t[at].pos, "E_UNBOUND", format!("unknown name '{name}'")).in_file(member));
            }
        }
        Ok(())
    }

    /// Names that belong to one file must not reach the others of its unit.
    fn keep_apart(&mut self, path: &str, paths: &[&str], edits: &mut Vec<Edit>) -> R<()> {
        let file = &self.files[path];
        let t = &file.tokens;
        for other_path in paths.iter().filter(|other| **other != path) {
            let other = &self.files[other_path];
            for import in other.header.imports.iter().filter(|i| !i.namespace) {
                let first = import.local.split('.').next().unwrap_or(&import.local);
                let own = file.declares(first) || file.header.imports.iter().any(|i| i.local.split('.').next() == Some(first));
                let same = other.scope == file.scope && self.files.get(import.path.as_str())
                    .is_some_and(|module| module.scope == file.scope && import.local == import.name);
                let used = qualified(t, &import.local).first().map(|(at, _)| t[*at].pos);
                if let Some(pos) = used.filter(|_| !own && !same) {
                    return Err(err(pos, "E_VISIBILITY", format!("module '{}' is not explicitly imported in '{path}'", import.local)));
                }
            }
            for import in &other.header.extensions {
                let call = (1..t.len()).find(|&i| is(t, i - 1, &Tok::Dot) && text(t, i) == Some(import.local.as_str()) && is(t, i + 1, &Tok::LParen));
                if let Some(at) = call.filter(|_| !file.header.extensions.iter().any(|i| i.local == import.local)) {
                    return Err(err(t[at].pos, "E_UNSUPPORTED", format!(
                        "'{other_path}' of the same namespace imports an extension method '{}'. Import it here too, or use another name", import.local)));
                }
            }
        }
        if path != self.entry && !file.declares("main") {
            if let Some(at) = (0..t.len()).find(|&i| bare(t, i) && text(t, i) == Some("main") && is(t, i + 1, &Tok::LParen)) {
                return Err(err(t[at].pos, "E_UNBOUND", "unknown function 'main': it belongs to the program's own file"));
            }
        }
        let at = offsets(&file.header.body, t);
        for decl in file.decls.iter().filter(|d| d.access == Access::Internal) {
            // `limit = Edge.limit`, where the edge leads into this unit: the
            // name means the same thing in every file of it.
            let edge = file.header.imports.iter().find(|import| text(t, decl.at + 2) == Some(import.local.as_str()));
            if decl.imported && edge.is_some_and(|edge| paths.contains(&edge.path.as_str()))
                && text(t, decl.at + 4) == Some(decl.first()) { continue; }
            let seen = paths.iter().any(|other| *other != path && {
                let t = &self.files[other].tokens;
                (0..t.len()).any(|i| bare(t, i) && text(t, i) == Some(decl.first()))
            });
            if !seen { continue; }
            let uses: Vec<usize> = (0..t.len()).filter(|&i| bare(t, i) && text(t, i) == Some(decl.first())).collect();
            if let Some(clash) = uses.iter().find(|&&i| i != decl.at && binds(t, i)) {
                return Err(taken(t[*clash].pos, decl.first(), path));
            }
            let new = format!("{}{}_{}", self.hidden, self.renamed.len(), decl.first());
            edits.extend(uses.into_iter().map(|i| (at[i], at[i] + decl.first().len(), new.clone())));
            self.renamed.push((new, decl.first().to_owned()));
        }
        Ok(())
    }

    /// Only the program's own file decides what the program exports.
    fn hide_exports(&self, path: &str, edits: &mut Vec<Edit>) -> R<()> {
        let file = &self.files[path];
        let (t, body) = (&file.tokens, &file.header.body);
        let at = offsets(body, t);
        for start in file.decls.iter().filter_map(|d| d.public_at) {
            let end = if is(t, start + 1, &Tok::LBracket) { at[start + 3] + 1 } else { at[start] + 3 };
            edits.push((at[start], end, " ".repeat(end - at[start])));
        }
        let (mut i, mut depth) = (0, 0usize);
        while i < t.len() {
            match t[i].tok { Tok::LBrace => depth += 1, Tok::RBrace => depth = depth.saturating_sub(1), _ => {} }
            if depth == 0 && text(t, i) == Some("export") {
                let (_, next) = crate::visibility_lower::parse_export_directive(t, i)?;
                let end = at[next - 1] + 1;
                let blank = body[at[i]..end].chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
                edits.push((at[i], end, blank));
                i = next;
                continue;
            }
            i += 1;
        }
        Ok(())
    }
}

fn taken(pos: Pos, name: &str, from: &str) -> Diagnostic {
    err(pos, "E_UNSUPPORTED", format!("'{name}' here hides '{name}' of '{from}', which this compiler cannot tell apart yet. Rename one of them"))
}
