//! Extension methods on `int`, `bool` and `string` (atto-spec S-69).
//!
//! `extension mtd (int self) name(...)` is a static function, never an
//! attachment to the receiver type. This pass rewrites only the declaration
//! header into an ordinary `fnc` whose name and receiver formal contain a
//! space, so source text can neither spell nor collide with them. The checker
//! resolves `value.name(...)` against that name after ordinary members fail,
//! and every later analysis sees a plain direct call.
//!
//! Extensions are active per source file: in the file that declares them and in
//! files that name them with `import extension`. The file linker flattens its
//! units into one token stream, so it records each import as an [`Activation`]
//! and the checker looks names up in the scope of the function being checked.
//! Other linkers do not resolve `import extension` and reject it.
use crate::ast::{Func, Program, Type};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use std::collections::{BTreeMap, BTreeSet};

type R<T> = Result<T, Diagnostic>;

/// Unforgeable name of the receiver formal; `self` in the body resolves to it.
pub(crate) const RECEIVER: &str = "extension self";
const PREFIX: &str = "extension ";

/// Built-in `string` members, including those this compiler cannot lower yet:
/// a program must not change meaning once they are supported.
const STRING_MEMBERS: [&str; 11] = ["trim", "starts_with", "ends_with", "contains_literal", "replace_literal",
    "split_literal", "is_identifier", "is_route_segment", "size", "utf8_bytes", "codepoints"];

fn word(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(s)) => Some(s),
        _ => None,
    }
}

fn is(t: &[Token], i: usize, want: &Tok) -> bool {
    t.get(i).is_some_and(|t| t.tok == *want)
}

/// The generated callable name for an admitted receiver type.
/// `class` is the linked name of a class or struct receiver.
pub(crate) fn callable_name(receiver: Type, class: Option<&str>, method: &str) -> Option<String> {
    match receiver {
        Type::Int => Some(format!("{PREFIX}int.{method}")),
        Type::Bool => Some(format!("{PREFIX}bool.{method}")),
        Type::Str => Some(format!("{PREFIX}string.{method}")),
        Type::Class(_) => Some(format!("{PREFIX}{}.{method}", class?)),
        _ => None,
    }
}

/// The source spelling of a generated name, e.g. `is_even`.
pub(crate) fn method_name(generated: &str) -> Option<&str> {
    generated.strip_prefix(PREFIX)?.rsplit_once('.').map(|(_, m)| m)
}

