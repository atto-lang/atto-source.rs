//! Bounded single-file export declarations and unlinked foreign prototypes.
//! This is not a package linker or a foreign-function runtime.
//! Public exports add deterministic Wasm metadata; private/package entries
//! cannot be imported as host functions.
use std::collections::BTreeSet;
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::module_lower::ModuleDecl;
type R<T> = Result<T, Diagnostic>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visibility { Public, Package }
#[derive(Clone, Debug)]
pub struct Export {
    pub name: String,
    pub kind: &'static str,
    pub visibility: Visibility,
    pub pos: Pos,
}
pub struct Lowered { pub tokens: Vec<Token>, pub exports: Vec<Export> }
fn word(t: &[Token], i: usize, value: &str) -> bool {
    matches!(t.get(i).map(|x| &x.tok), Some(Tok::Ident(s)) if s == value)
}
fn error(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}
fn name(t: &[Token], i: usize) -> R<String> {
    match t.get(i) {
        Some(Token { tok: Tok::Ident(n), .. }) if n.len() <= 96
            && !matches!(n.as_str(), "pub" | "export" | "class" | "fnc" | "as" | "end") =>
            Ok(n.clone()),
        Some(x) => Err(error(x.pos, "E_SYNTAX", "expected bounded export identifier")),
        None => Err(error(Pos { line: 1, col: 1 }, "E_EOF", "missing export name")),
    }
}
/// Resolve exports against the checked parser's actual declaration table,
/// not arbitrary tokens: a class member named Foo is NOT a top-level fnc
/// Foo, and a foreign prototype never grants source-level export authority.
pub fn resolve_exports(exports: &mut [Export], parsed: &crate::ast::Program) -> R<()> {
    resolve_exports_with_modules(exports, parsed, &[])
}

/// Resolve a file-owned module export only from a checked module declaration.
/// Module imports never grant re-export authority to their consumer.
pub fn resolve_exports_with_modules(
    exports: &mut [Export],
    parsed: &crate::ast::Program,
    modules: &[ModuleDecl],
) -> R<()> {
    for export in exports {
        let class_count = parsed.classes.iter()
            .filter(|c| c.name == export.name && !c.state_container).count();
        if parsed.funcs.iter().any(|f| f.name == export.name && f.params.iter().any(|p| p.omittable)) {
            return Err(error(export.pos, "E_UNSUPPORTED",
                "omittable functions require a versioned export ABI; direct-only profile"));
        }
        let fnc_count = parsed.funcs.iter()
            .filter(|f| f.name == export.name).count();
        let module_count = modules.iter().filter(|m| m.name == export.name).count();
        let matches = class_count + fnc_count + module_count;
        if matches == 0 {
            return Err(error(export.pos, "E_UNBOUND",
                format!("export '{}' has no file-local declaration", export.name)));
        }
        if matches != 1 {
            return Err(error(export.pos, "E_DUPLICATE",
                format!("export '{}' is ambiguous without an arity-qualified export", export.name)));
        }
        let kind = if class_count == 1 {
            "class"
        } else if module_count == 1 {
            "module"
        } else {
            "fnc"
        };
        if !export.kind.is_empty() && export.kind != kind {
            return Err(error(export.pos, "E_TYPE", "export declaration kind mismatch"));
        }
        if kind == "module" && export.visibility == Visibility::Package
            && modules.iter().any(|m| m.name == export.name && m.inline_public)
        {
            return Err(error(export.pos, "E_VISIBILITY",
                "public module declaration cannot be downgraded to pub[pkg]"));
        }
        export.kind = kind;
    }
    Ok(())
}
fn external_prototype(t: &[Token], start: usize) -> R<(usize, String)> {
    let p = t[start].pos;
    if !word(t, start + 1, "fnc") {
        return Err(error(p, "E_UNSUPPORTED", "only unlinked external fnc prototypes are recognized"));
    }
    let id = name(t, start + 2)?;
    let mut i = start + 3;
    if t.get(i).map(|x| &x.tok) != Some(&Tok::LParen) {
        return Err(error(p, "E_SYNTAX", "external fnc requires parameter list"));
    }
    let mut level = 0usize;
    loop {
        match t.get(i).map(|x| &x.tok) {
            Some(Tok::LParen) => level += 1,
            Some(Tok::RParen) => {
                if level == 0 { return Err(error(p, "E_SYNTAX", "invalid external parentheses")); }
                level -= 1;
                if level == 0 { i += 1; break; }
            },
            Some(Tok::Eof) | None => return Err(error(p, "E_EOF", "unclosed external prototype")),
            _ => {}
        }
        if level > 32 { return Err(error(p, "E_NESTING", "external signature nesting limit")); }
        i += 1;
    }
    if !matches!(t.get(i).map(|x| &x.tok), Some(Tok::Colon | Tok::Arrow)) {
        return Err(error(p, "E_SYNTAX", "external prototype needs result annotation"));
    }
    i += 1;
    if !matches!(t.get(i).map(|x| &x.tok), Some(Tok::Ident(_))) {
        return Err(error(p, "E_SYNTAX", "external prototype needs a result type"));
    }
    i += 1;
    if t.get(i).map(|x| &x.tok) != Some(&Tok::Semi) {
        return Err(error(p, "E_UNSUPPORTED", "external definitions and foreign ABI calls remain unsupported"));
    }
    Ok((i + 1, id))
}
/// Parse exactly one file-level export directive. The linked-source
/// resolver uses this same grammar before erasing the directive so that
/// visibility checks cannot disagree with standalone source admission.
pub(crate) fn parse_export_directive(t: &[Token], start: usize) -> R<(Export, usize)> {
    let pos = t.get(start).map_or(Pos::default(), |x| x.pos);
    if !word(t, start, "export") || !word(t, start + 1, "pub") {
        return Err(error(pos, "E_SYNTAX", "export requires pub or pub[pkg]"));
    }
    let mut j = start + 2;
    let visibility = if t.get(j).map(|x| &x.tok) == Some(&Tok::LBracket) {
        if !word(t, j + 1, "pkg") || t.get(j + 2).map(|x| &x.tok) != Some(&Tok::RBracket) {
            return Err(error(pos, "E_SYNTAX", "only pub[pkg] package visibility is supported"));
        }
        j += 3;
        Visibility::Package
    } else { Visibility::Public };
    let mut kind = "";
    if word(t, j, "class") || word(t, j, "fnc") || word(t, j, "module") {
        kind = if word(t, j, "class") { "class" }
            else if word(t, j, "module") { "module" } else { "fnc" };
        j += 1;
    }
    let id = name(t, j)?;
    if t.get(j + 1).map(|x| &x.tok) != Some(&Tok::Semi) {
        return Err(error(pos, "E_SYNTAX", "export must end with semicolon"));
    }
    Ok((Export { name: id, kind, visibility, pos }, j + 2))
}

