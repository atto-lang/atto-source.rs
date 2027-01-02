//! `import … from pkg '@org.project.package'`: find the package and the file
//! behind each selector, and write the import as one the linker already checks.
//!
//! Rules: atto-spec language/package-dependencies-v1.md, section 6, and
//! decisions/2026-12-31-module-import-visibility.md.
use crate::diag::{Diagnostic, Pos};
use crate::import_v2::{self, Kind, Source};
use crate::lexer::{self, Tok, Token};
use crate::package_graph::{self, PackageGraph, PREFIX};
use crate::package_resolver::PackageManifest;

type R<T> = Result<T, Diagnostic>;
/// Stands for `default`, which is a reserved word everywhere else.
const DEFAULT: &str = "atto_default_namespace";

fn err(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}
fn word(token: Option<&Token>, text: &str) -> bool {
    matches!(token.map(|t| &t.tok), Some(Tok::Ident(s)) if s == text)
}

/// The manifest's old unscoped or slash spelling lets a package select its own
/// namespaces. `linker::resolve_manifest_imports` still handles that form.
fn is_legacy_own(source: &str, own: &PackageManifest) -> bool {
    !package_graph::name_ok(&own.name)
        && source.strip_prefix(own.name.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// A package's file and the declaration in it that `path` names, with the
/// published namespace in front: `ns1.Client`, or `Client` in the default one.
fn declaration<'a>(target: &'a PackageManifest, source: &str, path: &str, kind: Kind) -> R<(&'a str, String)> {
    if source.contains('/') {
        return Ok((target.select(source, "")?.1, path.to_owned()));
    }
    // A module's own name may hold dots, so the namespace is any published prefix.
    let dots = path.match_indices('.').map(|(at, _)| at);
    let splits: Vec<usize> = if kind == Kind::Module { dots.collect() } else { dots.last().into_iter().collect() };
    for at in splits.into_iter().rev() {
        let (namespace, name) = (&path[..at], &path[at + 1..]);
        if let Some((_, file)) = target.namespace_entries().find(|(key, _)| *key == namespace) {
            return Ok((file, name.to_owned()));
        }
        if kind != Kind::Module { target.select(source, namespace)?; }
    }
    Ok((target.select(source, "default")?.1, path.to_owned()))
}

/// The dependency that the manifest finds in `folder`, which is written from
/// the package's own folder and lies below it.
fn in_folder<'a>(own: &'a PackageManifest, folder: &str) -> Option<&'a str> {
    let below = |path: &str| package_graph::join("/package", path).map(|(at, _)| at).filter(|at| at.starts_with("/package/"));
    let wanted = below(folder)?;
    own.dependencies.iter().find(|(_, d)| d.path.as_deref().and_then(below).as_ref() == Some(&wanted)).map(|(name, _)| name.as_str())
}

