//! File-local extension methods on `int` and `bool` (atto-spec S-64, v1 slice 1).
//!
//! `extension mtd (int self) name(...)` is a static function, never an
//! attachment to the receiver type. This pass rewrites only the declaration
//! header into an ordinary `fnc` whose name and receiver formal contain a
//! space, so source text can neither spell nor collide with them. The checker
//! resolves `value.name(...)` against that name after ordinary members fail,
//! and every later analysis sees a plain direct call.
//!
//! `import extension` is not implemented. Imported files admit only `fnc`
//! declarations, so a dependency cannot activate an extension here.
use crate::ast::{Func, Program, Type};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};
use std::collections::BTreeMap;

type R<T> = Result<T, Diagnostic>;

/// Unforgeable name of the receiver formal; `self` in the body resolves to it.
pub(crate) const RECEIVER: &str = "extension self";
const PREFIX: &str = "extension ";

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
pub(crate) fn callable_name(receiver: Type, method: &str) -> Option<String> {
    match receiver {
        Type::Int => Some(format!("{PREFIX}int.{method}")),
        Type::Bool => Some(format!("{PREFIX}bool.{method}")),
        _ => None,
    }
}

/// The source spelling of a generated name, e.g. `is_even`.
fn method_name(generated: &str) -> Option<&str> {
    generated.strip_prefix(PREFIX)?.split_once('.').map(|(_, m)| m)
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

fn receiver_error(pos: Pos, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, "E_EXTENSION_RECEIVER", message)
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
        let (name_at, receiver) = header(tokens, start, &types)?;
        let pos = tokens[name_at].pos;
        let receiver_pos = tokens[start + 2].pos;
        let name = word(tokens, name_at).expect("header checked the name");
        let push = |out: &mut Vec<Token>, tok, pos| out.push(Token { tok, pos });
        push(&mut out, Tok::Ident("fnc".into()), tokens[start].pos);
        let generated = format!("{PREFIX}{receiver}.{name}");
        push(&mut out, Tok::Ident(generated.clone()), pos);
        rewritten.push((generated, pos));
        push(&mut out, Tok::LParen, tokens[name_at + 1].pos);
        push(&mut out, Tok::Ident(receiver.into()), receiver_pos);
        push(&mut out, Tok::Ident(RECEIVER.into()), receiver_pos);
        copied = name_at + 2;
        if !is(tokens, copied, &Tok::RParen) {
            push(&mut out, Tok::Comma, receiver_pos);
        }
    }
    out.extend_from_slice(&tokens[copied..]);
    *tokens = out;
    Ok(rewritten)
}

/// Validate `extension mtd (receiver) name (`; returns the name's index and
/// the canonical receiver spelling.
fn header(t: &[Token], start: usize, types: &BTreeMap<&str, &str>) -> R<(usize, &'static str)> {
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
    if is(t, i, &Tok::Lt) {
        return Err(receiver_error(at(type_at), format!("generic type '{ty}<...>' cannot be an extension receiver")));
    }
    if !self_first {
        if word(t, i) != Some("self") { return Err(syntax(i)); }
        i += 1;
    }
    if !is(t, i, &Tok::RParen) { return Err(syntax(i)); }
    i += 1;
    let receiver = match (ty, types.get(ty)) {
        ("int", _) => "int",
        ("bool" | "boolean", _) => "bool",
        (_, Some(kind @ (&"actor" | &"interface" | &"trait"))) =>
            return Err(receiver_error(at(type_at), format!("{kind} '{ty}' cannot be an extension receiver"))),
        (_, Some(kind)) => return Err(Diagnostic::new(at(type_at), "E_EXTENSION_OWNED",
            format!("{kind} '{ty}' is declared in this file; declare an ordinary 'mtd ({ty} self)' method"))),
        ("void" | "Option" | "Result" | "ActorRef" | "ActorMail" | "Future" | "Task" | "fnc", _) =>
            return Err(receiver_error(at(type_at), format!("'{ty}' cannot be an extension receiver"))),
        _ => return Err(Diagnostic::new(at(type_at), "E_UNSUPPORTED",
            format!("extension methods currently support only int and bool receivers, not '{ty}'"))),
    };
    if mutable {
        return Err(receiver_error(at(type_at), format!("scalar receiver '{receiver}' cannot be 'mut'")));
    }
    let name = word(t, i).ok_or_else(|| syntax(i))?;
    if crate::parser::is_reserved(name) {
        return Err(Diagnostic::new(at(i), "E_RESERVED",
            format!("'{name}' is a reserved word and cannot be used as an extension method name")));
    }
    if matches!(name, "call" | "apply" | "init" | "receive") {
        return Err(Diagnostic::new(at(i), "E_EXTENSION_SHADOWS_MEMBER",
            format!("'{name}' is a compiler-owned member name")));
    }
    if is(t, i + 1, &Tok::Lt) {
        return Err(Diagnostic::new(at(i), "E_UNSUPPORTED", "generic extension methods are not supported yet"));
    }
    if !is(t, i + 1, &Tok::LParen) { return Err(syntax(i + 1)); }
    Ok((i, receiver))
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
