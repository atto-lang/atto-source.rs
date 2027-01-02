//! Built-in annotations and attributes: `@name(...)`, `#[name(...)]` and `#![name(...)]`.
//!
//! The names, targets and arguments come from `contracts/v1/annotation-registry-v1.txt`, which
//! every Atto compiler embeds unchanged. This file says which of them this compiler implements.
//! A name that is registered but not implemented here is an error, never ignored.
//!
//! [`resolve`] runs at the end of lexing. It turns `@override` into the `override` keyword and
//! similar, so the existing checks apply, and removes what has no effect on the program.
//! Attributes that need the syntax tree wait in a ledger until [`attach`] takes them. Only a
//! compile that holds a [`Session`] may have such attributes, and it fails in [`require_settled`]
//! when nothing took them. Every other user of the lexer gets an error, so none can drop one.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{Expr, ExprKind, Field, LambdaBody, Method, Program, Stmt, Type};
use crate::check::walk_exprs;
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use crate::module_lower::own_name;

type R<T> = Result<T, Diagnostic>;

const REGISTRY: &str = include_str!("../contracts/v1/annotation-registry-v1.txt");
const MAX_ON_ONE_DECLARATION: usize = 32;

struct Definition {
    name: &'static str,
    targets: &'static str,
    arguments: &'static str,
    repeatable: bool,
}

/// Every registered definition, with the name and aliases it answers to.
fn registry() -> impl Iterator<Item = (Vec<&'static str>, Definition)> {
    REGISTRY.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).filter_map(|line| {
        let mut part = line.split('|');
        let (name, aliases) = (part.next()?, part.next()?);
        let (targets, arguments, repeatable) = (part.next()?, part.next()?, part.next()? == "yes");
        let spellings = std::iter::once(name).chain(aliases.split(',').filter(|a| !a.is_empty())).collect();
        Some((spellings, Definition { name, targets, arguments, repeatable }))
    })
}

fn definition(word: &str) -> Option<Definition> {
    registry().find(|(spellings, _)| spellings.contains(&word)).map(|(_, d)| d)
}

