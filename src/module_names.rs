//! Dotted module names (atto-spec import-selectors-v1, sections 2 and 4).
//!
//! `define module foo.bar.baz as ... end` declares one flat logical name. It
//! is not nested in `foo.bar`, and no prefix has to exist. Every declared or
//! imported dotted path becomes one identifier token, both in its header and
//! where it qualifies a member. A file without one keeps its exact tokens.
use std::collections::{BTreeMap, BTreeSet};

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type R<T> = Result<T, Diagnostic>;
pub(crate) const MAX_COMPONENTS: usize = 8;
/// The keyword table of atto-spec chapter 16. A reserved word may follow a dot
/// in a use, but never names a declaration (chapter 01).
const RESERVED: &[&str] = &[
    "abstract", "actor", "arr", "as", "async", "await", "block", "break", "catch", "cb",
    "class", "conforms", "const", "continue", "contract", "cpu", "def", "default", "defer",
    "define", "do", "done", "elif", "else", "elseif", "end", "eq", "extends", "false", "fi",
    "finally", "fnc", "for", "from", "generator", "gpu", "if", "ifnot", "impl",
    "implements", "import", "interface", "is", "isoactor", "let", "loop", "match",
    "matches", "module", "mut", "namespace", "nb", "neq", "new", "nlex", "null", "obj",
    "of", "over", "panic", "private", "pub", "quantum", "raise", "readch", "recover",
    "return", "routine", "rt", "select", "self", "shared", "spawn", "static", "struct",
    "super", "suspends", "switch", "then", "throw", "trait", "trap", "true", "try", "type",
    "typeof", "types", "unless", "untrusted", "val", "void", "while", "writech", "yield",
];

fn word(tokens: &[Token], at: usize) -> Option<&str> {
    match tokens.get(at).map(|t| &t.tok) {
        Some(Tok::Ident(name)) => Some(name),
        _ => None,
    }
}
fn dot(tokens: &[Token], at: usize) -> bool {
    tokens.get(at).map(|t| &t.tok) == Some(&Tok::Dot)
}

/// Number of dot-joined identifiers at `at`; zero when there is none.
fn components(tokens: &[Token], at: usize) -> usize {
    if word(tokens, at).is_none() {
        return 0;
    }
    let mut count = 1;
    while dot(tokens, at + 2 * count - 1) && word(tokens, at + 2 * count).is_some() {
        count += 1;
    }
    count
}
fn path(tokens: &[Token], at: usize, count: usize) -> String {
    (0..count).filter_map(|i| word(tokens, at + 2 * i)).collect::<Vec<_>>().join(".")
}

/// Where the contract of an actor (`receives T sends T`) ends. `at` is the
/// token after its name.
pub(crate) fn actor_contract_end(tokens: &[Token], mut at: usize) -> usize {
    for clause in ["receives", "sends"] {
        if word(tokens, at) != Some(clause) { continue; }
        at += 1 + (2 * components(tokens, at + 1)).saturating_sub(1);
        let mut depth = 0usize;
        while let Some(token) = tokens.get(at) {
            match token.tok {
                Tok::Lt => depth += 1,
                Tok::Gt => depth = depth.saturating_sub(1),
                Tok::Question => {}
                _ if depth > 0 && token.tok != Tok::Eof => {}
                _ => break,
            }
            at += 1;
        }
    }
    at
}

