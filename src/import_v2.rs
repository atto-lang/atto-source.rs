//! First v2 import slice (atto-spec #227). Parses explicit mixed-kind lists
//! into typed selectors; resolution is deliberately separate. No external
//! fetching, module discovery or runtime namespace values.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::parser::is_reserved;
type R<T> = Result<T, Diagnostic>;
pub(crate) const MAX_ITEMS: usize = 256;
const MAX_PATH: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Class, Fnc, Module, Const, Namespace, Actor, Enum, Type, Trait, Interface, Impl, Struct, View }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub kind: Kind,
    pub path: String,
    pub binding: String,
    pub explicit_alias: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source { Builtin(String), Local(String), Package(String), PackageRoot(String), Web(String) }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MixedImport { pub selectors: Vec<Selection>, pub source: Source }

/// A dotted alias is a static path, not a member of a runtime value.
pub(crate) fn strict_prefix(prefix: &str, path: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|suffix| suffix.starts_with('.'))
}

pub(crate) fn obstructs(a: &Selection, b: &Selection) -> bool {
    // A module or namespace may expose a nested static export; defer those
    // overlaps to the authenticated export graph. Other declaration kinds
    // cannot be synthetic namespace prefixes.
    (!matches!(a.kind, Kind::Namespace | Kind::Module)
        && strict_prefix(&a.binding, &b.binding))
        || (!matches!(b.kind, Kind::Namespace | Kind::Module)
        && strict_prefix(&b.binding, &a.binding))
}