/// What this compiler does with an attribute it implements.
#[derive(Clone, Copy, PartialEq)]
enum Action {
    /// The same meaning as this keyword in the declaration's header.
    Keyword(&'static str),
    /// Checked here. It changes nothing in the program.
    Erase,
    /// Needs the syntax tree: see [`attach`].
    Later,
    /// An older pass reads `@name` from the tokens.
    OlderPass,
    /// Decides which declarations and attributes the build has: see `decorations` and `excluded`.
    Config,
}

fn action(name: &str) -> Option<Action> {
    Some(match name {
        "override" => Action::Keyword("override"),
        "pure" => Action::Keyword("pure"),
        "doc" | "since" | "inline" | "cold" | "hot" => Action::Erase,
        "final" | "deprecated" | "must_use" | "allow" | "warn" | "deny" | "forbid" | "expect"
        | "supervised_by" | "turn_cycles" => Action::Later,
        "derive" => Action::Later,
        "cfg" | "cfg_attr" | "test" => Action::Config,
        "noalloc" | "nocopy" | "bind" | "requires" | "ensures" | "exactly_one_of" => Action::OlderPass,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Str(String),
    Int(u64),
    Bool(bool),
    Duration(u64),
    Name(String),
    Symbol(String),
}

type Arguments = BTreeMap<&'static str, Vec<Value>>;

/// An attribute that waits for the syntax tree.
#[derive(Clone, Debug, PartialEq)]
struct Pending {
    name: &'static str,
    pos: Pos,
    /// Name, position of the name, and position of the first token. `None` for the whole file.
    declaration: Option<(String, Pos, Pos)>,
    arguments: Arguments,
}

/// A method call that the checker resolved, or a value that a statement discarded.
enum Event {
    Method { class: String, name: String, arity: usize, pos: Pos },
    Discarded { class: String, pos: Pos },
}

thread_local! {
    static LEDGER: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
    static EVENTS: RefCell<Option<Vec<Event>>> = const { RefCell::new(None) };
    static SESSIONS: Cell<usize> = const { Cell::new(0) };
}

fn error(pos: Pos, code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

/// Held by a compile that ends in [`require_settled`], and by a scan whose source is lexed again.
pub(crate) struct Session;

pub(crate) fn session() -> Session {
    SESSIONS.with(|s| s.set(s.get() + 1));
    Session
}

impl Drop for Session {
    fn drop(&mut self) {
        let left = SESSIONS.with(|s| { s.set(s.get() - 1); s.get() });
        if left == 0 { begin(); }
    }
}

/// The complete source is lexed next, so what its pieces left behind does not count.
pub(crate) fn begin() {
    LEDGER.with(|l| l.borrow_mut().clear());
    EVENTS.with(|e| *e.borrow_mut() = None);
}

/// Called when a compile succeeds. An attribute that is still waiting was never checked.
pub(crate) fn require_settled() -> R<()> {
    match LEDGER.with(|l| std::mem::take(&mut *l.borrow_mut())).into_iter().next() {
        None => Ok(()),
        Some(p) => Err(unchecked(&p)),
    }
}

fn unchecked(p: &Pending) -> Diagnostic {
    error(p.pos, "E_ATTRIBUTE_PROFILE", format!(
        "'{}' cannot be checked in this kind of program yet, so it is refused instead of ignored", p.name))
}

/// The error for an attribute that no pass of this compiler accepts. `at` is its `@`.
pub(crate) fn refuse(at: &[Token]) -> Diagnostic {
    let pos = at.first().map_or(Pos::default(), |t| t.pos);
    match at.get(1).map(|t| &t.tok) {
        Some(Tok::Ident(name)) => refuse_name(name, pos),
        _ => error(pos, "E_ATTRIBUTE_SYNTAX", "expected a name after '@'"),
    }
}

fn refuse_name(name: &str, pos: Pos) -> Diagnostic {
    if let Some(d) = definition(name) {
        return match action(d.name) {
            None => error(pos, "E_ATTRIBUTE_UNSUPPORTED", format!(
                "'{}' is an Atto attribute that the browser compiler does not implement yet, so it is refused instead of ignored", d.name)),
            Some(_) => error(pos, "E_ATTRIBUTE_TARGET", format!("'{}' cannot be used here", d.name)),
        };
    }
    let near = registry().flat_map(|(spellings, _)| spellings)
        .map(|known| (if known.eq_ignore_ascii_case(name) { 0 } else { distance(known, name) }, known))
        .min().filter(|(d, known)| *d <= 2 && *d < known.len() / 2);
    error(pos, "E_ATTRIBUTE_UNKNOWN", match near {
        Some((_, known)) => format!("unknown attribute '{name}'; did you mean '{known}'?"),
        None => format!("unknown attribute '{name}'"),
    })
}

/// Edit distance, for the suggestion in an error.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().take(64).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

fn word(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s),
        _ => None,
    }
}

fn is(t: &[Token], i: usize, tok: Tok) -> bool { t.get(i).is_some_and(|t| t.tok == tok) }

/// The index after the group that opens at `i`.
fn after_group(t: &[Token], i: usize) -> R<usize> {
    let mut depth = 0usize;
    for (j, token) in t.iter().enumerate().skip(i) {
        match token.tok {
            Tok::LParen | Tok::LBracket | Tok::LBrace | Tok::AttrOpen => depth += 1,
            Tok::RParen | Tok::RBracket | Tok::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 { return Ok(j + 1); }
            }
            _ => {}
        }
    }
    Err(error(t[i].pos, "E_ATTRIBUTE_SYNTAX", "this attribute is not closed"))
}

/// One attribute as written. `open` is the index of `(`, if there is one.
#[derive(Clone, Copy)]
struct Written { name: usize, open: Option<usize>, pos: Pos }

fn written(t: &[Token], i: usize, pos: Pos) -> R<(Written, usize)> {
    if word(t, i).is_none_or(|w| w.starts_with('#')) {
        return Err(error(t.get(i).map_or(pos, |t| t.pos), "E_ATTRIBUTE_SYNTAX", "expected an attribute name"));
    }
    let open = is(t, i + 1, Tok::LParen).then_some(i + 1);
    let end = match open { Some(o) => after_group(t, o)?, None => i + 1 };
    Ok((Written { name: i, open, pos }, end))
}

/// The items of `#[a, b(c)]`, whose opening token is at `i`.
fn bracket(t: &[Token], i: usize, out: &mut Vec<Written>) -> R<usize> {
    let mut at = i + 1;
    loop {
        let (item, next) = written(t, at, t.get(at).map_or(t[i].pos, |t| t.pos))?;
        out.push(item);
        at = next;
        if is(t, at, Tok::Comma) { at += 1; }
        else if !is(t, at, Tok::RBracket) {
            return Err(error(t.get(at).map_or(t[i].pos, |t| t.pos), "E_ATTRIBUTE_SYNTAX", "expected ',' or ']' in this attribute list"));
        }
        if is(t, at, Tok::RBracket) { return Ok(at + 1); }
    }
}

/// A declaration can start after this token. `int @x = 1;` and a parameter's `@once` cannot.
fn at_declaration_start(before: Option<&Token>) -> bool {
    match before.map(|t| &t.tok) {
        None | Some(Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::CheckedFileExport) => true,
        Some(Tok::Ident(w)) => matches!(w.as_str(), "end" | "as" | "begin"),
        _ => false,
    }
}

/// Whether `i` is between the variants of an enum.
fn in_enum(t: &[Token], i: usize) -> bool {
    (1..i).rev().find(|at| word(t, *at) == Some("enum") && matches!(word(t, at - 1), Some("define" | "pub" | "private")))
        .is_some_and(|at| crate::enum_scope::own_names(t, at + 1).is_none_or(|(end, _)| end > i))
}

/// Whether `i` is in the body of a function: the innermost open `{` does not belong to a type or module.
fn in_body(t: &[Token], i: usize) -> bool {
    let mut closed = 0usize;
    let Some(open) = (0..i).rev().find(|at| match t[*at].tok {
        Tok::RBrace => { closed += 1; false }
        Tok::LBrace if closed > 0 => { closed -= 1; false }
        Tok::LBrace => true,
        _ => false,
    }) else { return false };
    !(0..open).rev().take_while(|at| !matches!(t[*at].tok, Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::RParen))
        .any(|at| matches!(word(t, at), Some("class" | "struct" | "record" | "enum" | "trait" | "interface" | "actor" | "supervisor" | "module" | "protocol")))
}

/// The attributes in front of one declaration, from `i`, and the index of the declaration.
/// `None` when the source there is a constant, such as `@voltage = 12;`.
fn decorations(t: &[Token], mut i: usize) -> R<Option<(Vec<Written>, usize)>> {
    let (mut items, mut bracketed) = (Vec::new(), false);
    loop {
        if is(t, i, Tok::AttrOpen) {
            i = bracket(t, i, &mut items)?;
            bracketed = true;
            expand(t, &mut items)?;
        } else if is(t, i, Tok::At) {
            // `@ x = 1`, `@x: int = 1` and `@mut x = 1` are constants.
            if word(t, i + 1).is_none_or(|w| w == "mut") { break; }
            let (item, next) = written(t, i + 1, t[i].pos)?;
            if item.open.is_none() && matches!(t.get(next).map(|t| &t.tok), Some(Tok::Assign | Tok::Colon)) { break; }
            items.push(item);
            i = next;
            expand(t, &mut items)?;
        } else { break; }
        if items.len() > MAX_ON_ONE_DECLARATION {
            return Err(error(t[i].pos, "E_SOURCE_LIMIT", "too many attributes on one declaration"));
        }
    }
    let ours = |w: &Written| word(t, w.name).and_then(definition).and_then(|d| action(d.name))
        .is_some_and(|a| a != Action::OlderPass);
    // Leave a run that only older passes read exactly as it was.
    Ok((bracketed || items.iter().any(ours)).then_some((items, i)))
}

/// Replaces each `cfg_attr(condition, attributes)` with its attributes, or with nothing.
fn expand(t: &[Token], items: &mut Vec<Written>) -> R<()> {
    let config = crate::build_config::current();
    let mut i = 0;
    while i < items.len() {
        if word(t, items[i].name) != Some("cfg_attr") { i += 1; continue; }
        let w = items.remove(i);
        let (condition, mut at) = condition(t, &w)?;
        let active = config.holds(condition, w.pos)?;
        let mut found = Vec::new();
        while is(t, at, Tok::Comma) {
            if is(t, at + 1, Tok::RParen) && !found.is_empty() { break; }
            let (mut item, next) = written(t, at + 1, w.pos)?;
            item.pos = w.pos;
            // An inactive name is not used, but it is still a name.
            let name = word(t, item.name).unwrap_or_default();
            if definition(name).is_none() { return Err(refuse_name(name, t[item.name].pos)); }
            found.push(item);
            at = next;
        }
        if found.is_empty() {
            return Err(error(w.pos, "E_ATTRIBUTE_ARGUMENT", "'cfg_attr' needs a condition and then at least one attribute"));
        }
        if active { items.splice(i..i, found); }
        if items.len() > MAX_ON_ONE_DECLARATION {
            return Err(error(w.pos, "E_SOURCE_LIMIT", "too many attributes on one declaration"));
        }
    }
    Ok(())
}

/// The tokens of a `cfg` or `cfg_attr` condition, and the index after them.
fn condition<'a>(t: &'a [Token], w: &Written) -> R<(&'a [Token], usize)> {
    let needs = || error(w.pos, "E_ATTRIBUTE_ARGUMENT", "write a condition, such as cfg(test)");
    let open = w.open.ok_or_else(needs)?;
    let close = after_group(t, open)? - 1;
    let (mut end, mut depth) = (open + 1, 0usize);
    while end < close && !(depth == 0 && t[end].tok == Tok::Comma) {
        match t[end].tok { Tok::LParen => depth += 1, Tok::RParen => depth = depth.saturating_sub(1), _ => {} }
        end += 1;
    }
    if end == open + 1 { return Err(needs()); }
    Ok((&t[open + 1..end], end))
}