/// `pub actor Echo … end` and `pub actor Echo { … }` are `pub define actor Echo
/// as … end`. The linker reads that one spelling.
pub(crate) fn define_actors(tokens: &mut Vec<Token>) {
    let (mut at, mut depth) = (0usize, 0usize);
    while at < tokens.len() {
        match tokens[at].tok { Tok::LBrace => depth += 1, Tok::RBrace => depth = depth.saturating_sub(1), _ => {} }
        let head = at.saturating_sub(usize::from(at > 0 && word(tokens, at - 1) == Some("serial")));
        let before = head.checked_sub(1).and_then(|before| word(tokens, before));
        let short = depth == 0 && word(tokens, at) == Some("actor") && word(tokens, at + 1).is_some()
            && !matches!(before, Some("define" | "declare" | "import" | "spawn" | "shared" | "isolated" | "untrusted" | "persistent" | "durable"))
            && (before != Some("pub") || head < 2 || word(tokens, head - 2) != Some("define"));
        if !short { at += 1; continue; }
        let body = actor_contract_end(tokens, at + 2);
        let insert = |tokens: &mut Vec<Token>, at: usize, text: &str| {
            let pos = tokens[at.min(tokens.len() - 1)].pos;
            tokens.insert(at, Token { tok: Tok::Ident(text.into()), pos });
        };
        if tokens.get(body).map(|t| &t.tok) == Some(&Tok::LBrace) {
            let mut nested = 0usize;
            let close = (body..tokens.len()).find(|&i| {
                match tokens[i].tok { Tok::LBrace => nested += 1, Tok::RBrace => nested -= 1, _ => {} }
                nested == 0
            });
            // The parser reports a body that does not end.
            let Some(close) = close else { return };
            tokens[body].tok = Tok::Ident("as".into());
            tokens[close].tok = Tok::Ident("end".into());
        } else if word(tokens, body) != Some("as") {
            insert(tokens, body, "as");
        }
        insert(tokens, head, "define");
        at = body + 1;
    }
}

/// Reads a whole module name and returns it with the index after it.
pub(crate) fn header_name(tokens: &[Token], at: usize) -> R<(String, usize)> {
    let count = components(tokens, at);
    if count > MAX_COMPONENTS {
        return Err(Diagnostic::new(tokens[at].pos, "E_SOURCE_LIMIT", "module name exceeds eight components"));
    }
    for part in (0..count).map(|i| at + 2 * i) {
        if let Some(name) = word(tokens, part).filter(|name| RESERVED.contains(name)) {
            return Err(Diagnostic::new(tokens[part].pos, "E_RESERVED", format!(
                "'{name}' is a reserved word and cannot be used in a module name")));
        }
    }
    Ok((path(tokens, at, count), at + (2 * count).saturating_sub(1)))
}

/// The longest known path at `at` that qualifies a member, with its component
/// count. A name after a dot is a member, never the start of a module path.
pub(crate) fn qualifier(tokens: &[Token], at: usize, known: impl Fn(&str) -> bool) -> Option<(String, usize)> {
    if at > 0 && dot(tokens, at - 1) {
        return None;
    }
    (1..=components(tokens, at).min(MAX_COMPONENTS)).rev()
        .filter(|count| dot(tokens, at + 2 * count - 1))
        .map(|count| (path(tokens, at, count), count))
        .find(|(name, _)| known(name))
}

/// Joins the module names of one file. `imported` holds the names its import
/// lines bind, because those lines are not part of `tokens`.
pub(crate) fn join<'a>(tokens: Vec<Token>, imported: impl IntoIterator<Item = &'a str>) -> R<Vec<Token>> {
    let mut known: BTreeSet<String> = imported.into_iter().map(str::to_owned).collect();
    let mut declared_here = BTreeSet::new();
    let mut heads = BTreeMap::new();
    for at in 0..tokens.len() {
        let declared = word(&tokens, at) == Some("define")
            || at > 0 && word(&tokens, at) == Some("pub") && word(&tokens, at - 1) == Some("define");
        if !declared || word(&tokens, at + 1) != Some("module") || word(&tokens, at + 2).is_none() {
            continue;
        }
        let (name, end) = header_name(&tokens, at + 2)?;
        heads.insert(at + 2, end);
        declared_here.insert(name.clone());
        known.insert(name);
    }
    if declared_here.is_empty() && !known.iter().any(|name| name.contains('.')) {
        return Ok(tokens);
    }
    let mut joined = Vec::with_capacity(tokens.len());
    let mut scopes = Scopes::default();
    let mut at = 0;
    while at < tokens.len() {
        let token = &tokens[at];
        scopes.enter(&tokens, at)?;
        let Some(name) = word(&tokens, at) else {
            joined.push(token.clone());
            at += 1;
            continue;
        };
        let end = if let Some(end) = heads.get(&at) {
            *end
        } else if let Some((module, count)) = qualifier(&tokens, at, |name| known.contains(name)) {
            // A plain import alias has its own shadowing rules in the linker.
            if count > 1 || declared_here.contains(&module) {
                scopes.used.push((name, token.pos));
            }
            at + 2 * count - 1
        } else {
            let called = tokens.get(at + 1).map(|t| &t.tok) == Some(&Tok::LParen);
            if (at == 0 || !dot(&tokens, at - 1)) && !called {
                scopes.name(name);
            }
            at + 1
        };
        let count = (end - at + 1) / 2;
        joined.push(Token { tok: Tok::Ident(path(&tokens, at, count)), pos: token.pos });
        at = end;
    }
    scopes.finish_class()?;
    Ok(joined)
}