pub fn lower(t: Vec<Token>) -> R<Lowered> {
    let t = crate::namespace_units::without_package_marks(t);
    if !t.iter().any(|x| matches!(&x.tok, Tok::Ident(s)
        if matches!(s.as_str(), "export" | "external" | "internal" | "protected"))) {
        return Ok(Lowered { tokens: t, exports: vec![] });
    }
    let mut exports: Vec<Export> = Vec::new();
    let mut foreign = BTreeSet::new();
    let mut internal = BTreeSet::new();
    let marks = crate::namespace_units::internal_marks(&t);
    let mut directive_count = 0usize;
    let mut braces = 0usize;
    let mut parens = 0usize;
    let mut brackets = 0usize;
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        let pos = t[i].pos;
        if word(&t, i, "export") {
            if braces != 0 || parens != 0 || brackets != 0 {
                return Err(error(pos, "E_SCOPE", "export directives must be file-level"));
            }
            if directive_count >= 128 {
                return Err(error(pos, "E_SOURCE_LIMIT", "export budget exceeded"));
            }
            directive_count += 1;
            let (export, next) = parse_export_directive(&t, i)?;
            if let Some(previous) = exports.iter_mut().find(|e| e.name == export.name) {
                if previous.visibility != export.visibility {
                    return Err(error(pos, "E_DUPLICATE",
                        format!("conflicting export visibility for '{}'", export.name)));
                }
                if !previous.kind.is_empty() && !export.kind.is_empty()
                    && previous.kind != export.kind {
                    return Err(error(pos, "E_TYPE", "conflicting export kinds"));
                }
                // Preserve the explicit kind constraint irrespective of order.
                // Final resolution still requires a unique real local declaration.
                if previous.kind.is_empty() {
                    previous.kind = export.kind;
                }
            } else {
                exports.push(export);
            }
            // Preserve the exact directive position until the production
            // root grammar has accepted it; never erase a nested declaration.
            out.push(Token { tok: Tok::CheckedFileExport, pos });
            i = next;
            continue;
        }
        let preceding_public = (i >= 1 && word(&t, i - 1, "pub"))
            || (i >= 4 && word(&t, i - 4, "pub")
                && t[i - 3].tok == Tok::LBracket && word(&t, i - 2, "pkg")
                && t[i - 1].tok == Tok::RBracket);
        if word(&t, i, "external") {
            if preceding_public {
                return Err(error(pos, "E_VISIBILITY", "external prototype cannot be public"));
            }
            let (next, foreign_name) = external_prototype(&t, i)?;
            if !foreign.insert(foreign_name) {
                return Err(error(pos, "E_DUPLICATE", "duplicate external prototype"));
            }
            i = next;
            continue;
        }
        if word(&t, i, "internal") {
            if preceding_public || word(&t, i + 1, "pub") {
                return Err(error(pos, "E_VISIBILITY", "internal declaration cannot be public"));
            }
            // The keyword belongs to a file's own declarations. Members are
            // private without it.
            let Some(name) = marks.get(&i) else {
                return Err(error(pos, "E_VISIBILITY", "internal marks a top-level function, type or module"));
            };
            if word(&t, i + 1, "define") && word(&t, i + 2, "pub") {
                return Err(error(pos, "E_VISIBILITY", "internal declaration cannot be public"));
            }
            internal.insert(name.clone());
            i += 1;
            continue;
        }
        if word(&t, i, "protected") {
            if !word(&t, i + 1, "final") {
                return Err(error(pos, "E_UNSUPPORTED", "protected field requires final class-only profile"));
            }
            out.push(Token { tok: Tok::Ident("private".into()), pos });
            i += 1;
            continue;
        }
        if t[i].tok == Tok::Colon && out.len() >= 4 {
            let n = out.len();
            if word(&out, n - 4, "private") && word(&out, n - 3, "let") &&
                matches!(out[n - 2].tok, Tok::Ident(_)) &&
                matches!(out[n - 1].tok, Tok::Ident(_)) {
                out.push(Token { tok: Tok::Assign, pos });
                i += 1;
                continue;
            }
        }
        match t[i].tok {
            Tok::LBrace => braces += 1,
            Tok::RBrace => braces = braces.saturating_sub(1),
            Tok::LParen => parens += 1,
            Tok::RParen => parens = parens.saturating_sub(1),
            Tok::LBracket => brackets += 1,
            Tok::RBracket => brackets = brackets.saturating_sub(1),
            _ => {}
        }
        out.push(t[i].clone());
        i += 1;
    }
    for x in &out {
        if let Tok::Ident(n) = &x.tok {
            if foreign.contains(n) {
                return Err(error(x.pos, "E_UNSUPPORTED",
                    format!("foreign prototype '{n}' cannot be referenced without a validated ABI")));
            }
        }
    }
    for export in &exports {
        if internal.contains(&export.name) {
            return Err(error(export.pos, "E_VISIBILITY",
                format!("internal declaration '{}' cannot be exported", export.name)));
        }
    }
    // Export-name resolution is deferred to resolve_exports after parsing.
    // A token sweep cannot prove source-level class/function membership.
    let mut lowered = Vec::with_capacity(out.len() + exports.len());
    for j in 0..out.len() {
        if word(&out, j, "define") && word(&out, j + 1, "class") {
            if let Some(Tok::Ident(id)) = out.get(j + 2).map(|x| &x.tok) {
                if exports.iter().any(|e| e.name == *id && e.kind == "class" &&
                       e.visibility == Visibility::Public) &&
                    !(j > 0 && word(&out, j - 1, "pub")) {
                    lowered.push(Token { tok: Tok::Ident("pub".into()), pos: out[j].pos });
                }
            }
        }
        lowered.push(out[j].clone());
    }
    Ok(Lowered { tokens: lowered, exports })
}
fn leb(bytes: &mut Vec<u8>, mut v: usize) {
    while v >= 128 { bytes.push((v as u8 & 127) | 128); v >>= 7; }
    bytes.push(v as u8);
}
/// Versioned and deterministic checked metadata; never a host Wasm export.
pub fn metadata(bytes: &mut Vec<u8>, exports: &[Export]) {
    if exports.is_empty() { return; }
    let section_name = b"atto.visibility.profile.v1";
    let mut section = vec![];
    leb(&mut section, section_name.len());
    section.extend_from_slice(section_name);
    leb(&mut section, exports.len());
    for e in exports {
        leb(&mut section, e.name.len());
        section.extend_from_slice(e.name.as_bytes());
        section.push(match e.visibility { Visibility::Public => 1, Visibility::Package => 2 });
        section.push(match e.kind { "class" => 1, "module" => 3, _ => 2 });
    }
    bytes.push(0);
    leb(bytes, section.len());
    bytes.extend_from_slice(&section);
}