/// Whether every `cfg` in `items` holds. All of them are checked, also after one that does not.
fn included(t: &[Token], items: &[Written]) -> R<bool> {
    let config = crate::build_config::current();
    let mut included = true;
    for w in items.iter().filter(|w| word(t, w.name) == Some("cfg")) {
        let (tokens, end) = condition(t, w)?;
        if !is(t, end, Tok::RParen) {
            return Err(error(t[end].pos, "E_ATTRIBUTE_ARGUMENT", "'cfg' has one condition; join two with '&&'"));
        }
        included &= config.holds(tokens, w.pos)?;
    }
    Ok(included)
}

/// The index after the declaration that `head` starts.
fn declaration_end(t: &[Token], head: &Header) -> R<usize> {
    let unclear = || error(head.name_pos, "E_ATTRIBUTE_UNSUPPORTED", format!(
        "the browser compiler cannot leave out '{}', because it does not know where this form of declaration ends", head.name));
    let kind = head.targets[0];
    let mut end = match kind {
        "enum" => crate::enum_scope::own_names(t, head.end).ok_or_else(unclear)?.0,
        "class" | "struct" | "trait" | "interface" | "module" | "supervisor" => crate::namespace_units::skip_body(t, head.end, kind),
        "actor" => crate::namespace_units::skip_body(t, head.end + 1, kind),
        "fnc" | "ctor" | "field" | "import" => {
            let (mut i, callable) = (head.end + 1, matches!(kind, "fnc" | "ctor"));
            loop {
                match &t.get(i).ok_or_else(unclear)?.tok {
                    Tok::Semi => break i + 1,
                    Tok::LBrace if callable => break after_group(t, i)?,
                    Tok::LParen | Tok::LBracket | Tok::LBrace => i = after_group(t, i)?,
                    Tok::Eof | Tok::ColonColon if callable => return Err(unclear()),
                    Tok::Ident(w) if callable && matches!(w.as_str(), "as" | "begin" | "do" | "end") => return Err(unclear()),
                    Tok::Eof => return Err(unclear()),
                    _ => i += 1,
                }
            }
        }
        _ => return Err(unclear()),
    };
    if kind == "struct" && word(t, end) == Some("with") && is(t, end + 1, Tok::LBrace) { end = after_group(t, end + 1)?; }
    if end >= t.len() || !matches!(t[end - 1].tok, Tok::Semi | Tok::RBrace) && word(t, end - 1) != Some("end") {
        return Err(unclear());
    }
    Ok(end)
}

struct Header { targets: &'static [&'static str], name: String, name_pos: Pos, keywords_at: usize, end: usize }

/// What the declaration at `i` declares.
fn header(t: &[Token], i: usize) -> Option<Header> {
    let visibility = |mut k: usize| {
        while let Some("pub" | "private" | "protected") = word(t, k) {
            k += 1;
            if is(t, k, Tok::LBracket) { k += 3; }
        }
        k
    };
    let mut k = visibility(i);
    if word(t, k) == Some("define") { k = visibility(k + 1); }
    let keywords_at = k;
    let named = |targets, at: usize| Some(Header {
        targets, name: word(t, at)?.to_owned(), name_pos: t[at].pos, keywords_at, end: at });
    loop {
        match word(t, k) {
            Some("serial" | "shared" | "isolated" | "untrusted" | "durable" | "persistent" | "sealed" | "abstract"
                | "structural" | "static" | "override" | "pure" | "susp" | "suspends" | "async" | "nos" | "nosusp") => k += 1,
            Some("class") => return named(&["class"], k + 1),
            Some("struct") => return named(&["struct"], k + 1),
            Some("enum") => return named(&["enum"], k + 1),
            Some("trait") => return named(&["trait"], k + 1),
            Some("interface") => return named(&["interface"], k + 1),
            Some("actor") => return named(&["actor"], k + 1),
            Some("supervisor") => return named(&["supervisor"], k + 1),
            Some("module") => return named(&["module"], k + 1),
            Some("annotation") => return named(&["annotation"], k + 1),
            Some("import") => return Some(Header { targets: &["import"], name: "import".into(), name_pos: t[k].pos, keywords_at, end: k }),
            Some("constructor") => return Some(Header { targets: &["ctor"], name: "constructor".into(), name_pos: t[k].pos, keywords_at, end: k }),
            Some("let" | "val" | "const") => return named(&["field", "const"], k + 1),
            _ => break,
        }
    }
    // A statement is not a declaration.
    if matches!(word(t, k), Some("return" | "if" | "while" | "for" | "match" | "throw" | "try" | "break" | "continue" | "else" | "await" | "self")) {
        return None;
    }
    if matches!(word(t, k), Some("fnc" | "mtd" | "routine" | "method")) { k += 1; }
    // `mtd (Foo f) name(...)`: the receiver comes first.
    if is(t, k, Tok::LParen) { k = after_group(t, k).ok()?; }
    let open = (k..t.len().min(k + 48)).find(|j| matches!(t[*j].tok,
        Tok::LParen | Tok::Assign | Tok::Semi | Tok::LBrace | Tok::Eof))?;
    if t[open].tok != Tok::LParen {
        let at = (k..open).rev().find(|j| word(t, *j).is_some())?;
        return named(&["field", "const"], at);
    }
    let mut at = open.checked_sub(1)?;
    if t[at].tok == Tok::Gt {
        at = (k..at).rev().find(|j| t[*j].tok == Tok::Lt)?.checked_sub(1)?;
    }
    named(&["fnc", "mtd"], at)
}