struct Cursor<'a> { tokens: &'a [Token], i: usize }
impl Cursor<'_> {
    fn tok(&self) -> &Tok { self.tokens.get(self.i).map_or(&Tok::Eof, |t| &t.tok) }
    fn pos(&self) -> Pos { self.tokens.get(self.i).map_or(Pos::default(), |t| t.pos) }
    fn err(&self, code: &'static str, msg: &str) -> Diagnostic { Diagnostic::new(self.pos(), code, msg) }
    fn take(&mut self, t: &Tok) -> bool {
        if self.tok() == t { self.i += 1; true } else { false }
    }
    fn word(&mut self, s: &str) -> bool { self.take(&Tok::Ident(s.into())) }
    fn need(&mut self, t: &Tok) -> R<()> {
        if self.take(t) { Ok(()) } else { Err(self.err("E_SYNTAX", "malformed mixed import delimiter or selector")) }
    }
    fn ident(&mut self) -> R<String> {
        match self.tok() {
            Tok::Ident(s) if !is_reserved(s) && !s.starts_with("__atto_")
                && s.len() <= 64
                && !matches!(s.as_str(), "pkg" | "enum" | "use" | "declare" | "mtd") => {
                let s = s.clone(); self.i += 1; Ok(s)
            }
            _ => Err(self.err("E_SYNTAX", "expected import identifier")),
        }
    }
    fn kind(&mut self) -> R<Kind> {
        let kind = import_kind(self.tokens.get(self.i))
            .ok_or_else(|| self.err("E_SYNTAX", "mixed import item needs an explicit kind"))?;
        self.i += 1;
        Ok(kind)
    }
    fn path(&mut self) -> R<Vec<String>> {
        let mut parts = vec![self.ident()?];
        while self.take(&Tok::Dot) {
            if parts.len() >= MAX_PATH { return Err(self.err("E_SOURCE_LIMIT", "import path exceeds eight components")); }
            parts.push(self.ident()?);
        }
        Ok(parts)
    }
    fn selector(&mut self, kind: Kind, out: &mut Vec<Selection>) -> R<()> {
        if out.len() >= MAX_ITEMS { return Err(self.err("E_SOURCE_LIMIT", "too many mixed import selectors")); }
        let parts = self.path()?;
        let explicit_alias = self.word("as");
        let binding = if explicit_alias {
            if kind == Kind::Namespace { self.path()?.join(".") } else { self.ident()? }
        } else if kind == Kind::Namespace { parts.join(".") } else { parts.last().unwrap().clone() };
        if out.iter().any(|s| s.binding == binding) {
            return Err(self.err("E_DUPLICATE", "duplicate mixed import binding"));
        }
        let selection = Selection { kind, path: parts.join("."), binding, explicit_alias };
        if out.iter().any(|s| obstructs(s, &selection)) {
            return Err(self.err("E_DUPLICATE", "non-namespace import obstructs qualified binding"));
        }
        out.push(selection);
        Ok(())
    }
    fn opening_group(&mut self) -> Option<Tok> {
        if self.take(&Tok::LParen) { Some(Tok::RParen) }
        else if self.take(&Tok::LBracket) { Some(Tok::RBracket) }
        else { None }
    }
    fn group(&mut self, kind: Kind, close: Tok, out: &mut Vec<Selection>) -> R<()> {
        self.selector(kind, out)?;
        while self.take(&Tok::Comma) { self.selector(kind, out)?; }
        self.need(&close)
    }
    fn item(&mut self, out: &mut Vec<Selection>) -> R<()> {
        if let Some(close) = self.opening_group() {
            let kind = self.kind()?;
            return self.group(kind, close, out);
        }
        let kind = self.kind()?;
        if let Some(close) = self.opening_group() { self.group(kind, close, out) }
        else { self.selector(kind, out) }
    }
    fn source(&mut self) -> R<Source> {
        let package = self.word("pkg");
        if package && self.take(&Tok::Colon) && !self.word("zed") {
            return Err(self.err("E_UNSUPPORTED", "unknown package manager"));
        }
        let root = !package && self.word("path");
        let web = !package && !root && self.word("www");
        if (root || web) && !matches!(self.tok(), Tok::Str(_)) {
            return Err(self.err("E_SYNTAX", "path and www require a quoted literal"));
        }
        let text = match self.tok() {
            Tok::Str(s) if !s.is_empty() => { let s = s.clone(); self.i += 1; s }
            _ => self.path()?.join("."),
        };
        // Decoded strings can contain escaped controls even if source bytes
        // have no literal NUL. Never forward such selectors to a resolver.
        if text.chars().any(|ch| ch.is_control()) || text.contains('\\') {
            return Err(self.err("E_IMPORT_PATH", "import selector contains control or backslash"));
        }
        if text.contains('$') { return Err(self.err("E_IMPORT_PATH", "import interpolation is forbidden")); }
        if web {
            if !valid_web_locator(&text) {
                return Err(self.err("E_IMPORT_PATH", "expected a static HTTPS locator"));
            }
            return Ok(Source::Web(text));
        }
        if root {
            if !valid_package_root(&text) {
                return Err(self.err("E_IMPORT_PATH", "expected a relative manifest root"));
            }
            return Ok(Source::PackageRoot(text));
        }
        if package {
            if !text.contains('/') && !dotted_package(&text) && !crate::static_import_graph::valid_component(&text) {
                return Err(self.err("E_IMPORT_PATH", "invalid package identity"));
            }
            if text.starts_with("./") || text.starts_with("../") || text.starts_with('/') {
                return Err(self.err("E_SYNTAX", "invalid package selector"));
            }
            if text.chars().any(char::is_whitespace) {
                return Err(self.err("E_IMPORT_PATH", "package selector contains whitespace"));
            }
            if text.contains('/') && !text.contains("://") &&
                !(text.starts_with('@') && text.split('/').count() >= 3 &&
                  text[1..].split('/').all(|p| !p.is_empty() && p.len() <= 64 &&
                    p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_')))) {
                return Err(self.err("E_IMPORT_PATH", "invalid legacy registry identity"));
            }
            if text.contains("://") {
                let authority = text.strip_prefix("https://").and_then(|rest|
                    rest.split(['/', '?', '#']).next());
                if authority.is_none_or(|host| host.is_empty() || host.contains('@')) {
                    return Err(self.err("E_IMPORT_PATH", "remote package requires HTTPS and a credential-free authority"));
                }
            }
            return Ok(Source::Package(text));
        }
        // The local linker resolves these exact aliases from embedded source only.
        if crate::import_link::TEST_SCALAR_ALIASES.contains(&text.as_str())
            || text.starts_with("./") || text.starts_with("../") {
            return Ok(Source::Local(text));
        }
        if let Some((layer, unit)) = crate::library::normalize(&text) {
            let root = match layer {
                crate::library::Layer::Core => "core",
                crate::library::Layer::Alloc => "alloc",
                crate::library::Layer::Std => "std",
            };
            return Ok(Source::Builtin(format!("{root}.{unit}")));
        }
        if text.starts_with("std/") || text.starts_with("atto.std/") {
            return Err(self.err("E_UNSUPPORTED", "unknown compiler-owned standard library import"));
        }
        Err(self.err("E_IMPORT", "expected registered builtin spelling or relative source"))
    }
}

pub(crate) fn import_kind(t: Option<&Token>) -> Option<Kind> {
    let Tok::Ident(s) = &t?.tok else { return None };
    Some(match s.as_str() {
                "class" | "classes" => Kind::Class, "fnc" | "fncs" => Kind::Fnc, "module" | "modules" => Kind::Module,
                "const" | "consts" => Kind::Const, "ns" | "namespace" | "namespaces" => Kind::Namespace, "actor" | "actors" => Kind::Actor,
                "enum" | "enums" => Kind::Enum, "type" | "types" => Kind::Type, "trait" | "traits" => Kind::Trait,
                "interface" | "interfaces" => Kind::Interface,
                "impl" | "impls" => Kind::Impl, "struct" | "structs" => Kind::Struct,
        _ => return None,
    })
}
fn kind_token(t: Option<&Token>) -> bool { import_kind(t).is_some() }

pub(crate) fn dotted_package(name: &str) -> bool {
    let raw = name.strip_prefix('@').unwrap_or(name);
    (2..=MAX_PATH).contains(&raw.split('.').count()) && raw.split('.').all(|p| {
        p.len() <= 64 && p.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

/// Distinguish new mixed syntax from the existing ungrouped homogeneous
/// and direct-path forms. No source lookup is performed during classification.
fn has_mixed_grouping(tokens: &[Token], start: usize) -> bool {
    if matches!(tokens.get(start).map(|t| &t.tok), Some(Tok::LParen | Tok::LBracket)) {
        return true;
    }
    if !kind_token(tokens.get(start)) { return false; }
    for i in start + 1..tokens.len() {
        match &tokens[i].tok {
            Tok::Ident(s) if s == "from" => break,
            Tok::Semi | Tok::Eof => break,
            Tok::LParen | Tok::LBracket => return true,
            Tok::Comma if kind_token(tokens.get(i + 1)) => return true,
            _ => {}
        }
    }
    false
}

/// Route new dotted package selectors through the same typed parser as groups.
pub fn is_mixed(tokens: &[Token], start: usize) -> bool {
    if has_mixed_grouping(tokens, start) { return true; }
    if !matches!(tokens.get(start).map(|t| &t.tok), Some(Tok::Ident(_) | Tok::Star)) { return false; }
    for i in start + 1..tokens.len() {
        match &tokens[i].tok {
            Tok::Semi | Tok::Eof => break,
            Tok::Ident(s) if s == "from" => {
                // A file wildcard is a legacy direct-function view, not a
                // registry wildcard. Preserve its local linker and budgets.
                if tokens[start].tok == Tok::Star && (matches!(tokens.get(i+1).map(|t| &t.tok), Some(Tok::Str(_))) || matches!(tokens.get(i+2).map(|t| &t.tok), Some(Tok::Str(s)) if s.starts_with("+/"))) {
                    return false;
                }
                if tokens[start..i].iter().any(|t| t.tok == Tok::Star)
                    || matches!(tokens.get(i+1).map(|t| &t.tok), Some(Tok::Ident(p)) if p == "path" || p == "www") {
                    return true;
                }
                if !matches!(tokens.get(i+1).map(|t| &t.tok), Some(Tok::Ident(p)) if p == "pkg") { return false; }
                return match tokens.get(i+2).map(|t| &t.tok) {
                    Some(Tok::Str(p)) => p.starts_with('@') && !p.contains('/') || (!p.contains('/') && p.contains('.')),
                    Some(Tok::Ident(p)) => !matches!(p.as_str(), "core" | "std" | "alloc") || tokens.get(i+3).is_some_and(|t| t.tok == Tok::Dot),
                    Some(Tok::Colon) => true,
                    _ => false,
                };
            }
            _ => {}
        }
    }
    false
}

fn finish(c: &mut Cursor<'_>, selectors: Vec<Selection>) -> R<(MixedImport, usize)> {
    if !c.word("from") { return Err(c.err("E_SYNTAX", "mixed import requires from")); }
    let source = c.source()?;
    c.need(&Tok::Semi)?;
    Ok((MixedImport { selectors, source }, c.i))
}

fn parse_list(tokens: &[Token], start: usize, delimited: bool) -> R<(MixedImport, usize)> {
    let mut c = Cursor { tokens, i: start };
    let close = if !delimited { None } else {
        Some(c.opening_group().ok_or_else(|| c.err("E_SYNTAX", "expected import list delimiter"))?)
    };
    let mut selectors = Vec::new();
    loop {
        c.item(&mut selectors)?;
        if let Some(close) = &close {
            if c.take(close) { break; }
            c.need(&Tok::Comma)?;
            if c.take(close) { break; }
        } else if !c.take(&Tok::Comma) { break; }
    }
    finish(&mut c, selectors)
}

/// Parse after the import keyword, returning the offset just after ';'.
/// No mutation or binding is published until the entire list is valid.
pub fn parse_mixed(tokens: &[Token], start: usize) -> R<(MixedImport, usize)> {
    if tokens.get(start..).unwrap_or_default().iter()
        .take_while(|t| !matches!(t.tok, Tok::Semi | Tok::Eof)).any(|t| t.tok == Tok::Star) {
        let mut c = Cursor { tokens, i: start };
        let kind = if kind_token(tokens.get(start)) { c.kind()? } else { Kind::View };
        if !matches!(kind, Kind::View | Kind::Module | Kind::Namespace) {
            return Err(c.err("E_SYNTAX", "expected module or namespace wildcard"));
        }
        let mut parts = Vec::new();
        while !c.take(&Tok::Star) {
            if parts.len() >= MAX_PATH { return Err(c.err("E_SOURCE_LIMIT", "wildcard path too long")); }
            parts.push(c.ident()?);
            c.need(&Tok::Dot)?;
        }
        if (parts.is_empty() && kind != Kind::View) || !c.word("as") {
            return Err(c.err("E_SYNTAX", "wildcard requires a named alias and valid prefix"));
        }
        let binding = c.ident()?;
        let result = finish(&mut c, vec![Selection { kind, path: parts.join("."), binding, explicit_alias: true }])?;
        if matches!(result.0.source, Source::Local(_)) {
            return Err(c.err("E_IMPORT_PATH", "file imports cannot aggregate exports"));
        }
        return Ok(result);
    }
    if matches!(tokens.get(start).map(|t| &t.tok), Some(Tok::Ident(_))) && !kind_token(tokens.get(start)) {
        let mut c = Cursor { tokens, i: start };
        let mut selectors = Vec::new();
        c.selector(Kind::Namespace, &mut selectors)?;
        while c.take(&Tok::Comma) { c.selector(Kind::Namespace, &mut selectors)?; }
        return finish(&mut c, selectors);
    }
    // Spec §2.1: the unbracketed homogeneous shorthand `import fnc a, b as c
    // from source;` keeps one leading kind for every comma item. Only when the
    // clause has no group delimiter and no second kind; otherwise it is a
    // mixed list where every item must carry its own kind.
    if kind_token(tokens.get(start)) && !has_mixed_grouping(tokens, start) {
        let mut c = Cursor { tokens, i: start };
        let kind = c.kind()?;
        let mut selectors = Vec::new();
        c.selector(kind, &mut selectors)?;
        while c.take(&Tok::Comma) { c.selector(kind, &mut selectors)?; }
        return finish(&mut c, selectors);
    }
    match tokens.get(start).map(|t| &t.tok) {
        Some(Tok::LParen | Tok::LBracket) => {
            // A leading '(' or '[' can be an outer list or the first kind-inside
            // group of an undelimited list. Both alternatives are bounded.
            // Never use successful parsing of a partial clause as admission.
            match parse_list(tokens, start, true) {
                Ok(result) => Ok(result),
                Err(first) => match parse_list(tokens, start, false) {
                    Ok(result) => Ok(result),
                    Err(second) => {
                        // Prefer a specific collision/limit/path failure over a
                        // failed interpretation's generic syntax diagnostic.
                        // For equally specific failures, keep the furthest
                        // original source location (deterministic on ties).
                        if (first.code == "E_SYNTAX" && second.code != "E_SYNTAX")
                            || (first.code == second.code
                                && (second.pos.line, second.pos.col) > (first.pos.line, first.pos.col))
                        { Err(second) } else { Err(first) }
                    },
                },
            }
        }
        _ => parse_list(tokens, start, false),
    }
}

/// Refuse new forms before legacy library expansion or caller-supplied loading.
/// The existing legacy linker remains unchanged; the natural-name builtin namespace lane is the new executable candidate.
/// Mixed lists have a real syntax AST, but not a typed linker yet.
pub fn preflight(source: &str) -> R<()> { preflight_with_local(source, false) }

pub(crate) fn local_function_group(import: &MixedImport) -> bool {
    matches!(&import.source, Source::Local(_)) && import.selectors.iter().all(|s|
        s.kind == Kind::Fnc && !s.path.contains('.') && !s.binding.contains('.'))
}

// One flat namespace view of an explicitly supplied local file can coexist
// with checked direct-function selections. The file is resolved once and the
// full binding inventory is validated before loading. Other kinds and dotted
// aliases remain outside the executable file-function profile.
pub(crate) fn local_file_view_group(import: &MixedImport) -> bool {
    !import.selectors.is_empty()
        && (local_function_group(import)
            || (matches!(&import.source, Source::Local(_))
                && import.selectors.iter().filter(|s| s.kind == Kind::Namespace).count() == 1
                && import.selectors.iter().all(|s|
                    matches!(s.kind, Kind::Fnc | Kind::Namespace)
                        && !s.path.contains('.') && !s.binding.contains('.'))))
}

pub(crate) fn preflight_with_local(source: &str, allow_local: bool) -> R<()> {
    if !source.contains("import") { return Ok(()); }
    if source.len() > crate::SOURCE_CAP {
        return Err(Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT", "source exceeds byte limit"));
    }
    let tokens = crate::lexer::lex(source)?;
    let mut i = 0;
    while i < tokens.len() {
        if !matches!(&tokens[i].tok, Tok::Ident(s) if s == "import") { i += 1; continue; }
        let start = i + 1;
        if is_mixed(&tokens, start) {
            let (import, end) = parse_mixed(&tokens, start)?;
            if allow_local && local_file_view_group(&import) { i = end; continue; }
            return Err(Diagnostic::new(tokens[i].pos, "E_UNSUPPORTED", "mixed import syntax parsed; typed linking is not implemented"));
        }
        // Leave legacy forms to their existing linkers. The builtin
        // registry separately rejects explicit pkg selectors under reserved roots.
        let mut j = start;
        while j < tokens.len() && !matches!(tokens[j].tok, Tok::Semi | Tok::Eof) { j += 1; }
        i = j.saturating_add(1);
    }
    Ok(())
}

/// Parse only the package source of a manifest namespace import. The
/// surrounding linker checks selector bindings and the terminating semicolon.
pub(crate) fn manifest_package(tokens: &[Token], start: usize, end: usize) -> R<String> {
    let mut c = Cursor { tokens, i: start };
    let source = c.source()?;
    match source {
        Source::Package(name) if c.i == end => Ok(name),
        _ => Err(c.err("E_SYNTAX", "expected one manifest package selector")),
    }
}

pub(crate) fn valid_package_root(text: &str) -> bool {
    text.len() <= 1024 && !text.contains(['\\', '$']) && !text.contains(char::is_control)
        && text.strip_prefix("./").is_some_and(|tail| tail.split('/').all(|part|
            !part.is_empty() && !matches!(part, "." | "..") && !part.contains(':')))
}

pub(crate) fn valid_web_locator(text: &str) -> bool {
    let Some(url) = text.strip_prefix("https://") else { return false; };
    let host = url.split(['/', '?']).next().unwrap_or("");
    text.len() <= 2048 && text.is_ascii() && !text.contains(['#', '$', '\\'])
        && !text.contains(char::is_whitespace) && !text.contains(char::is_control)
        && host.len() <= 253 && host.contains('.') && host.split('.').all(|label|
            !label.is_empty() && label.len() <= 63 && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}