/// Rewrite the package imports of one file. `file` is its linked path.
pub(crate) fn lower(source: &str, file: &str, graph: &PackageGraph) -> R<String> {
    let tokens = lexer::lex(source)?;
    if let Some(token) = tokens.iter().find(|t| matches!(&t.tok, Tok::Str(s) if s.contains(PREFIX))) {
        return Err(err(token.pos, "E_RESERVED", format!("'{PREFIX}' is a folder name of the compiler")));
    }
    let own = &graph.owner(file).0.manifest;
    let mut edits = Vec::new();
    let mut at = 0;
    let header_at = |i: usize| word(tokens.get(i), "use") && (i + 1..i + 3).any(|i| word(tokens.get(i), "namespace"));
    while at < tokens.len() {
        // Imports stand before every declaration, after an optional `use`.
        if word(tokens.get(at), "use") {
            let end = (at..tokens.len()).find(|&i| tokens[i].tok == Tok::Semi).unwrap_or(tokens.len());
            // A file in the package's own folder has no folder name for the linker,
            // and is in the default namespace without this header too.
            if at == 0 && end == 3 && word(tokens.get(1), "default") && word(tokens.get(2), "namespace")
                && !own.is_project_v1() && !package_graph::split(file).1.contains('/')
            {
                if let Some(second) = (end + 1..tokens.len()).find(|&i| header_at(i)) {
                    return Err(err(tokens[second].pos, "E_DUPLICATE", "only one namespace declaration is allowed per source file"));
                }
                let (from, to) = crate::linker::span(source, &tokens, 0, end)?;
                edits.push((from, to, source[from..to].chars().map(|c| if c == '\n' { c } else { ' ' }).collect()));
            }
            at = end + 1;
            continue;
        }
        if !word(tokens.get(at), "import") { break; }
        let end = (at..tokens.len()).find(|&i| matches!(tokens[i].tok, Tok::Semi | Tok::Eof)).unwrap_or(tokens.len() - 1);
        let text_at = |i: usize| match tokens.get(i).map(|t| &t.tok) { Some(Tok::Str(s)) => Some(s.as_str()), _ => None };
        let from = (at + 1..end).find(|&i| word(tokens.get(i), "from")
            && (word(tokens.get(i + 1), "pkg") || word(tokens.get(i + 1), "path") && text_at(i + 2).is_some()));
        let start = at;
        at = end + 1;
        let Some(from) = from else { continue };
        let pos = tokens[start].pos;
        if text_at(from + 2).is_some_and(|s| is_legacy_own(s, own)) { continue; }

        // The shared parser wants a kind and does not know `default`.
        let mut clause = tokens[start + 1..=end].to_vec();
        // The shared parser reads `pkg` and a plain name. The source after
        // `pkg:`, a quoted component and `path` are read here.
        let quoted_at = (from + 2..end).find(|&i| text_at(i).is_some());
        let mut wanted = None;
        if let (Some(Tok::Colon), Some(quoted_at)) = (tokens.get(from + 2).map(|t| &t.tok), quoted_at) {
            let after = crate::linker::byte_at(source, tokens[from + 2].pos)? + 1;
            let before = crate::linker::byte_at(source, tokens[quoted_at].pos)?;
            wanted = Some(source[after..before].trim()).filter(|name| *name != "zed");
            clause.drain(from + 1 - start..quoted_at - start - 1);
        }
        let folder = if word(tokens.get(from + 1), "path") { text_at(from + 2) } else { None };
        let named = match folder {
            Some(folder) => Some(in_folder(own, folder).ok_or_else(|| err(pos, "E_PACKAGE_UNDECLARED",
                format!("'{}' lists no package in '{folder}' in [dependencies], below its own folder", own.name)))?),
            None => quoted_at.and_then(text_at).filter(|text| package_graph::name_ok(text.split('/').next().unwrap_or(text))),
        };
        if named.is_some() {
            if folder.is_some() { clause[from - start].tok = Tok::Ident("pkg".into()); }
            clause[from + 1 - start].tok = Tok::Str("@org.project.package".into());
        }
        if !matches!(clause[0].tok, Tok::LParen | Tok::LBracket) && !import_v2::kind_token(&clause, 0) {
            clause.insert(0, Token { tok: Tok::Ident("namespace".into()), pos });
        }
        for i in 1..clause.len() {
            if !word(clause.get(i), "default") { continue; }
            if !word(clause.get(i + 1), "as") {
                return Err(err(clause[i].pos, "E_SYNTAX", "the default namespace needs a name: import default as name from pkg '...'"));
            }
            clause[i].tok = Tok::Ident(DEFAULT.into());
        }
        let (import, _) = import_v2::parse_linked(&clause, 0)?;
        let Source::Package(text) = &import.source else {
            return Err(err(pos, "E_SYNTAX", "expected a package name after pkg"));
        };
        let text = named.unwrap_or(text);
        let name = text.split('/').next().unwrap_or(text);
        if name == own.name {
            return Err(err(pos, "E_PACKAGE_UNDECLARED", format!("'{name}' is this package. Import its files by path, as in \"+src/file.atto\"")));
        }
        let target = own.dependencies.get(name).filter(|d| d.source.as_deref() == wanted).and_then(|_| graph.packages.get(name))
            .ok_or_else(|| err(pos, "E_PACKAGE_UNDECLARED", format!("'{}' does not list '{}' from {} in [dependencies]", own.name,
                if package_graph::name_ok(name) { name } else { text }, wanted.unwrap_or("zed"))))?;
        let mut text_out = String::new();
        for selector in &import.selectors {
            let path = if selector.path == DEFAULT { "default" } else { &selector.path };
            let at_pos = |mut d: Diagnostic| { d.pos = pos; d };
            if path == "default" && selector.kind != Kind::Namespace {
                return Err(err(pos, "E_SYNTAX", "only a namespace can be imported as 'default'"));
            }
            let link = |file: &str| graph.import_path(name, file);
            match selector.kind {
                Kind::Namespace => {
                    let (_, file) = target.manifest.select(text, path).map_err(at_pos)?;
                    text_out.push_str(&format!("import * as {} from \"{}\";", selector.binding, link(file)));
                }
                Kind::Module | Kind::Fnc | Kind::Class | Kind::Type | Kind::Enum | Kind::Const | Kind::Trait | Kind::Interface | Kind::Actor | Kind::Extension => {
                    let (file, declared) = declaration(&target.manifest, text, path, selector.kind).map_err(at_pos)?;
                    let (kind, binding) = match selector.kind {
                        // A module without an alias is used by its whole path.
                        Kind::Module if !selector.explicit_alias => ("module", path),
                        Kind::Module => ("module", selector.binding.as_str()),
                        Kind::Fnc => ("fnc", selector.binding.as_str()),
                        Kind::Type => ("type", selector.binding.as_str()),
                        Kind::Enum => ("enum", selector.binding.as_str()),
                        Kind::Const => ("const", selector.binding.as_str()),
                        Kind::Trait => ("trait", selector.binding.as_str()),
                        Kind::Interface => ("interface", selector.binding.as_str()),
                        Kind::Actor => ("actor", selector.binding.as_str()),
                        Kind::Extension => ("extension", selector.binding.as_str()),
                        _ => ("class", selector.binding.as_str()),
                    };
                    if selector.kind != Kind::Module && declared.contains('.') {
                        return Err(err(pos, "E_PACKAGE_NAMESPACE", format!("'{name}' has no declaration '{declared}'")));
                    }
                    text_out.push_str(&format!("import {kind} {declared} as {binding} from \"{}\";", link(file)));
                }
                _ => return Err(err(pos, "E_UNSUPPORTED", "this compiler does not link this kind of import from a package")),
            }
        }
        let (from, to) = crate::linker::span(source, &tokens, start, end)?;
        text_out.extend(source[from..to].bytes().filter(|b| *b == b'\n').map(char::from));
        edits.push((from, to, text_out));
    }
    let mut result = source.to_owned();
    for (from, to, text) in edits.into_iter().rev() { result.replace_range(from..to, &text); }
    if result.len() > crate::SOURCE_CAP {
        return Err(err(Pos::default(), "E_SOURCE_LIMIT", "the source is too large once its imports are resolved"));
    }
    Ok(result)
}