fn value(t: &[Token], i: usize) -> R<(Value, usize)> {
    let token = &t[i];
    Ok((match &token.tok {
        Tok::Str(s) => Value::Str(s.clone()),
        Tok::Int(Some(n)) => Value::Int(*n),
        Tok::Duration(ms) => Value::Duration(*ms),
        Tok::Ident(w) if w == "true" || w == "false" => Value::Bool(w == "true"),
        Tok::Ident(w) => match w.strip_prefix('#') {
            Some(symbol) => Value::Symbol(symbol.to_owned()),
            None => {
                let (mut path, mut at) = (w.clone(), i + 1);
                while is(t, at, Tok::Dot) && word(t, at + 1).is_some() {
                    path = format!("{path}.{}", word(t, at + 1).unwrap_or_default());
                    at += 2;
                }
                return Ok((Value::Name(path), at));
            }
        },
        _ => return Err(error(token.pos, "E_ATTRIBUTE_ARGUMENT",
            "an attribute argument is a literal, a name or a symbol, known when the program is compiled")),
    }, i + 1))
}

fn fits(value: &Value, kind: &str) -> bool {
    match value {
        Value::Str(_) => kind == "str",
        Value::Int(_) => kind == "int",
        Value::Bool(_) => kind == "bool",
        Value::Duration(_) => kind == "duration",
        Value::Name(_) => kind == "name",
        Value::Symbol(s) => kind == "symbol" || kind.split('/').any(|k| k.strip_prefix('#') == Some(s)),
    }
}

/// Binds the written arguments to the registered ones, by position or as `name: value`.
fn arguments(t: &[Token], w: &Written, d: &Definition) -> R<Arguments> {
    let bad = |pos, m: String| error(pos, "E_ATTRIBUTE_ARGUMENT", m);
    let formals: Vec<(&'static str, &'static str, bool, bool)> = d.arguments.split(',').filter(|a| *a != "-")
        .filter_map(|a| a.split_once(':')).map(|(name, kind)| {
            let bare = kind.trim_end_matches(['?', '*']);
            (name, bare, kind.ends_with('?'), kind.ends_with('*'))
        }).collect();
    let mut bound = Arguments::new();
    if let Some(open) = w.open {
        let (mut i, mut next, mut named) = (open + 1, 0usize, false);
        while !is(t, i, Tok::RParen) {
            let pos = t[i].pos;
            let label = word(t, i).filter(|_| is(t, i + 1, Tok::Colon) || is(t, i + 1, Tok::Assign));
            let formal = if let Some(label) = label {
                named = true;
                i += 2;
                *formals.iter().find(|f| f.0 == label)
                    .ok_or_else(|| bad(pos, format!("'{}' has no argument '{label}'", d.name)))?
            } else {
                if named { return Err(bad(pos, "an argument without a name cannot follow a named one".into())); }
                let f = *formals.get(next).ok_or_else(|| bad(pos, format!("'{}' has too many arguments", d.name)))?;
                if !f.3 { next += 1; }
                f
            };
            let (v, after) = value(t, i)?;
            if !fits(&v, formal.1) {
                return Err(bad(pos, format!("'{}' of '{}' takes {}", formal.0, d.name, describe(formal.1))));
            }
            let slot = bound.entry(formal.0).or_default();
            if !slot.is_empty() && !formal.3 {
                return Err(bad(pos, format!("'{}' is given twice", formal.0)));
            }
            slot.push(v);
            i = after;
            if is(t, i, Tok::Comma) { i += 1; }
            else if !is(t, i, Tok::RParen) { return Err(bad(t[i].pos, "expected ',' or ')'".into())); }
        }
    }
    for (name, kind, optional, _) in &formals {
        if !optional && !bound.contains_key(name) {
            return Err(bad(w.pos, format!("'{}' needs '{name}', {}", d.name, describe(kind))));
        }
    }
    Ok(bound)
}

fn describe(kind: &str) -> String {
    match kind {
        "str" => "a string".into(),
        "int" => "a whole number".into(),
        "bool" => "true or false".into(),
        "duration" => "a duration such as 10s".into(),
        "name" => "a name".into(),
        "symbol" => "a symbol".into(),
        _ => kind.replace('/', " or "),
    }
}

/// Reads every attribute that this compiler implements. See the module comment.
pub(crate) fn resolve(t: Vec<Token>) -> R<Vec<Token>> {
    if !t.iter().any(|t| matches!(t.tok, Tok::At | Tok::AttrOpen | Tok::InnerAttrOpen)) { return Ok(t); }
    let mut out: Vec<Token> = Vec::with_capacity(t.len());
    let mut waiting = Vec::new();
    let mut i = 0;
    while i < t.len() {
        if t[i].tok == Tok::InnerAttrOpen {
            if !out.is_empty() {
                return Err(error(t[i].pos, "E_ATTRIBUTE_POSITION",
                    "'#![...]' applies to the whole file, so it comes before everything else in the file"));
            }
            let mut items = Vec::new();
            i = bracket(&t, i, &mut items)?;
            accept(&t, &items, None, &mut waiting)?;
            if !included(&t, &items)? { return Ok(t.into_iter().filter(|t| t.tok == Tok::Eof).collect()); }
            continue;
        }
        let run = match t[i].tok {
            Tok::AttrOpen if at_declaration_start(out.last()) => decorations(&t, i)?,
            Tok::AttrOpen => return Err(error(t[i].pos, "E_ATTRIBUTE_TARGET", "an attribute comes before a declaration")),
            Tok::At if at_declaration_start(out.last()) => decorations(&t, i)?,
            _ => None,
        };
        let Some((items, next)) = run else {
            out.push(t[i].clone());
            i += 1;
            continue;
        };
        let configured = items.iter().any(|w| word(&t, w.name) == Some("cfg"));
        if configured && in_enum(&t, i) {
            return Err(error(items[0].pos, "E_ATTRIBUTE_UNSUPPORTED", "the browser compiler does not implement 'cfg' on an enum variant yet"));
        }
        let Some(head) = header(&t, next) else {
            // Name the attribute first: a mistyped name matters more than its place.
            accept(&t, &items, None, &mut Vec::new())?;
            return Err(error(items[0].pos, "E_ATTRIBUTE_TARGET", "an attribute comes before a declaration"));
        };
        // The configuration decides first: what the build leaves out is not checked any further.
        if configured {
            if in_body(&t, i) {
                return Err(error(items[0].pos, "E_ATTRIBUTE_TARGET", "'cfg' comes before a declaration, and not inside the body of a function"));
            }
            let cfg: Vec<Written> = items.iter().filter(|w| word(&t, w.name) == Some("cfg")).copied().collect();
            accept(&t, &cfg, Some((&head, t[next].pos)), &mut Vec::new())?;
            if !included(&t, &cfg)? { i = declaration_end(&t, &head)?; continue; }
        }
        let keywords = accept(&t, &items, Some((&head, t[next].pos)), &mut waiting)?;
        if let Some(w) = items.iter().find(|w| word(&t, w.name) == Some("test")) {
            if in_body(&t, i) {
                return Err(error(w.pos, "E_ATTRIBUTE_TARGET", "a test is a 'fnc' of a file or a module"));
            }
            let case = crate::atto_test::case(&t, head.keywords_at, head.end, w.pos)?;
            if !crate::build_config::current().test { i = declaration_end(&t, &head)?; continue; }
            crate::atto_test::found(case);
        }
        for w in &items {
            let name = word(&t, w.name).and_then(definition).map_or("", |d| d.name);
            if action(name) != Some(Action::OlderPass) { continue; }
            out.push(Token { tok: Tok::At, pos: w.pos });
            out.push(Token { tok: Tok::Ident(name.to_owned()), pos: t[w.name].pos });
            if let Some(open) = w.open { out.extend_from_slice(&t[open..after_group(&t, open)?]); }
        }
        out.extend_from_slice(&t[next..head.keywords_at]);
        for (keyword, pos) in keywords {
            if (head.keywords_at..head.end).any(|k| word(&t, k) == Some(keyword)) {
                return Err(error(pos, "E_ATTRIBUTE_DUPLICATE", format!("write '@{keyword}' or '{keyword}', not both")));
            }
            out.push(Token { tok: Tok::Ident(keyword.to_owned()), pos });
        }
        i = head.keywords_at;
    }
    if SESSIONS.with(Cell::get) == 0 {
        if let Some(p) = waiting.first() { return Err(unchecked(p)); }
    }
    LEDGER.with(|l| {
        let mut ledger = l.borrow_mut();
        // The same source can be lexed more than once in one compile.
        for p in waiting { if !ledger.contains(&p) { ledger.push(p); } }
    });
    Ok(out)
}