/// The names that could also own a dotted path: the parameters and locals of
/// one callable, and the fields of the class around it. Methods need no
/// keyword, so inside a class a callable also ends where its body closes.
/// Neither reading of such a path may win silently. A callable that does not
/// use the path keeps the name free.
#[derive(Default)]
struct Scopes<'a> {
    used: Vec<(&'a str, Pos)>,
    names: BTreeSet<&'a str>,
    depth: usize,
    parens: usize,
    class_header: bool,
    class: Option<Class<'a>>,
}

#[derive(Default)]
struct Class<'a> {
    /// Brace depth of the class members.
    depth: usize,
    used: Vec<(&'a str, Pos)>,
    fields: BTreeSet<&'a str>,
}

impl<'a> Scopes<'a> {
    fn enter(&mut self, tokens: &'a [Token], at: usize) -> R<()> {
        let named = word(tokens, at + 1).is_some();
        match &tokens[at].tok {
            Tok::Ident(name) => match name.as_str() {
                "define" => self.finish_class()?,
                // `spawn actor receives …`: still the callable around it.
                "actor" if spawned(tokens, at) => {}
                "class" | "actor" | "struct" if named => {
                    self.finish_class()?;
                    self.class_header = true;
                }
                "as" if self.class_header => self.open_class(),
                "fnc" | "routine" | "mtd" if named => self.finish()?,
                "pub" | "private" if self.class.is_some() => self.finish()?,
                "end" if self.member_level() => self.finish_class()?,
                _ => {}
            },
            Tok::LParen | Tok::LBracket => self.parens += 1,
            Tok::RParen | Tok::RBracket => self.parens = self.parens.saturating_sub(1),
            Tok::LBrace => {
                self.depth += 1;
                if self.class_header {
                    self.open_class();
                }
            }
            Tok::RBrace => {
                self.depth = self.depth.saturating_sub(1);
                if self.class.as_ref().is_some_and(|class| self.depth < class.depth) {
                    self.finish_class()?;
                } else if self.member_level() {
                    self.finish()?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn open_class(&mut self) {
        self.class_header = false;
        self.class = Some(Class { depth: self.depth, ..Class::default() });
    }
    fn member_level(&self) -> bool {
        self.parens == 0 && self.class.as_ref().is_some_and(|class| class.depth == self.depth)
    }
    fn name(&mut self, name: &'a str) {
        let member = self.member_level();
        match &mut self.class {
            Some(class) if member => class.fields.insert(name),
            _ => self.names.insert(name),
        };
    }
    /// Ends one callable. Its paths still count against the class's fields.
    fn finish(&mut self) -> R<()> {
        reject_ambiguous(&self.used, &self.names)?;
        self.names.clear();
        if let Some(class) = &mut self.class {
            class.used.append(&mut self.used);
        }
        self.used.clear();
        Ok(())
    }
    fn finish_class(&mut self) -> R<()> {
        self.finish()?;
        self.class_header = false;
        self.class.take().map_or(Ok(()), |class| reject_ambiguous(&class.used, &class.fields))
    }
}

/// Is the `actor` at `at` written inside a spawn expression?
pub(crate) fn spawned(tokens: &[Token], at: usize) -> bool {
    let before = |n: usize| at.checked_sub(n).and_then(|i| word(tokens, i));
    before(1) == Some("spawn") || before(1) == Some("serial") && before(2) == Some("spawn")
}

fn reject_ambiguous(used: &[(&str, Pos)], names: &BTreeSet<&str>) -> R<()> {
    match used.iter().find(|(root, _)| names.contains(root)) {
        Some((root, pos)) => Err(Diagnostic::new(*pos, "E_MODULE_PATH_AMBIGUOUS", format!(
            "'{root}' starts a module path and is also a name in this scope; \
             rename it or import the module with 'as'"))),
        None => Ok(()),
    }
}