/// Undo the generated names in a diagnostic: `M.extension C.name` is `M.name`.
pub(crate) fn written_names(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    // Generated names stand in quotes; prose may say "extension method".
    for (i, part) in message.split('\'').enumerate() {
        if i > 0 { out.push('\''); }
        match part.split_once(PREFIX) {
            Some((owner, name)) if i % 2 == 1 => {
                out.push_str(owner);
                out.push_str(name.rsplit('.').next().unwrap_or(name));
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// Is this one of the names this pass generates? Lexed source cannot spell one.
pub(crate) fn is_generated(name: &str) -> bool { name.starts_with(PREFIX) }

/// One `import extension` binding: in file `scope` (a linker module, or empty
/// for the entry file), the generated `name` calls the declaration `symbol`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Activation { pub scope: String, pub name: String, pub symbol: String, pub pos: Pos }

const ACTIVATION: &str = "extension import";

impl Activation {
    /// Linked programs travel as tokens. Like the generated names, this
    /// identifier contains characters that lexed source cannot produce.
    fn token(&self) -> Token {
        Token { tok: Tok::Ident([ACTIVATION, &self.scope, &self.name, &self.symbol].join("\0")), pos: self.pos }
    }

    fn from_token(token: &Token) -> Option<Self> {
        let Tok::Ident(text) = &token.tok else { return None };
        let mut parts = text.strip_prefix(ACTIVATION)?.strip_prefix('\0')?.split('\0').map(str::to_owned);
        Some(Self { scope: parts.next()?, name: parts.next()?, symbol: parts.next()?, pos: token.pos })
    }
}

/// The extension a file's inventory exports under this source name.
pub(crate) fn find<'a>(funcs: &'a BTreeMap<String, bool>, name: &str) -> Option<(&'a str, bool)> {
    funcs.iter().find(|(f, _)| method_name(f) == Some(name)).map(|(f, public)| (f.as_str(), *public))
}

/// Names a file has already made callable, keyed by receiver and method.
pub(crate) fn declared<'a>(funcs: impl IntoIterator<Item = &'a String>) -> BTreeSet<String> {
    funcs.into_iter().filter(|name| method_name(name).is_some()).cloned().collect()
}

/// Bind one `import extension` selection list for the file `scope` against the
/// inventory of the file it names. `active` holds that file's extensions so far.
pub(crate) fn activate(scope: &str, module: &str, exports: &BTreeMap<String, bool>,
    selections: &[(String, String)], active: &mut BTreeSet<String>, pos: Pos) -> R<Vec<Token>> {
    let mut out = Vec::with_capacity(selections.len());
    for (export, local) in selections {
        let Some((generated, public)) = find(exports, export) else {
            return Err(if exports.contains_key(export) {
                Diagnostic::new(pos, "E_IMPORT_KIND", format!("'{export}' is a function, not an extension method"))
            } else {
                Diagnostic::new(pos, "E_UNBOUND", format!("unknown exported extension method '{export}'"))
            });
        };
        if !public {
            return Err(Diagnostic::new(pos, "E_PRIVATE", format!("private imported extension method '{export}'")));
        }
        let receiver = &generated[..generated.len() - export.len()];
        require_free_member_name(receiver.trim_start_matches(PREFIX).trim_end_matches('.'), local, pos)?;
        let name = format!("{receiver}{local}");
        if !active.insert(name.clone()) {
            return Err(Diagnostic::new(pos, "E_DUPLICATE", format!(
                "extension method '{local}' is already active for {} in this file",
                receiver.trim_start_matches(PREFIX).trim_end_matches('.'))));
        }
        let symbol = crate::module_lower::member_name(module, generated);
        out.push(Activation { scope: scope.to_owned(), name, symbol, pos }.token());
    }
    Ok(out)
}

/// Rules D4, D6 and I4: a member always wins, so an extension may not take its name.
fn require_free_member_name(receiver: &str, name: &str, pos: Pos) -> R<()> {
    if matches!(name, "call" | "apply" | "init" | "receive") {
        return Err(Diagnostic::new(pos, "E_EXTENSION_SHADOWS_MEMBER",
            format!("'{name}' is a compiler-owned member name")));
    }
    // Every admitted receiver has `to_string`.
    if name == "to_string" || receiver == "string" && STRING_MEMBERS.contains(&name) {
        return Err(Diagnostic::new(pos, "E_EXTENSION_SHADOWS_MEMBER",
            format!("{receiver} already has a member named '{name}'")));
    }
    Ok(())
}

/// Kinds of the nominal types declared in this file.
fn declared_types(t: &[Token]) -> BTreeMap<&str, &str> {
    (0..t.len())
        .filter_map(|i| match (word(t, i)?, word(t, i + 1)?) {
            (kind @ ("class" | "struct" | "enum" | "record" | "actor" | "interface" | "trait"), name) =>
                Some((name, kind)),
            _ => None,
        })
        .collect()
}

/// Is token `i` the method name in an `extension mtd (...) name` header?
pub(crate) fn is_header_name(t: &[Token], i: usize) -> bool {
    i >= 1 && is(t, i - 1, &Tok::RParen)
        && t[..i].iter().rposition(|t| t.tok == Tok::LParen)
            .is_some_and(|open| open >= 2 && word(t, open - 1) == Some("mtd") && word(t, open - 2) == Some("extension"))
}

fn receiver_error(pos: Pos, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, "E_EXTENSION_RECEIVER", message)
}

/// Take the linker's activation records out of a linked token stream.
pub(crate) fn take_activations(tokens: &mut Vec<Token>) -> Vec<Activation> {
    let mut found = Vec::new();
    tokens.retain(|t| match Activation::from_token(t) {
        Some(activation) => { found.push(activation); false }
        None => true,
    });
    found
}

/// Rewrite every `extension mtd` header. Returns the generated names so the
/// caller can prove that each declaration reached file scope.
pub(crate) fn lower(tokens: &mut Vec<Token>) -> R<Vec<(String, Pos)>> {
    let headers: Vec<usize> = (0..tokens.len())
        .filter(|&i| word(tokens, i) == Some("extension") && word(tokens, i + 1) == Some("mtd"))
        .collect();
    if headers.is_empty() {
        return Ok(Vec::new());
    }
    let types = declared_types(tokens);
    let mut out = Vec::with_capacity(tokens.len() + headers.len());
    let mut rewritten = Vec::with_capacity(headers.len());
    let mut copied = 0;
    for &start in &headers {
        out.extend_from_slice(&tokens[copied..start]);
        let Header { name_at, receiver, path, mutable } = header(tokens, start, &types)?;
        let pos = tokens[name_at].pos;
        let receiver_pos = tokens[start + 2].pos;
        let name = word(tokens, name_at).expect("header checked the name");
        let push = |out: &mut Vec<Token>, tok, pos| out.push(Token { tok, pos });
        push(&mut out, Tok::Ident("fnc".into()), tokens[start].pos);
        let generated = format!("{PREFIX}{receiver}.{name}");
        push(&mut out, Tok::Ident(generated.clone()), pos);
        rewritten.push((generated, pos));
        push(&mut out, Tok::LParen, tokens[name_at + 1].pos);
        let formal = Tok::Ident(RECEIVER.into());
        if mutable {
            push(&mut out, Tok::Ident("mut".into()), receiver_pos);
            push(&mut out, formal.clone(), receiver_pos);
            push(&mut out, Tok::Colon, receiver_pos);
        }
        if path.is_empty() { push(&mut out, Tok::Ident(receiver), receiver_pos); }
        out.extend_from_slice(&tokens[path]);
        if !mutable { push(&mut out, formal, receiver_pos); }
        copied = name_at + 2;
        if !is(tokens, copied, &Tok::RParen) {
            push(&mut out, Tok::Comma, receiver_pos);
        }
    }
    out.extend_from_slice(&tokens[copied..]);
    *tokens = out;
    Ok(rewritten)
}

/// Whether the receiver type of an extension header starts at `i`.
pub(crate) fn is_receiver(t: &[Token], i: usize) -> bool {
    let mut at = i;
    if at > 1 && is(t, at - 1, &Tok::Colon) && word(t, at - 2) == Some("self") { at -= 2; }
    if at > 0 && word(t, at - 1) == Some("mut") { at -= 1; }
    at > 2 && is(t, at - 1, &Tok::LParen) && word(t, at - 2) == Some("mtd") && word(t, at - 3) == Some("extension")
}

struct Header {
    name_at: usize,
    /// Receiver part of the generated name.
    receiver: String,
    /// Tokens of an imported class or struct path, empty for a built-in receiver.
    path: std::ops::Range<usize>,
    mutable: bool,
}

/// Validate `extension mtd (receiver) name (`.
fn header(t: &[Token], start: usize, types: &BTreeMap<&str, &str>) -> R<Header> {
    let at = |i: usize| t.get(i).or(t.last()).map_or(Pos::default(), |t| t.pos);
    let syntax = |i: usize| Diagnostic::new(at(i), "E_SYNTAX",
        "expected 'extension mtd (T self) name(...)', '(self: T)' or '(mut self: T)'");
    let mut i = start + 2;
    if !is(t, i, &Tok::LParen) { return Err(syntax(i)); }
    i += 1;
    let mutable = word(t, i) == Some("mut");
    if mutable { i += 1; }
    let self_first = word(t, i) == Some("self");
    if self_first {
        if !is(t, i + 1, &Tok::Colon) { return Err(syntax(i + 1)); }
        i += 2;
    } else if mutable {
        return Err(syntax(i));
    }
    let type_at = i;
    let ty = word(t, i).ok_or_else(||
        receiver_error(at(type_at), "extension receiver must be a named, non-generic type"))?;
    i += 1;
    while is(t, i, &Tok::Dot) && word(t, i + 1).is_some() { i += 2; }
    let path = type_at..i;
    if is(t, i, &Tok::Lt) {
        return Err(receiver_error(at(type_at), format!("generic type '{ty}<...>' cannot be an extension receiver")));
    }
    if !self_first {
        if word(t, i) != Some("self") { return Err(syntax(i)); }
        i += 1;
    }
    if !is(t, i, &Tok::RParen) { return Err(syntax(i)); }
    i += 1;
    let qualified = path.len() > 1;
    let class;
    let receiver = match (ty, types.get(ty)) {
        // Linked files are modules too, but their identities are not source names.
        (_, _) if qualified && !ty.starts_with(crate::linker::MODULE_ID)
            && (0..t.len()).any(|i| word(t, i) == Some("module") && word(t, i + 1) == Some(ty)) =>
            return Err(Diagnostic::new(at(type_at), "E_EXTENSION_OWNED",
                format!("module '{ty}' is declared in this file; declare an ordinary 'mtd' method on its type"))),
        (_, _) if qualified => {
            let parts: Vec<_> = path.clone().filter_map(|i| word(t, i)).collect();
            let (name, owner) = parts.split_last().expect("a qualified path has parts");
            class = crate::module_lower::member_name(&owner.join("."), name);
            class.as_str()
        }
        ("int", _) => "int",
        ("bool" | "boolean", _) => "bool",
        ("string" | "String", _) => "string",
        (_, Some(kind @ (&"actor" | &"interface" | &"trait"))) =>
            return Err(receiver_error(at(type_at), format!("{kind} '{ty}' cannot be an extension receiver"))),
        (_, Some(kind)) => return Err(Diagnostic::new(at(type_at), "E_EXTENSION_OWNED",
            format!("{kind} '{ty}' is declared in this file; declare an ordinary 'mtd ({ty} self)' method"))),
        ("void" | "Option" | "Result" | "ActorRef" | "ActorMail" | "Future" | "Task" | "fnc", _) =>
            return Err(receiver_error(at(type_at), format!("'{ty}' cannot be an extension receiver"))),
        _ => return Err(Diagnostic::new(at(type_at), "E_UNSUPPORTED",
            format!("extension methods currently support only int, bool, string and imported class or struct receivers, not '{ty}'"))),
    };
    if mutable && !qualified {
        return Err(receiver_error(at(type_at), format!("receiver '{receiver}' is immutable and cannot be 'mut'")));
    }
    let name = word(t, i).ok_or_else(|| syntax(i))?;
    if crate::parser::is_reserved(name) {
        return Err(Diagnostic::new(at(i), "E_RESERVED",
            format!("'{name}' is a reserved word and cannot be used as an extension method name")));
    }
    require_free_member_name(receiver, name, at(i))?;
    if is(t, i + 1, &Tok::Lt) {
        return Err(Diagnostic::new(at(i), "E_UNSUPPORTED", "generic extension methods are not supported yet"));
    }
    if !is(t, i + 1, &Tok::LParen) { return Err(syntax(i + 1)); }
    Ok(Header {
        name_at: i, receiver: receiver.to_owned(), mutable, path: if qualified { path } else { 0..0 },
    })
}

/// Every rewritten header must have become a file-level function. Class,
/// module and actor bodies otherwise accept or rename `fnc` members.
pub(crate) fn require_file_scope(program: &Program, rewritten: &[(String, Pos)]) -> R<()> {
    let mut available: Vec<&str> = program.funcs.iter()
        .map(|f| f.name.as_str()).filter(|name| method_name(name).is_some()).collect();
    for (name, pos) in rewritten {
        match available.iter().position(|have| have == name) {
            Some(i) => { available.swap_remove(i); }
            None => return Err(Diagnostic::new(*pos, "E_SCOPE",
                "extension methods must be declared at file level")),
        }
    }
    Ok(())
}

/// One name, one extension or free function per file (rule D3), plus the
/// callable forms this slice does not lower.
pub(crate) fn check_declarations(funcs: &[Func]) -> R<()> {
    let mut extensions: BTreeMap<&str, &Func> = BTreeMap::new();
    for f in funcs {
        let Some(name) = method_name(&f.name) else { continue };
        if f.is_generator || f.is_suspending {
            return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED",
                "generator and suspending extension methods are not supported yet"));
        }
        if f.params.iter().any(|p| p.omittable || p.none_default.is_some() || p.omission_default.is_some()) {
            return Err(Diagnostic::new(f.pos, "E_UNSUPPORTED",
                "omittable extension method parameters are not supported yet"));
        }
        if extensions.insert(name, f).is_some() {
            return Err(Diagnostic::new(f.pos, "E_DUPLICATE",
                format!("this file already declares an extension method named '{name}'")));
        }
    }
    if extensions.is_empty() { return Ok(()); }
    for f in funcs {
        if let Some(extension) = extensions.get(f.name.as_str()) {
            let later = if (extension.pos.line, extension.pos.col) > (f.pos.line, f.pos.col) { extension.pos } else { f.pos };
            return Err(Diagnostic::new(later, "E_DUPLICATE",
                format!("'{}' is declared as both a function and an extension method", f.name)));
        }
    }
    Ok(())
}