/// Checks the attributes of one declaration, or of the file. Returns the keywords to insert.
fn accept(t: &[Token], items: &[Written], head: Option<(&Header, Pos)>, waiting: &mut Vec<Pending>)
    -> R<Vec<(&'static str, Pos)>> {
    let (mut keywords, mut seen) = (Vec::new(), BTreeSet::new());
    for w in items {
        let name = word(t, w.name).unwrap_or_default();
        let Some(d) = definition(name) else { return Err(refuse_name(name, w.pos)) };
        let Some(action) = action(d.name) else { return Err(refuse_name(name, w.pos)) };
        let targets: &[&str] = head.as_ref().map_or(&["file"], |(h, _)| h.targets);
        if !d.targets.split(',').any(|a| targets.contains(&a)) {
            return Err(error(w.pos, "E_ATTRIBUTE_TARGET", format!("'{}' cannot be used on {}; it is for {}",
                d.name, target_name(targets[0]), d.targets.split(',').map(target_name).collect::<Vec<_>>().join(", "))));
        }
        if !seen.insert(d.name) && !d.repeatable {
            return Err(error(w.pos, "E_ATTRIBUTE_DUPLICATE", format!("'{}' is given twice", d.name)));
        }
        match action {
            Action::OlderPass => {}
            Action::Config => if d.name == "test" { arguments(t, w, &d)?; },
            Action::Erase => { arguments(t, w, &d)?; }
            Action::Keyword(k) => { arguments(t, w, &d)?; keywords.push((k, w.pos)); }
            Action::Later => {
                let arguments = arguments(t, w, &d)?;
                check_arguments(d.name, &arguments, w.pos)?;
                let declaration = head.as_ref().map(|(h, start)| (h.name.clone(), h.name_pos, *start));
                if !matches!(targets[0], "file" | "fnc" | "class" | "struct" | "actor") {
                    return Err(error(w.pos, "E_ATTRIBUTE_UNSUPPORTED", format!(
                        "the browser compiler does not implement '{}' on {} yet, so it is refused instead of ignored",
                        d.name, target_name(targets[0]))));
                }
                waiting.push(Pending { name: d.name, pos: w.pos, declaration, arguments });
            }
        }
    }
    Ok(keywords)
}

fn target_name(target: &str) -> &str {
    match target {
        "fnc" => "a function",
        "mtd" => "a method",
        "ctor" => "a constructor",
        "file" => "a file",
        "param" => "a parameter",
        "const" => "a constant",
        "field" => "a field",
        "class" => "a class",
        "actor" => "an actor",
        "enum" => "an enum",
        "import" => "an import",
        "interface" => "an interface",
        "annotation" => "an annotation",
        "struct" => "a struct",
        "trait" => "a trait",
        "variant" => "an enum variant",
        "module" => "a module",
        "supervisor" => "a supervisor",
        other => other,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Lint { Deprecated, UnusedResult, Unsafe }

fn lint(name: &str) -> Option<Lint> {
    Some(match name {
        "deprecated" => Lint::Deprecated,
        "unused_result" => Lint::UnusedResult,
        "unsafe" => Lint::Unsafe,
        _ => return None,
    })
}

fn names<'a>(arguments: &'a Arguments, key: &str) -> impl Iterator<Item = &'a str> {
    arguments.get(key).into_iter().flatten().filter_map(|v| match v { Value::Name(n) => Some(n.as_str()), _ => None })
}

fn text<'a>(arguments: &'a Arguments, key: &str) -> Option<&'a str> {
    arguments.get(key)?.first().and_then(|v| match v { Value::Str(s) => Some(s.as_str()), _ => None })
}

fn check_arguments(name: &str, arguments: &Arguments, pos: Pos) -> R<()> {
    match name {
        "allow" | "warn" | "deny" | "forbid" | "expect" => for l in names(arguments, "lints") {
            match lint(l) {
                None => return Err(error(pos, "E_LINT_UNKNOWN", format!(
                    "'{l}' is not a lint of the browser compiler; it has deprecated, unused_result and unsafe"))),
                Some(Lint::Unsafe) if !matches!(name, "deny" | "forbid") => return Err(error(pos, "E_ATTRIBUTE_AUTHORITY",
                    "an attribute cannot permit unsafe code; the browser compiler always refuses it")),
                Some(_) => {}
            }
        },
        "turn_cycles" if arguments.get("cycles") == Some(&vec![Value::Int(0)]) =>
            return Err(error(pos, "E_ATTRIBUTE_ARGUMENT", "a turn takes at least 1 cycle")),
        "derive" => {
            let mut seen = BTreeSet::new();
            for name in names(arguments, "traits") {
                if name != "Eq" {
                    return Err(error(pos, "E_ATTRIBUTE_UNSUPPORTED", format!(
                        "the browser compiler cannot derive '{name}' yet; it can derive Eq")));
                }
                if !seen.insert(name) { return Err(error(pos, "E_ATTRIBUTE_DUPLICATE", format!("'{name}' is derived twice"))); }
            }
            if seen.is_empty() { return Err(error(pos, "E_ATTRIBUTE_ARGUMENT", "'derive' needs a name, such as derive(Eq)")); }
        }
        "supervised_by" => if let Some(other) = names(arguments, "supervisor").find(|n| *n != "workers") {
            return Err(error(pos, "E_SUPERVISOR_SELECTION", format!(
                "'{other}' is not a supervisor here; the only supervisor that can be selected is 'workers'")));
        },
        _ => {}
    }
    Ok(())
}

