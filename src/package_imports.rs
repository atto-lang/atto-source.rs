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

/// Rewrite the package imports of one file. `file` is its linked path.
pub(crate) fn lower(source: &str, file: &str, graph: &PackageGraph) -> R<String> {
    let tokens = lexer::lex(source)?;
    if let Some(token) = tokens.iter().find(|t| matches!(&t.tok, Tok::Str(s) if s.contains(PREFIX))) {
        return Err(err(token.pos, "E_RESERVED", format!("'{PREFIX}' is a folder name of the compiler")));
    }
    let own = &graph.owner(file).0.manifest;
    let mut edits = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        // Imports stand before every declaration, after an optional `use`.
        if word(tokens.get(at), "use") {
            at = tokens.iter().position(|t| t.tok == Tok::Semi).map_or(tokens.len(), |i| i + 1);
            continue;
        }
        if !word(tokens.get(at), "import") { break; }
        let end = (at..tokens.len()).find(|&i| matches!(tokens[i].tok, Tok::Semi | Tok::Eof)).unwrap_or(tokens.len() - 1);
        let from = (at + 1..end).find(|&i| word(tokens.get(i), "from") && word(tokens.get(i + 1), "pkg"));
        let start = at;
        at = end + 1;
        let Some(from) = from else { continue };
        let pos = tokens[start].pos;
        if matches!(tokens.get(from + 2).map(|t| &t.tok), Some(Tok::Str(s)) if is_legacy_own(s, own)) { continue; }

        // The shared parser wants a kind and does not know `default`.
        let mut clause = tokens[start + 1..=end].to_vec();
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
        let (import, _) = import_v2::parse_mixed(&clause, 0)?;
        let Source::Package(text) = &import.source else {
            return Err(err(pos, "E_SYNTAX", "expected a package name after pkg"));
        };
        let name = text.split('/').next().unwrap_or(text);
        if name == own.name {
            return Err(err(pos, "E_PACKAGE_UNDECLARED", format!("'{name}' is this package. Import its files by path, as in \"+src/file.atto\"")));
        }
        let target = own.dependencies.get(name).filter(|d| d.source.is_none()).and_then(|_| graph.packages.get(name))
            .ok_or_else(|| err(pos, "E_PACKAGE_UNDECLARED", format!("'{}' does not list '{}' in [dependencies]", own.name, if package_graph::name_ok(name) { name } else { text })))?;
        let mut text_out = String::new();
        for selector in &import.selectors {
            let path = if selector.path == DEFAULT { "default" } else { &selector.path };
            let at_pos = |mut d: Diagnostic| { d.pos = pos; d };
            if path == "default" && selector.kind != Kind::Namespace {
                return Err(err(pos, "E_SYNTAX", "only a namespace can be imported as 'default'"));
            }
            let link = |file: &str| graph.linked_path(name, file);
            match selector.kind {
                Kind::Namespace => {
                    let (_, file) = target.manifest.select(text, path).map_err(at_pos)?;
                    text_out.push_str(&format!("import * as {} from \"+{}\";", selector.binding, link(file)));
                }
                Kind::Module | Kind::Fnc | Kind::Class => {
                    let (file, declared) = declaration(&target.manifest, text, path, selector.kind).map_err(at_pos)?;
                    let (kind, binding) = match selector.kind {
                        // A module without an alias is used by its whole path.
                        Kind::Module if !selector.explicit_alias => ("module", path),
                        Kind::Module => ("module", selector.binding.as_str()),
                        Kind::Fnc => ("fnc", selector.binding.as_str()),
                        _ => ("class", selector.binding.as_str()),
                    };
                    if selector.kind != Kind::Module && declared.contains('.') {
                        return Err(err(pos, "E_PACKAGE_NAMESPACE", format!("'{name}' has no declaration '{declared}'")));
                    }
                    text_out.push_str(&format!("import {kind} {declared} as {binding} from \"+{}\";", link(file)));
                }
                _ => return Err(err(pos, "E_UNSUPPORTED", "this compiler links namespace, module, fnc and class imports from packages")),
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
