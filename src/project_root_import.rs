//! The parts of static imports v2 that every linker shares: `"+src/x.atto"`
//! paths, `ns` for `namespace`, the default import kind, and no `$` in a path.
//! Rules: atto-spec language/import-path-resolution-v1.md and static-imports-v2.md.

use crate::lexer::{Tok, Token};
use crate::{Diagnostic, Pos};
use std::borrow::Cow;
use std::path::Path;

/// A string that names a file: `./x`, `../x` or `+x`.
pub(crate) fn is_file(source: &str) -> bool {
    source.starts_with("./") || source.starts_with("../") || source.starts_with('+')
}

/// For `+src/x.atto`, the path below the package root. `None` for any other source.
pub(crate) fn below_root(source: &str, pos: Pos) -> Result<Option<&str>, Diagnostic> {
    let Some(path) = source.strip_prefix('+') else { return Ok(None) };
    let part_ok = |part: &str| !matches!(part, "" | "." | "..")
        && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if path.split('/').all(part_ok) { return Ok(Some(path)); }
    Err(Diagnostic::new(pos, "E_IMPORT_PATH",
        "a path from the package root is written \"+folder/file.atto\": letters, digits, '_', '-', '.' and single '/' only"))
}

/// A path whose last part has no extension means the `.atto` file.
pub(crate) fn with_extension(path: &str) -> Cow<'_, str> {
    let last = path.rsplit('/').next().unwrap_or(path);
    if last.is_empty() || last.contains('.') { Cow::Borrowed(path) } else { Cow::Owned(format!("{path}.atto")) }
}

/// Every component of an import must equal its directory entry. macOS and Windows
/// open `Lib.atto` for `lib.atto`, and the same source would then fail on Linux
/// (language/import-path-resolution-v1.md, section 2).
pub fn require_exact_spelling(root: &Path, path: &Path) -> std::io::Result<()> {
    let mut directory = root.to_path_buf();
    for component in path.components() {
        let name = component.as_os_str();
        let (mut exact, mut similar) = (false, None);
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?.file_name();
            if entry == name { exact = true; break; }
            if entry.to_string_lossy().to_lowercase() == name.to_string_lossy().to_lowercase() {
                similar = Some(entry);
            }
        }
        if !exact {
            let found = match similar {
                Some(entry) => format!("'{}'", entry.to_string_lossy()),
                // A missing file keeps its own error. The disk can also open a name
                // it lists differently, such as another Unicode form.
                None => std::fs::symlink_metadata(directory.join(name)).map(|_| "different".into())?,
            };
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied,
                format!("import spells '{}', but the name on disk is {found}", name.to_string_lossy())));
        }
        directory.push(name);
    }
    Ok(())
}

/// The first folder on the way to a file that holds its own manifest. It is
/// another package, which a file import may not enter (section 3).
pub fn nested_package(root: &Path, file: &Path) -> Option<std::path::PathBuf> {
    let mut folder = std::path::PathBuf::new();
    for component in file.parent()?.components() {
        folder.push(component);
        let nested = [".atto.pkg.toml", ".ores.pkg.toml"].iter()
            .any(|marker| std::fs::symlink_metadata(root.join(&folder).join(marker)).is_ok());
        if nested { return Some(folder); }
    }
    None
}

/// Position of the first `+` source, for callers that know there is no manifest.
pub fn first(source: &str) -> Option<Pos> {
    let tokens = crate::lexer::lex(source).ok()?;
    tokens.windows(2).find(|w| is_word(&w[0], "from") && matches!(&w[1].tok, Tok::Str(s) if s.starts_with('+')))
        .map(|w| w[1].pos)
}

fn is_word(token: &Token, word: &str) -> bool {
    matches!(&token.tok, Tok::Ident(s) if s == word)
}

/// Rewrite the import statements of a token stream to their explicit forms.
/// Positions stay those of the source, so linkers can still cut statements out.
pub(crate) fn normalize(tokens: &mut Vec<Token>) -> Result<(), Diagnostic> {
    let mut at = 0;
    while at < tokens.len() {
        let starts = is_word(&tokens[at], "import") && (at == 0
            || matches!(tokens[at - 1].tok, Tok::Semi | Tok::RBrace) || is_word(&tokens[at - 1], "end"));
        if !starts { at += 1; continue; }
        let end = (at..tokens.len()).find(|&i| tokens[i].tok == Tok::Semi).unwrap_or(tokens.len());
        for i in at + 1..end {
            // `ns` is a kind only before a name or a group: `import ns from` names a namespace.
            let kind_place = i == at + 1 || matches!(tokens[i - 1].tok, Tok::Comma | Tok::LBrace | Tok::LParen | Tok::LBracket);
            let before_name = match tokens.get(i + 1).map(|t| &t.tok) {
                Some(Tok::Ident(s)) => !matches!(s.as_str(), "from" | "as"),
                Some(Tok::LParen | Tok::LBracket | Tok::LBrace) => true,
                _ => false,
            };
            if kind_place && before_name && is_word(&tokens[i], "ns") {
                tokens[i].tok = Tok::Ident("namespace".to_owned());
            }
        }
        let source = (at + 1..end).rev().find(|&i| matches!(tokens[i].tok, Tok::Str(_)));
        if let Some(i) = source {
            let Tok::Str(text) = &tokens[i].tok else { unreachable!() };
            if text.contains('$') {
                return Err(Diagnostic::new(tokens[i].pos, "E_IMPORT_PATH",
                    "an import path is fixed text: '$' is not allowed in it"));
            }
            // `import demo from "+src/demo.atto"` names a namespace. The same
            // form with "./" keeps its older meaning, a function.
            let name_first = is_word(&tokens[i - 1], "from") && matches!(&tokens[at + 1].tok, Tok::Ident(s) if s != "pkg")
                && !crate::import_v2::kind_token(tokens, at + 1);
            if text.starts_with('+') && name_first {
                let pos = tokens[at + 1].pos;
                tokens.insert(at + 1, Token { tok: Tok::Ident("namespace".to_owned()), pos });
            }
        }
        at = end;
    }
    Ok(())
}