/// The checker found which method `pos` calls.
pub(crate) fn method_used(class: &str, name: &str, arity: usize, pos: Pos) {
    record(|| Event::Method { class: class.to_owned(), name: name.to_owned(), arity, pos });
}

/// The statement at `pos` discards a value of this class.
pub(crate) fn discarded(class: &str, pos: Pos) {
    record(|| Event::Discarded { class: class.to_owned(), pos });
}

fn record(event: impl FnOnce() -> Event) {
    EVENTS.with(|e| if let Some(list) = e.borrow_mut().as_mut() { list.push(event()); });
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Func, Method, Class, Actor, Contract }

struct Declaration {
    kind: Kind,
    name: String,
    arity: usize,
    pos: Pos,
    owner: Option<usize>,
    attributes: Vec<Pending>,
}

impl Declaration {
    fn get(&self, name: &str) -> Option<&Pending> { self.attributes.iter().find(|a| a.name == name) }
}

enum Target { Func(String, usize), Method, Class(String), Actor(String, bool) }

/// `statement` is the position of the statement that discards the result, if one does.
struct Use { target: Target, pos: Pos, inside: usize, statement: Option<(u32, u32)> }

/// The attributes of a parsed program, each on its declaration.
pub(crate) struct Attached {
    file: Vec<Pending>,
    declarations: Vec<Declaration>,
    /// The direct parents and traits of each class, by declaration.
    parents: BTreeMap<usize, Vec<usize>>,
    uses: Vec<Use>,
}

/// Puts each waiting attribute on its declaration, and checks the rules that need no types.
/// `None` when the program has no such attribute.
/// `lowered` holds the parents of each class whose inherited methods are already copied into it.
pub(crate) fn attach(program: &mut Program, lowered: &BTreeMap<String, Vec<String>>) -> R<Option<Attached>> {
    let waiting = LEDGER.with(|l| std::mem::take(&mut *l.borrow_mut()));
    if waiting.is_empty() { return Ok(None); }
    let mut a = Attached { file: Vec::new(), declarations: Vec::new(), parents: BTreeMap::new(), uses: Vec::new() };
    a.declare(program, lowered);
    for p in waiting {
        let Some((name, name_pos, start)) = &p.declaration else { a.file.push(p); continue };
        let mut found = false;
        // An inherited method is also in each child, at the same position.
        for d in a.declarations.iter_mut().filter(|d| own_name(&d.name) == name && (d.pos == *name_pos || d.pos == *start)) {
            d.attributes.push(p.clone());
            found = true;
        }
        if !found {
            return Err(error(p.pos, "E_ATTRIBUTE_PROFILE", format!(
                "'{}' cannot be checked on '{name}' in this kind of program yet, so it is refused instead of ignored", p.name)));
        }
    }
    a.check_final(program)?;
    a.check_levels()?;
    a.check_supervisors()?;
    a.derive(program)?;
    EVENTS.with(|e| *e.borrow_mut() = Some(Vec::new()));
    Ok(Some(a))
}

impl Attached {
    fn add(&mut self, kind: Kind, name: &str, arity: usize, pos: Pos, owner: Option<usize>) -> usize {
        self.declarations.push(Declaration { kind, name: name.to_owned(), arity, pos, owner, attributes: Vec::new() });
        self.declarations.len() - 1
    }

    fn declare(&mut self, p: &Program, lowered: &BTreeMap<String, Vec<String>>) {
        for f in &p.funcs {
            let at = self.add(Kind::Func, &f.name, f.params.len(), f.pos, None);
            self.walk(&f.body, at);
        }
        for c in &p.contracts {
            let owner = self.add(Kind::Contract, &c.name, 0, c.pos, None);
            for m in &c.methods {
                let at = self.add(Kind::Method, &m.name, m.params.len(), m.pos, Some(owner));
                self.walk(&m.body, at);
            }
        }
        for c in &p.classes {
            let owner = self.add(Kind::Class, &c.name, 0, c.pos, None);
            self.walk(&initializers(&c.fields), owner);
            if let Some(ctor) = &c.ctor { self.walk(&ctor.body, owner); }
            for m in &c.methods {
                let at = self.add(Kind::Method, &m.name, m.params.len(), m.pos, Some(owner));
                self.walk(&m.body, at);
            }
        }
        for c in &p.actors {
            let owner = self.add(Kind::Actor, &c.name, 0, c.pos, None);
            self.walk(&initializers(&c.fields), owner);
            if let Some(receive) = &c.receive { self.walk(&receive.body, owner); }
            for m in &c.methods {
                let at = self.add(Kind::Method, &m.name, m.params.len(), m.pos, Some(owner));
                self.walk(&m.body, at);
            }
        }
        for c in &p.classes {
            let parents = c.bases.iter().chain(&c.implements).map(|(name, _)| name)
                .chain(lowered.get(&c.name).into_iter().flatten()).filter_map(|name| self.type_named(name)).collect();
            if let Some(at) = self.type_named(&c.name) { self.parents.insert(at, parents); }
        }
    }

    fn type_named(&self, name: &str) -> Option<usize> {
        self.declarations.iter().position(|d| d.name == name && !matches!(d.kind, Kind::Func | Kind::Method))
    }

    fn walk(&mut self, body: &[Stmt], inside: usize) {
        let mut statements = BTreeMap::new();
        crate::check::visit_statements(body, &mut |s| if let Stmt::Expr(e) = s {
            let call = match &e.kind { ExprKind::Await(inner) => inner, _ => e };
            statements.insert(pos_key(call.pos), pos_key(e.pos));
        });
        let mut lambdas = Vec::new();
        let uses = &mut self.uses;
        walk_exprs(body, &mut |e: &Expr| {
            let target = match &e.kind {
                ExprKind::Call(name, args) => Target::Func(name.clone(), args.len()),
                ExprKind::MethodCall(..) => Target::Method,
                ExprKind::New(name, _) => Target::Class(name.clone()),
                ExprKind::Spawn(name, selected) => Target::Actor(name.clone(), *selected),
                ExprKind::Lambda { body, .. } => {
                    lambdas.push(match body {
                        LambdaBody::Block(statements) => statements.clone(),
                        LambdaBody::Statement(statement) => vec![(**statement).clone()],
                        LambdaBody::Expression(value) => vec![Stmt::Return(Some((**value).clone()), e.pos)],
                    });
                    return;
                }
                ExprKind::Task { body, .. } | ExprKind::SuspLambda { body, .. } => { lambdas.push(body.clone()); return; }
                _ => return,
            };
            uses.push(Use { target, pos: e.pos, inside, statement: statements.get(&pos_key(e.pos)).copied() });
        });
        for body in lambdas { self.walk(&body, inside); }
    }