#[cfg(test)]
mod export_directive_contract_tests {
    use super::{lower, parse_export_directive, Visibility};
    use crate::lexer::lex;

    #[test]
    fn export_directive_parser_matches_standalone_lowering() {
        for (source, kind, visibility) in [
            ("export pub module Math;", "module", Visibility::Public),
            ("export pub fnc square;", "fnc", Visibility::Public),
            ("export pub[pkg] class Widget;", "class", Visibility::Package),
            ("export pub Thing;", "", Visibility::Public),
        ] {
            let tokens = lex(source).unwrap();
            let (parsed, next) = parse_export_directive(&tokens, 0).unwrap();
            assert_eq!(tokens[next].tok, crate::lexer::Tok::Eof);
            assert_eq!(parsed.kind, kind);
            assert_eq!(parsed.visibility, visibility);
            let lowered = lower(tokens).unwrap();
            assert_eq!(lowered.exports.len(), 1);
            assert_eq!(lowered.exports[0].name, parsed.name);
            assert_eq!(lowered.exports[0].kind, parsed.kind);
            assert_eq!(lowered.exports[0].visibility, parsed.visibility);
        }
    }

    #[test]
    fn malformed_export_directives_remain_fail_closed() {
        for source in [
            "export pub[other] module Math;",
            "export pub module Math",
            "export module Math;",
            "export pub module;",
            "export pub[pkg fnc name;",
        ] {
            let tokens = lex(source).unwrap();
            assert!(parse_export_directive(&tokens, 0).is_err(), "{source}");
            assert!(lower(tokens).is_err(), "{source}");
        }
    }
}