    /// The method that a call on `class` runs, in the class itself or the nearest parent.
    fn method(&self, class: usize, name: &str, arity: usize) -> Option<usize> {
        let (mut queue, mut seen) = (vec![class], BTreeSet::new());
        while let Some(at) = queue.pop() {
            if !seen.insert(at) { continue; }
            let found = self.declarations.iter().position(|d| d.owner == Some(at) && d.name == name && d.arity == arity);
            if found.is_some() { return found; }
            queue.extend(self.parents.get(&at).into_iter().flatten().rev());
        }
        None
    }

    fn check_final(&self, p: &Program) -> R<()> {
        for class in &p.classes {
            let Some(parents) = self.type_named(&class.name).and_then(|at| self.parents.get(&at)) else { continue };
            for base in parents.iter().map(|b| &self.declarations[*b]).filter(|b| b.get("final").is_some()) {
                return Err(error(class.pos, "E_FINAL", format!("'{}' is final, so '{}' cannot extend it", base.name, class.name)));
            }
            for m in &class.methods {
                for parent in parents {
                    let Some(found) = self.final_above(*parent, m) else { continue };
                    return Err(error(m.pos, "E_FINAL", format!("'{}.{}' is final, so '{}' cannot override it",
                        self.declarations[found].name, m.name, class.name)));
                }
            }
        }
        Ok(())
    }

    /// The type at or above `from` that declares this method as final.
    fn final_above(&self, from: usize, m: &Method) -> Option<usize> {
        let (mut queue, mut seen) = (vec![from], BTreeSet::new());
        while let Some(at) = queue.pop() {
            if !seen.insert(at) { continue; }
            // At the same position it is the inherited method itself.
            if self.declarations.iter().any(|d| d.owner == Some(at) && d.name == m.name && d.arity == m.params.len()
                && d.pos != m.pos && d.get("final").is_some()) { return Some(at); }
            queue.extend(self.parents.get(&at).into_iter().flatten());
        }
        None
    }

    /// An inner declaration cannot weaken `#![forbid(...)]`.
    fn check_levels(&self) -> R<()> {
        let forbidden: Vec<&str> = self.file.iter().filter(|a| a.name == "forbid").flat_map(|a| names(&a.arguments, "lints")).collect();
        for a in self.file.iter().chain(self.declarations.iter().flat_map(|d| &d.attributes)) {
            if !matches!(a.name, "allow" | "warn" | "expect") { continue; }
            if let Some(l) = names(&a.arguments, "lints").find(|l| forbidden.contains(l)) {
                return Err(error(a.pos, "E_LINT_FORBIDDEN", format!("the file forbids '{l}', so '{}' cannot weaken it", a.name)));
            }
        }
        Ok(())
    }

    /// `@supervised_by(workers)`: each spawn names the supervisor.
    fn check_supervisors(&self) -> R<()> {
        for u in &self.uses {
            let Target::Actor(name, false) = &u.target else { continue };
            if self.type_named(name).is_some_and(|a| self.declarations[a].get("supervised_by").is_some()) {
                return Err(error(u.pos, "E_SUPERVISOR_REQUIRED", format!(
                    "'{name}' is supervised by 'workers', so each spawn says so: spawn {name}() under workers")));
            }
        }
        Ok(())
    }

    /// `derive(Eq)` adds `pub equals(T other): bool`, which compares every field.
    fn derive(&self, p: &mut Program) -> R<()> {
        for d in self.declarations.iter().filter(|d| d.kind == Kind::Class) {
            let mut wanted = d.attributes.iter().filter(|a| a.name == "derive");
            let Some(a) = wanted.next() else { continue };
            if let Some(again) = wanted.next() {
                return Err(error(again.pos, "E_ATTRIBUTE_DUPLICATE", "'Eq' is derived twice"));
            }
            let Some(at) = p.classes.iter().position(|c| c.name == d.name) else { return Err(unchecked(a)) };
            let class = &p.classes[at];
            if let Some(own) = class.methods.iter().find(|m| m.name == "equals") {
                return Err(error(own.pos, "E_DUPLICATE", format!(
                    "'{}' derives Eq, which adds 'equals', so it cannot have its own", own_name(&d.name))));
            }
            for f in &class.fields {
                let comparable = match f.ty {
                    Type::Int | Type::Bool | Type::Float | Type::Str => true,
                    Type::Named(i) => p.type_names.get(i as usize).is_some_and(|(n, _)| p.enums.iter().any(|e| e.name == *n)),
                    _ => false,
                };
                if !comparable {
                    return Err(error(f.pos, "E_DERIVE_FIELD", format!("Eq cannot compare the field '{}' of this type yet", f.name)));
                }
            }
            let equal = class.fields.iter().map(|f| format!("self.{0} == other.{0}", f.name)).collect::<Vec<_>>();
            let body = if equal.is_empty() { "true".to_owned() } else { equal.join(" and ") };
            let mut tokens = crate::lexer::lex(&format!(
                "define class Derived as pub equals(Derived other): bool {{ return {body}; }} end"))?;
            for t in &mut tokens { t.pos = a.pos; }
            let mut derived = crate::parser::Parser::new(tokens).parse_program()?;
            let Some(mut equals) = derived.classes.pop().and_then(|mut c| c.methods.pop()) else { return Err(unchecked(a)) };
            // The parsed type belongs to the small program above.
            p.type_names.push((d.name.clone(), a.pos));
            equals.params[0].ty = Type::Named((p.type_names.len() - 1) as u32);
            p.classes[at].methods.push(equals);
        }
        Ok(())
    }

    /// After type checking: the warnings, or the first one that `deny` makes an error.
    pub(crate) fn lints(self) -> R<Vec<Diagnostic>> {
        let events = EVENTS.with(|e| e.borrow_mut().take()).unwrap_or_default();
        let (mut methods, mut discarded) = (BTreeMap::new(), BTreeMap::new());
        for event in events {
            match event {
                Event::Method { class, name, arity, pos } => { methods.insert(pos_key(pos), (class, name, arity)); }
                Event::Discarded { class, pos } => { discarded.insert(pos_key(pos), class); }
            }
        }
        let mut found = Vec::new();
        for u in &self.uses {
            let target = match &u.target {
                Target::Func(name, arity) => self.declarations.iter()
                    .position(|d| d.kind == Kind::Func && d.name == *name && d.arity == *arity),
                Target::Class(name) | Target::Actor(name, _) => self.type_named(name),
                Target::Method => methods.get(&pos_key(u.pos)).and_then(|(class, name, arity)|
                    self.method(self.type_named(class)?, name, *arity)),
            };
            if let Some(d) = target.map(|t| &self.declarations[t]) {
                // A static call, `Old.make()`, uses the class as well.
                let class = d.owner.filter(|_| matches!(u.target, Target::Method)).map(|o| &self.declarations[o]);
                for d in std::iter::once(d).chain(class.filter(|c| c.get("deprecated").is_some())) {
                    let own = self.chain(u.inside).any(|i| self.declarations[i].get("deprecated").is_some()
                        || std::ptr::eq(&self.declarations[i], d));
                    if let Some(a) = d.get("deprecated").filter(|_| !own) {
                        found.push((Lint::Deprecated, u.pos, u.inside, deprecation(own_name(&d.name), a)));
                        break;
                    }
                }
                if let Some(a) = d.get("must_use").filter(|_| u.statement.is_some() && matches!(d.kind, Kind::Func | Kind::Method)) {
                    found.push((Lint::UnusedResult, u.pos, u.inside, unused(&format!("the result of '{}'", own_name(&d.name)), a)));
                    continue;
                }
            }
            if let Some(d) = u.statement.and_then(|at| discarded.get(&at)).and_then(|c| self.type_named(c)) {
                let d = &self.declarations[d];
                if let Some(a) = d.get("must_use") {
                    found.push((Lint::UnusedResult, u.pos, u.inside, unused(&format!("a value of type '{}'", own_name(&d.name)), a)));
                }
            }
        }
        let mut warnings = Vec::new();
        let mut met = BTreeSet::new();
        for (lint, pos, inside, message) in found {
            let (warning, failure) = match lint {
                Lint::Deprecated => ("W_DEPRECATED", "E_DEPRECATED"),
                _ => ("W_UNUSED_RESULT", "E_UNUSED_RESULT"),
            };
            match self.level(lint, inside) {
                Some(a) if a.name == "allow" => {}
                Some(a) if a.name == "expect" => { met.insert((pos_key(a.pos), lint)); }
                Some(a) if matches!(a.name, "deny" | "forbid") => return Err(error(pos, failure, message)),
                _ => warnings.push(error(pos, warning, message)),
            }
        }
        for d in &self.declarations {
            for a in &d.attributes {
                match a.name {
                    "expect" => for l in names(&a.arguments, "lints").filter_map(|n| lint(n).filter(|l| !met.contains(&(pos_key(a.pos), *l))).map(|_| n)) {
                        warnings.push(error(a.pos, "W_EXPECT_UNMET", format!("'{l}' was expected in '{}' but did not occur", d.name)));
                    },
                    "turn_cycles" => warnings.push(error(a.pos, "W_NO_EFFECT",
                        "'turn_cycles' sets the length of a turn in hardware; it has no effect in this program")),
                    _ => {}
                }
            }
        }
        // The body of an inherited method is checked once in each class that has it.
        let mut shown = BTreeSet::new();
        warnings.retain(|w| shown.insert((pos_key(w.pos), w.code, w.message.clone())));
        Ok(warnings)
    }

    /// The declaration, and then the one that contains it.
    fn chain(&self, from: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(Some(from), |i| self.declarations[*i].owner)
    }

    /// The attribute that sets the level of `wanted`: the innermost, and the last one written there.
    fn level(&self, wanted: Lint, inside: usize) -> Option<&Pending> {
        let sets = |a: &&Pending| matches!(a.name, "allow" | "warn" | "deny" | "forbid" | "expect")
            && names(&a.arguments, "lints").any(|l| lint(l) == Some(wanted));
        self.chain(inside).find_map(|i| self.declarations[i].attributes.iter().rev().find(sets))
            .or_else(|| self.file.iter().find(|a| a.name == "forbid" && sets(a)))
            .or_else(|| self.file.iter().rev().find(sets))
    }
}

/// Field initializers as statements that use their value.
fn initializers(fields: &[Field]) -> Vec<Stmt> {
    fields.iter().filter_map(|f| f.init.clone()).map(|init| { let pos = init.pos; Stmt::Return(Some(init), pos) }).collect()
}

fn pos_key(p: Pos) -> (u32, u32) { (p.line, p.col) }

fn deprecation(name: &str, a: &Pending) -> String {
    let mut m = format!("'{name}' is deprecated");
    if let Some(since) = text(&a.arguments, "since") { m += &format!(" since {since}"); }
    if let Some(remove) = text(&a.arguments, "remove_in") { m += &format!(" and will be removed in {remove}"); }
    if let Some(reason) = text(&a.arguments, "reason") { m += &format!(": {reason}"); }
    if let Some(other) = text(&a.arguments, "use_instead") { m += &format!("; use '{other}' instead"); }
    m
}

fn unused(what: &str, a: &Pending) -> String {
    match text(&a.arguments, "reason") {
        Some(reason) => format!("{what} is not used: {reason}"),
        None => format!("{what} is not used"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_is_well_formed() {
        let mut names = BTreeSet::new();
        for line in REGISTRY.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            assert_eq!(line.split('|').count(), 10, "{line}");
        }
        for (spellings, d) in registry() {
            for s in spellings { assert!(names.insert(s), "'{s}' is registered twice"); }
            for target in d.targets.split(',') {
                assert!(target == "type" || target_name(target) != target, "{}: unknown target {target}", d.name);
            }
        }
        assert!(names.len() > 120);
    }

    #[test]
    fn every_implemented_name_is_registered() {
        for name in ["override", "pure", "doc", "since", "inline", "cold", "hot", "final", "deprecated", "must_use",
            "allow", "warn", "deny", "forbid", "expect", "supervised_by", "turn_cycles", "noalloc", "nocopy", "bind",
            "requires", "ensures", "exactly_one_of", "cfg", "cfg_attr", "test", "derive"] {
            assert!(action(name).is_some(), "{name}");
            assert_eq!(definition(name).map(|d| d.name), Some(name));
        }
    }

    #[test]
    fn suggestions_are_close() {
        assert_eq!(distance("override", "overide"), 1);
        assert!(refuse_name("overide", Pos::default()).message.contains("'override'"));
        assert!(refuse_name("Deprecated", Pos::default()).message.contains("'deprecated'"));
        assert_eq!(refuse_name("zzzzzz", Pos::default()).message, "unknown attribute 'zzzzzz'");
        assert_eq!(refuse_name("supervise", Pos::default()).code, "E_ATTRIBUTE_UNSUPPORTED");
    }
}
