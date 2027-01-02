//! Bounded scalar generic specialization before the production Rust parser.
//! This does not implement general generics. Only source-local
//! named callables with up to four unconstrained scalar type parameters are eligible.
//! Named arguments bind by declaration slot, never by actual value position.
//! Defaults may reference an earlier slot. Only direct scalar witnesses are inferred.
//! Every instantiated body is checked by the normal parser and Wasm backend.

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token, MAX_TOKENS};
use std::collections::BTreeMap;

const MAX_GENERIC_FUNCTIONS: usize = 16;
const MAX_INSTANCES: usize = 64;
const MAX_GENERIC_SLOTS: usize = 4;

#[derive(Clone, Copy)]
enum DefaultType {
    Scalar(&'static str),
    Earlier(usize),
}

#[derive(Clone)]
struct Template {
    name: String,
    parameters: Vec<String>,
    defaults: Vec<Option<DefaultType>>,
    binder_end: usize,
    result_slot: Option<usize>,
    start: usize,
    end: usize,
    name_offset: usize,
    source: Vec<Token>,
    pos: Pos,
}

fn word(t: &Token) -> Option<&str> {
    if let Tok::Ident(s) = &t.tok {
        Some(s)
    } else {
        None
    }
}

fn error(pos: Pos, code: &'static str, why: &str) -> Diagnostic {
    Diagnostic::new(pos, code, why)
}

fn pair(tokens: &[Token], at: usize, open: Tok, close: Tok) -> Option<usize> {
    if tokens.get(at)?.tok != open {
        return None;
    }
    let mut depth = 0;
    for (i, token) in tokens.iter().enumerate().skip(at) {
        if token.tok == open {
            depth += 1;
        }
        if token.tok == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        if token.tok == Tok::Eof {
            return None;
        }
    }
    None
}

fn scalar(t: &Token) -> Option<&'static str> {
    match word(t)? {
        "int" => Some("int"),
        "float" | "f64" => Some("float"),
        "bool" | "boolean" => Some("bool"),
        "string" | "String" => Some("string"),
        _ => None,
    }
}

// Only this bounded signature profile is understood. Even a proven direct
// return is rejected until typed loan lowering and actual guest emission exist.
// This runs on lexed tokens (never raw text or a string/comment payload).
fn explicit_lifetime_signature(tokens: &[Token], begin: usize, end: usize) -> Diagnostic {
    let pos = tokens[begin].pos;
    let unsupported = || error(pos, "E_LIFETIME_GUEST_UNSUPPORTED",
        "generic shared-return signature requires typed borrow-result guest lowering");
    let invalid = |why: &str| error(pos, "E_LIFETIME", why);
    let mut types = Vec::<&str>::new();
    let mut regions = Vec::<&str>::new();
    let mut p = begin;
    while p < end {
        let Some(name) = tokens.get(p).and_then(word) else { return invalid("expected generic binder"); };
        if matches!(name, "lt" | "lifetime") && tokens.get(p+1).is_some_and(|t| t.tok == Tok::Bang) {
            let bang = &tokens[p+1];
            let Some(id) = tokens.get(p+2).and_then(word) else { return invalid("expected lifetime binder identifier"); };
            let id_pos = tokens[p+2].pos;
            if bang.pos.line != tokens[p].pos.line || bang.pos.col != tokens[p].pos.col + name.chars().count() as u32
                || (id_pos.line == bang.pos.line && id_pos.col <= bang.pos.col + 1) {
                return invalid("lifetime binder requires contiguous bang and a separator");
            }
            if id == "static" || crate::parser::is_reserved(id) || regions.contains(&id) {
                return invalid("duplicate or reserved lifetime binder");
            }
            regions.push(id); p += 3;
        } else {
            if scalar(&tokens[p]).is_some() || crate::parser::is_reserved(name) || types.contains(&name) {
                return invalid("invalid generic type binder");
            }
            types.push(name); p += 1;
        }
        if p == end { break; }
        if tokens.get(p).is_none_or(|t| t.tok != Tok::Comma) || p+1 >= end {
            return invalid("malformed generic binder list");
        }
        p += 1;
    }
    if regions.len() > 64 || types.len() > 4 {
        return error(pos, "E_SOURCE_LIMIT", "too many lifetime/type binders");
    }
    // Deliberately admit only simple Borrow<T, lt=a> type syntax for this
    // diagnostic profile. All other types/body forms remain unsupported.
    let at = |j: usize| tokens.get(j).map(|t| &t.tok);
    let w = |j: usize| tokens.get(j).and_then(word);
    let borrow = |j: usize| -> Result<(usize, usize), Diagnostic> {
        if w(j) != Some("Borrow") || at(j+1) != Some(&Tok::Lt)
            || at(j+3) != Some(&Tok::Comma) || w(j+4) != Some("lt")
            || at(j+5) != Some(&Tok::Assign) || at(j+7) != Some(&Tok::Gt) {
            return Err(unsupported());
        }
        let ty = w(j+2).and_then(|v| types.iter().position(|x| *x == v))
            .ok_or_else(|| invalid("unknown generic pointee type"))?;
        let lt = w(j+6).and_then(|v| regions.iter().position(|x| *x == v))
            .ok_or_else(|| invalid("unbound lifetime or unproved static lifetime"))?;
        Ok((ty, lt))
    };
    p = end + 1;
    if at(p) != Some(&Tok::LParen) { return unsupported(); }
    p += 1;
    let mut params = Vec::<(&str, usize, usize)>::new();
    loop {
        let (ty, lt) = match borrow(p) { Ok(x) => x, Err(e) => return e };
        let Some(name) = w(p+8) else { return unsupported(); };
        if params.iter().any(|x| x.0 == name) { return invalid("duplicate parameter"); }
        if params.len() == 64 { return error(pos, "E_SOURCE_LIMIT", "too many borrowed inputs"); }
        params.push((name,ty,lt));
        p += 9;
        if at(p) == Some(&Tok::RParen) { p += 1; break; }
        if at(p) != Some(&Tok::Comma) { return unsupported(); }
        p += 1;
    }
    if !matches!(at(p), Some(Tok::Colon | Tok::Arrow)) { return unsupported(); }
    let (result_ty, result_lt) = match borrow(p+1) { Ok(x) => x, Err(e) => return e };
    p += 9;
    if at(p) != Some(&Tok::LBrace) || w(p+1) != Some("return")
        || at(p+3) != Some(&Tok::Semi) || at(p+4) != Some(&Tok::RBrace) {
        return unsupported();
    }
    let Some(origin) = w(p+2).and_then(|v| params.iter().position(|x| x.0 == v)) else {
        return invalid("return is not an original borrowed parameter");
    };
    if params[origin].1 != result_ty { return invalid("returned pointee type differs"); }
    use crate::lifetime_regions_v1::{instantiate_shared_return, CallLifetimeError, InputLoanRegion, SharedReturnSignature};
    let binders: Vec<_> = params.iter().map(|x| x.2).collect();
    let sig = SharedReturnSignature { binders: regions.len(), input_binders: &binders,
        result_binder: result_lt, result_origins: &[origin], outlives: &[] };
    let args = vec![InputLoanRegion {required: 0, allowed: 1}; params.len()];
    match instantiate_shared_return(1, &sig, &args, 0) {
        Ok(_) => unsupported(),
        Err(CallLifetimeError::UnprovenOrigin) => invalid("returned parameter lifetime is not universally justified"),
        Err(_) => invalid("invalid lifetime signature facts"),
    }
}

fn template_at(tokens: &[Token], i: usize) -> Result<Option<Template>, Diagnostic> {
    if word(&tokens[i]) != Some("fnc") {
        return Ok(None);
    }
    let Some(name) = tokens.get(i + 1).and_then(word) else {
        return Ok(None);
    };
    if tokens.get(i + 2).map(|t| &t.tok) != Some(&Tok::Lt) {
        return Ok(None);
    }
    // Detect lifetime kind syntax before scalar generic template rewriting.
    // No lifetime binder is erased or interpreted as a scalar type.
    if let Some(end) = tokens.iter().enumerate().skip(i+3).take(280)
        .take_while(|(_,t)| !matches!(t.tok, Tok::LParen | Tok::LBrace | Tok::Semi | Tok::Eof))
        .find_map(|(j,t)| (t.tok == Tok::Gt).then_some(j)) {
        if (i+3..end).any(|j| matches!(tokens.get(j).and_then(word), Some("lt" | "lifetime"))
            && tokens.get(j+1).is_some_and(|t| t.tok == Tok::Bang)) {
            return Err(explicit_lifetime_signature(tokens, i+3, end));
        }
    }
    let mut parameters = Vec::<String>::new();
    let mut defaults = Vec::new();
    let mut cursor = i + 3;
    loop {
        let token = tokens.get(cursor).ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic binder"))?;
        let parameter = word(token).ok_or_else(|| error(token.pos, "E_UNSUPPORTED", "generic type parameter required"))?;
        if scalar(token).is_some() || name == parameter || crate::parser::is_reserved(parameter) {
            return Err(error(token.pos, "E_TYPE", "generic type parameter conflicts with a reserved type or function name"));
        }
        if parameters.iter().any(|p| p == parameter) {
            return Err(error(token.pos, "E_DUPLICATE", "duplicate generic type parameter"));
        }
        if parameters.len() == MAX_GENERIC_SLOTS {
            return Err(error(token.pos, "E_SOURCE_LIMIT", "too many generic type parameters"));
        }
        cursor += 1;
        let default = if tokens.get(cursor).is_some_and(|t| t.tok == Tok::Assign) {
            cursor += 1;
            let value = tokens.get(cursor)
                .ok_or_else(|| error(token.pos, "E_SYNTAX", "missing generic default"))?;
            cursor += 1;
            if let Some(ty) = scalar(value) {
                Some(DefaultType::Scalar(ty))
            } else if let Some(index) = word(value).and_then(|w| parameters.iter().position(|p| p == w)) {
                Some(DefaultType::Earlier(index))
            } else {
                return Err(error(value.pos, "E_TYPE", "expected a scalar type or earlier type parameter"));
            }
        } else {
            None
        };
        parameters.push(parameter.into());
        defaults.push(default);
        match tokens.get(cursor).map(|t| &t.tok) {
            Some(Tok::Comma) => cursor += 1,
            Some(Tok::Gt) => break,
            _ => return Err(error(token.pos, "E_UNSUPPORTED", "expected unconstrained generic parameter list")),
        }
    }
    let binder_end = cursor + 1;
    let params_end = pair(tokens, binder_end, Tok::LParen, Tok::RParen)
        .ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic parameters"))?;
    // Only an immediate, simple result type can provide a result-slot witness.
    let simple_return = matches!(tokens.get(params_end + 1).map(|t| &t.tok),
        Some(Tok::Colon | Tok::Arrow));
    let result_slot = if simple_return {
        tokens.get(params_end + 2).and_then(word).and_then(|w| parameters.iter().position(|p| p == w))
    } else { None };
    // Recognize the complete single-expression end form, without searching
    // through the next function for a brace. The parser still checks the body.
    let mut tail = params_end + 3;
    if tokens.get(tail).is_some_and(|t| t.tok == Tok::ColonColon) {
        tail += 1;
    }
    if tokens.get(tail).and_then(word) == Some("return") {
        tail += 1;
    }
    let mut close = tail + 1;
    if tokens.get(close).is_some_and(|t| t.tok == Tok::Semi) {
        close += 1;
    }
    let end = if simple_return
        && matches!(tokens.get(tail).map(|t| &t.tok), Some(Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_)))
        && tokens.get(close).and_then(word) == Some("end")
    {
        close + 1
    } else {
        let mut body = params_end + 1;
        while body < tokens.len() && tokens[body].tok != Tok::LBrace {
            if matches!(tokens[body].tok, Tok::Semi | Tok::ColonColon | Tok::Eof)
                || matches!(word(&tokens[body]), Some("fnc" | "end"))
            {
                return Err(error(tokens[i].pos, "E_UNSUPPORTED", "expected a braced or single-value generic body"));
            }
            body += 1;
        }
        pair(tokens, body, Tok::LBrace, Tok::RBrace)
            .ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic body"))? + 1
    };
    let mut start = i;
    if i > 0 && word(&tokens[i - 1]) == Some("pure") {
        start -= 1;
    }
    if start > 0 && word(&tokens[start - 1]) == Some("pub") {
        start -= 1;
    }
    Ok(Some(Template {
        name: name.into(),
        parameters,
        defaults,
        binder_end: binder_end - start,
        result_slot,
        start,
        end,
        name_offset: i + 1 - start,
        source: tokens[start..end].to_vec(),
        pos: tokens[i].pos,
    }))
}

fn context(tokens: &[Token], at: usize, end: usize) -> Option<&'static str> {
    let next = end + 1;
    if tokens.get(next).map(|t| &t.tok) == Some(&Tok::Colon) || tokens.get(next).and_then(word) == Some("as") {
        // A plain ternary colon is not a type-ascription operator.
        let mut nesting = 0usize;
        for t in tokens[..at].iter().rev() {
            match t.tok {
                Tok::RParen => nesting += 1,
                Tok::LParen if nesting > 0 => nesting -= 1,
                Tok::Semi | Tok::LBrace if nesting == 0 => break,
                Tok::Question if nesting == 0 => return None,
                _ => {}
            }
        }
        return tokens.get(next + 1).and_then(scalar);
    }
    // Direct typed binding: val/let/const result: T = foo(args).
    let before = &tokens[..at];
    let begin = before
        .iter()
        .rposition(|t| matches!(t.tok, Tok::Semi | Tok::LBrace))
        .map_or(0, |n| n + 1);
    let head = &before[begin..];
    if head.len() == 5
        && matches!(&head[0].tok, Tok::Ident(w) if matches!(w.as_str(), "val" | "let" | "const"))
        && matches!(&head[1].tok, Tok::Ident(_))
        && head[2].tok == Tok::Colon
        && head[4].tok == Tok::Assign
    {
        return scalar(&head[3]);
    }
    None
}

// Resolve in declaration order so a dependent default sees the final
// specialization of its predecessor, including an explicit override.
fn resolve_slots(
    template: &Template,
    mut slots: Vec<Option<&'static str>>,
    pos: Pos,
    missing: &'static str,
) -> Result<Vec<String>, Diagnostic> {
    for (index, default) in template.defaults.iter().enumerate() {
        if slots[index].is_none() {
            slots[index] = match default {
                Some(DefaultType::Scalar(ty)) => Some(*ty),
                Some(DefaultType::Earlier(i)) => slots[*i],
                None => return Err(error(pos, missing, "missing required generic type argument")),
            };
        }
    }
    slots.into_iter()
        .map(|ty| ty.map(str::to_owned).ok_or_else(|| error(pos, missing, "unresolved generic type argument")))
        .collect()
}

#[derive(Clone, Copy)]
enum Argument {
    Scalar(&'static str),
    Infer,
}

fn explicit_slots(template: &Template, base: &[Token], cursor: &mut usize) -> Result<Vec<Option<Argument>>, Diagnostic> {
    let pos = base[*cursor].pos;
    *cursor += 1;
    let mut slots = vec![None; template.parameters.len()];
    let mut named = false;
    let mut count = 0;
    loop {
        let slot = if base.get(*cursor + 1).is_some_and(|t| t.tok == Tok::Assign) {
            named = true;
            let label = &base[*cursor];
            *cursor += 2;
            word(label).and_then(|name| template.parameters.iter().position(|p| p == name))
                .ok_or_else(|| error(label.pos, "E_TYPE", "unknown named generic parameter"))?
        } else {
            if named {
                return Err(error(pos, "E_TYPE", "positional generic argument after named argument"));
            }
            count
        };
        let ty = if base.get(*cursor).and_then(word) == Some("_") {
            Argument::Infer
        } else {
            Argument::Scalar(base.get(*cursor).and_then(scalar)
                .ok_or_else(|| error(pos, "E_UNSUPPORTED_TYPE", "expected a scalar type or inference hole"))?)
        };
        if count == MAX_GENERIC_SLOTS {
            return Err(error(pos, "E_SOURCE_LIMIT", "too many generic type arguments"));
        }
        let dest = slots.get_mut(slot).ok_or_else(|| error(pos, "E_TYPE", "generic type argument arity mismatch"))?;
        if dest.replace(ty).is_some() {
            return Err(error(pos, "E_DUPLICATE", "duplicate generic type argument"));
        }
        count += 1;
        *cursor += 1;
        match base.get(*cursor).map(|t| &t.tok) {
            Some(Tok::Comma) => *cursor += 1,
            Some(Tok::Gt) => { *cursor += 1; break; }
            _ => return Err(error(pos, "E_UNSUPPORTED", "expected generic type argument list")),
        }
    }
    Ok(slots)
}

// Runtime labels are distinct from named type arguments. Reorder only
// the type witnesses. The ordinary checked binder still sees each runtime
// expression, its label and its original source position in lexical order.
fn value_label(actual: &[Token]) -> Option<(&str, usize)> {
    match actual {
        [colon, name, ..] if colon.tok == Tok::Colon && name.pos.line == colon.pos.line
            && name.pos.col == colon.pos.col + 1 => Some((word(name)?, 1)),
        [name, sep, ..] if matches!(sep.tok, Tok::Colon | Tok::Assign) => Some((word(name)?, 2)),
        _ => None,
    }
}

fn named_witnesses(
    template: &Template, prefix: &[Token], args: &[Token], pos: Pos,
) -> Result<Vec<Token>, Diagnostic> {
    let end = pair(&template.source, template.binder_end, Tok::LParen, Tok::RParen)
        .ok_or_else(|| error(pos, "E_SYNTAX", "unclosed generic formal list"))?;
    let mut names = BTreeMap::new();
    for (index, formal) in template.source[template.binder_end + 1..end]
        .split(|t| t.tok == Tok::Comma).enumerate() {
        let name = match formal {
            [_, name] => word(name),
            [name, colon, _] if colon.tok == Tok::Colon => word(name),
            _ => None,
        }.ok_or_else(|| error(pos, "E_INFER", "expected a scalar generic formal"))?;
        if names.insert(name, index).is_some() {
            return Err(error(pos, "E_DUPLICATE", "duplicate generic formal"));
        }
    }
    let mut slots = vec![None; names.len()];
    for actual in args.split(|t| t.tok == Tok::Comma) {
        let (label, skip) = value_label(actual)
            .ok_or_else(|| error(pos, "E_NAMED_ORDER", "expected a named generic argument"))?;
        let index = *names.get(label)
            .ok_or_else(|| error(actual[0].pos, "E_NAMED_UNKNOWN", "unknown generic argument label"))?;
        let value = &actual[skip..];
        if value.is_empty() || (skip == 1 && value.len() != 1) {
            return Err(error(actual[0].pos, "E_SYNTAX", "invalid named generic argument"));
        }
        if slots[index].replace(local_witness(prefix, value).unwrap_or(value)).is_some() {
            return Err(error(actual[0].pos, "E_NAMED_DUPLICATE", "duplicate generic argument label"));
        }
    }
    let mut witnesses = Vec::new();
    for slot in slots {
        let value = slot.ok_or_else(|| error(pos, "E_NAMED_MISSING", "missing generic argument"))?;
        if !witnesses.is_empty() { witnesses.push(Token { tok: Tok::Comma, pos }); }
        witnesses.extend_from_slice(value);
    }
    Ok(witnesses)
}

// Bare calls in this pass have a bounded scalar witness for each item.
// Add list delimiters for the ordinary parser without moving the values.
fn bare_values(base: &[Token], at: usize) -> Result<(Vec<Token>, usize), Diagnostic> {
    let pos = base[at].pos;
    let mut cursor = at + 1;
    let mut args = Vec::new();
    let mut previous_end = pos.col + word(&base[at]).unwrap().chars().count() as u32;
    while let Some(first) = base.get(cursor) {
        if first.pos.line != pos.line || matches!(first.tok, Tok::Semi | Tok::RParen) { break; }
        let Some((_, skip)) = value_label(&base[cursor..]) else {
            return Err(error(first.pos, "E_INFER", "expected a named scalar argument"));
        };
        if first.pos.col <= previous_end {
            return Err(error(first.pos, "E_SYNTAX", "separate bare arguments with whitespace"));
        }
        let value = base.get(cursor + skip).filter(|v| v.pos.line == pos.line)
            .ok_or_else(|| error(first.pos, "E_SYNTAX", "expected a scalar argument value"))?;
        let width = match &value.tok {
            Tok::Ident(name) => name.chars().count(),
            Tok::Str(text) => text.chars().count() + 2,
            Tok::Int(Some(n)) => n.to_string().len(),
            Tok::Float(_) => 1,
            _ => return Err(error(value.pos, "E_INFER", "expected a direct scalar value")),
        };
        previous_end = value.pos.col + width as u32;
        if !args.is_empty() { args.push(Token { tok: Tok::Comma, pos: first.pos }); }
        args.extend_from_slice(&base[cursor..=cursor + skip]);
        cursor += skip + 1;
    }
    if args.is_empty() { return Err(error(pos, "E_INFER", "generic callable cannot escape as a value")); }
    Ok((args, cursor))
}

// The scalar pass runs before ordinary type checking. Only an immutable,
// directly initialized local in the same basic block supplies a witness.
// Keep the actual read in the emitted token stream for lexical checking.
fn local_witness<'a>(prefix: &'a [Token], actual: &[Token]) -> Option<&'a [Token]> {
    let [token] = actual else { return None };
    let name = word(token)?;
    let start = prefix.iter().rposition(|t| matches!(t.tok, Tok::LBrace | Tok::RBrace))?;
    for w in prefix[start..].windows(5).rev() {
        if matches!(word(&w[0]), Some("val" | "const")) && word(&w[1]) == Some(name)
            && w[2].tok == Tok::Assign && w[4].tok == Tok::Semi {
            return Some(&w[3..4]);
        }
    }
    None
}

// No general expression or Channel inference: admit only direct scalar witnesses.
fn literal_witnesses(template: &Template, args: &[Token], pos: Pos) -> Result<Vec<Option<&'static str>>, Diagnostic> {
    let fail = || error(pos, "E_INFER", "multiple generic slots require complete direct scalar literal witnesses or explicit type arguments");
    let end = pair(&template.source, template.binder_end, Tok::LParen, Tok::RParen).ok_or_else(fail)?;
    if end == template.binder_end + 1 && args.is_empty() {
        return Ok(vec![None; template.parameters.len()]);
    }
    let formals: Vec<_> = template.source[template.binder_end + 1..end].split(|t| t.tok == Tok::Comma).collect();
    let actuals: Vec<_> = args.split(|t| t.tok == Tok::Comma).collect();
    if formals.len() != actuals.len() { return Err(error(pos, "E_TYPE", "generic call argument arity mismatch")); }
    let mut slots = vec![None; template.parameters.len()];
    for (formal, actual) in formals.into_iter().zip(actuals) {
        let ty = match formal {
            [ty, name] if word(name).is_some() => ty,
            [name, colon, ty] if word(name).is_some() && colon.tok == Tok::Colon => ty,
            _ => return Err(fail()),
        };
        let actual_ty = match actual {
            [t] => match &t.tok {
                Tok::Int(Some(n)) if *n <= i64::MAX as u64 => "int",
                Tok::Float(_) => "float",
                Tok::Str(_) => "string",
                Tok::Ident(v) if v == "true" || v == "false" => "bool",
                _ => return Err(fail()),
            },
            _ => return Err(fail()),
        };
        if let Some(slot) = word(ty).and_then(|w| template.parameters.iter().position(|p| p == w)) {
            if slots[slot].is_some_and(|old| old != actual_ty) {
                return Err(error(pos, "E_TYPE", "incompatible scalar witnesses in one generic slot"));
            }
            slots[slot] = Some(actual_ty);
        } else if scalar(ty) != Some(actual_ty) {
            return Err(fail());
        }
    }
    Ok(slots)
}

fn bind_types(
    template: &Template,
    explicit: Option<Vec<Option<Argument>>>,
    args: &[Token],
    expected: Option<&'static str>,
    pos: Pos,
) -> Result<Vec<String>, Diagnostic> {
    let resolved = if let Some(given) = explicit {
        let mut slots = vec![None; given.len()];
        // An explicit hole requests inference. A default alone cannot fill it.
        let witnesses = if given.iter().any(|a| matches!(a, Some(Argument::Infer))) {
            literal_witnesses(template, args, pos)?
        } else {
            Vec::new()
        };
        for (i, arg) in given.into_iter().enumerate() {
            slots[i] = match arg {
                Some(Argument::Scalar(ty)) => Some(ty),
                Some(Argument::Infer) => Some(witnesses[i]
                    .ok_or_else(|| error(pos, "E_INFER", "no literal witness for inference hole"))?),
                None => None,
            };
        }
        resolve_slots(template, slots, pos, "E_TYPE")?
    } else if let (1, Some(0), Some(ty)) = (template.parameters.len(), template.result_slot, expected) {
        vec![ty.to_owned()]
    } else {
        // A local has no literal witness. A sole declared default can still
        // specialize the call. The checker validates the actual argument.
        let witnesses = match args {
            [Token { tok: Tok::Ident(name), .. }] if name != "true" && name != "false"
                && matches!(template.defaults.as_slice(), [Some(_)]) => vec![None],
            _ => literal_witnesses(template, args, pos)?,
        };
        resolve_slots(template, witnesses, pos, "E_INFER")?
    };
    if let (Some(slot), Some(want)) = (template.result_slot, expected) {
        if resolved[slot] != want {
            return Err(error(pos, "E_TYPE", "generic result conflicts with expected type"));
        }
    }
    Ok(resolved)
}

// A colon in the value arm of a ternary is not an ascription marker.
// Conservatively decline ambiguous body colons in the bounded token pass;
// ordinary typed syntax remains the responsibility of the parser.
fn possible_ternary_colon(tokens: &[Token], colon: usize) -> bool {
    let mut depth = 0usize;
    for token in tokens[..colon].iter().rev() {
        match token.tok {
            Tok::RParen => depth += 1,
            Tok::LParen if depth > 0 => depth -= 1,
            Tok::LParen | Tok::Semi | Tok::LBrace if depth == 0 => break,
            Tok::Question if depth == 0 => return true,
            _ => {}
        }
    }
    false
}


fn specialize(template: &Template, types: &[String], private_name: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut result = template.source.clone();
    result[template.name_offset].tok = Tok::Ident(private_name.into());
    result.drain(template.name_offset + 1..template.binder_end);
    // Do not use a global identifier substitution: a type parameter is not
    // a value binding, a member name, a function name, or a capture.
    // Only scoped type positions in this bounded profile are admitted.
    let params_end = pair(&result, template.name_offset + 1, Tok::LParen, Tok::RParen)
        .ok_or_else(|| error(template.pos, "E_SYNTAX", "generic formal parameter list is unclosed"))?;
    for i in 0..result.len() {
        let Some(slot) = word(&result[i]).and_then(|w| template.parameters.iter().position(|p| p == w)) else {
            continue;
        };
        let marker_type = i > 0 && (word(&result[i - 1]) == Some("as")
            || (i == params_end + 2 && result[i - 1].tok == Tok::Arrow)
            || (result[i - 1].tok == Tok::Colon
                && (i <= params_end + 2 || !possible_ternary_colon(&result, i - 1))));
        let type_first_formal = i > template.name_offset + 1
            && i < params_end
            && matches!(result[i - 1].tok, Tok::LParen | Tok::Comma)
            && matches!(result.get(i + 1).map(|t| &t.tok), Some(Tok::Ident(_)));
        if !marker_type && !type_first_formal {
            return Err(error(
                result[i].pos,
                "E_GENERIC_SCOPE",
                "generic type parameter used as a value or unsupported type position",
            ));
        }
        result[i].tok = Tok::Ident(types[slot].clone());
    }
    if word(&result[0]) == Some("pub") {
        result.remove(0);
    }
    Ok(result)
}

// Diagnostic-only Channel signature path. Only simple type-first formals
// Channel<T> name and a direct Channel<T> result are recognized. This path
// never emits a specialization or grants a capability: the runtime ABI does
// not exist yet. Ordinary scalar specialization is not changed.
#[derive(Clone, Copy)]
enum ChannelFormal { Channel(usize), Scalar(usize) }

struct ChannelSignature {
    formals: Vec<ChannelFormal>,
    result_slot: usize,
}

fn channel_formal_slots(template: &Template) -> Option<ChannelSignature> {
    let end = pair(&template.source, template.binder_end, Tok::LParen, Tok::RParen)?;
    let result = template.source.get(end + 1..end + 6)?;
    if result[0].tok != Tok::Colon || word(&result[1]) != Some("Channel")
        || result[2].tok != Tok::Lt || result[4].tok != Tok::Gt
        || template.source.get(end + 6)?.tok != Tok::LBrace
        || !template.parameters.iter().any(|p| Some(p.as_str()) == word(&result[3])) {
        return None;
    }
    let mut slots = Vec::new();
    let mut names = Vec::new();
    for formal in template.source[template.binder_end + 1..end].split(|t| t.tok == Tok::Comma) {
        let (ty, name, channel) = match formal {
            [ch, lt, ty, gt, name] if word(ch)==Some("Channel") && lt.tok==Tok::Lt && gt.tok==Tok::Gt => (ty,name,true),
            [ty,name] => (ty,name,false),
            _ => return None,
        };
        let name = word(name)?;
        if crate::parser::is_reserved(name) || names.contains(&name) || template.parameters.iter().any(|p| p == name) { return None; }
        names.push(name);
        let slot = template.parameters.iter().position(|p| Some(p.as_str()) == word(ty))?;
        slots.push(if channel { ChannelFormal::Channel(slot) } else { ChannelFormal::Scalar(slot) });
    }
    if !slots.iter().any(|f| matches!(f,ChannelFormal::Channel(_))) { return None; }
    let result_slot=template.parameters.iter().position(|p| Some(p.as_str())==word(&result[3]))?;
    Some(ChannelSignature { formals:slots, result_slot })
}

// An intentionally narrow lexical prefix: only straight-line immutable local
// declarations in the current braced callable. Never carry evidence across
// control flow, nested scopes, unknown statements, or mutable bindings.
fn constructor_width(actual: &[Token]) -> Option<crate::channel_width::PayloadWidth> {
    use crate::channel_width::PayloadWidth;
    let [channel,dot,new,lt,ty,gt,lp,capacity,rp] = actual else { return None; };
    if word(channel) != Some("Channel") || dot.tok != Tok::Dot || word(new) != Some("new")
        || lt.tok != Tok::Lt || gt.tok != Tok::Gt || lp.tok != Tok::LParen || rp.tok != Tok::RParen
        || !matches!(capacity.tok, Tok::Int(Some(n)) if n > 0 && n <= i64::MAX as u64) {
        return None;
    }
    word(ty).and_then(PayloadWidth::from_source)
}

fn local_channel_witnesses(base: &[Token], at: usize) -> BTreeMap<String, crate::channel_width::PayloadWidth> {
    use crate::channel_width::PayloadWidth;
    let mut empty = BTreeMap::new();
    // Locate the outer callable body, not the most recent nested block.
    let mut depth = 0usize;
    let mut start = None;
    for (i,t) in base[..at].iter().enumerate() {
        match t.tok {
            Tok::LBrace => { if depth == 0 { start = Some(i+1); } depth += 1; }
            Tok::RBrace => { if depth == 0 { return empty; } depth -= 1; if depth == 0 { start = None; } }
            _ => {}
        }
    }
    if depth != 1 { return empty; }
    let Some(start) = start else { return empty; };
    let prefix = &base[start..at];
    let mut statements = prefix.split(|t| t.tok == Tok::Semi).peekable();
    let mut witnesses = BTreeMap::new();
    while let Some(stmt) = statements.next() {
        if statements.peek().is_none() {
            // Current call must be the complete RHS of a val declaration.
            let valid = match stmt {
                [v,name,eq] => word(v)==Some("val") && word(name).is_some() && eq.tok==Tok::Assign,
                [v,ch,lt,ty,gt,name,eq] => word(v)==Some("val") && word(ch)==Some("Channel")
                    && lt.tok==Tok::Lt && gt.tok==Tok::Gt && word(ty).and_then(PayloadWidth::from_source).is_some()
                    && word(name).is_some() && eq.tok==Tok::Assign,
                _ => false,
            };
            if !valid { return empty; }
            break;
        }
        let (name,declared,rhs) = match stmt {
            [v,name,eq,rhs @ ..] if word(v)==Some("val") && eq.tok==Tok::Assign => (word(name),None,rhs),
            [v,ch,lt,ty,gt,name,eq,rhs @ ..] if word(v)==Some("val") && word(ch)==Some("Channel")
                && lt.tok==Tok::Lt && gt.tok==Tok::Gt && eq.tok==Tok::Assign => {
                let Some(width)=word(ty).and_then(PayloadWidth::from_source) else { return empty; };
                (word(name),Some(width),rhs)
            }
            _ => return empty,
        };
        let Some(name)=name else { return empty; };
        if crate::parser::is_reserved(name) || witnesses.contains_key(name) { return empty; }
        let width=constructor_width(rhs).or_else(|| match rhs {
            [alias] => word(alias).and_then(|n| witnesses.get(n).copied()),
            _ => None,
        });
        let Some(width)=width else { return empty; };
        if declared.is_some_and(|d| d!=width) { return empty; }
        witnesses.insert(name.to_owned(),width);
    }
    // Do not let a name introduced in the current declaration authenticate
    // its own RHS. Any duplicate local binder invalidates the prefix.
    if prefix.split(|t| t.tok==Tok::Semi).last().and_then(|stmt| {
        stmt.iter().rev().nth(1).and_then(word)
    }).is_some_and(|n| witnesses.contains_key(n)) { return empty; }
    empty.append(&mut witnesses);
    empty
}

// A contextual signed literal is not an independently typed scalar witness.
// In particular, it cannot overwrite an established narrow Channel slot.
fn signed_literal(tokens: &[Token]) -> Option<i64> {
    match tokens {
        [t] => if let Tok::Int(Some(n))=t.tok { i64::try_from(n).ok() } else { None },
        [minus,t] if minus.tok==Tok::Minus => match t.tok {
            Tok::Int(Some(n)) if n==(1u64<<63) => Some(i64::MIN),
            Tok::Int(Some(n)) => i64::try_from(n).ok().map(|v| -v),
            _ => None,
        },
        _ => None,
    }
}

// Diagnostic-only continuation: require a simple identity return body,
// authenticated immutable prefix, a fresh result binder, and an immediately
// following write of a signed literal to that binder. Do not scan through
// branches, mutable aliases, other statements or arbitrary result bodies.
fn direct_result_write(template: &Template, signature: &ChannelSignature, base: &[Token], at: usize, end: usize, locals: &BTreeMap<String, crate::channel_width::PayloadWidth>, width: crate::channel_width::PayloadWidth) -> Option<Diagnostic> {
    let params_end=pair(&template.source,template.binder_end,Tok::LParen,Tok::RParen)?;
    let body=template.source.get(params_end+6..)?;
    let [lb,ret,returned,semi,rb]=body else { return None; };
    if lb.tok!=Tok::LBrace || word(ret)!=Some("return") || semi.tok!=Tok::Semi || rb.tok!=Tok::RBrace { return None; }
    let returned=word(returned)?;
    let valid_return=template.source[template.binder_end+1..params_end].split(|t| t.tok==Tok::Comma)
        .zip(&signature.formals).any(|(formal,kind)| {
            matches!(kind,ChannelFormal::Channel(slot) if *slot==signature.result_slot)
                && formal.last().and_then(word)==Some(returned)
        });
    if !valid_return || locals.is_empty() { return None; }
    let start=base[..at].iter().rposition(|t| matches!(t.tok,Tok::Semi|Tok::LBrace)).map_or(0,|i|i+1);
    let name=match &base[start..at] {
        [v,name,eq] if word(v)==Some("val") && eq.tok==Tok::Assign => word(name)?,
        [v,ch,lt,ty,gt,name,eq] if word(v)==Some("val") && word(ch)==Some("Channel")
            && lt.tok==Tok::Lt && gt.tok==Tok::Gt && eq.tok==Tok::Assign
            && word(ty).and_then(crate::channel_width::PayloadWidth::from_source)==Some(width) => word(name)?,
        _ => return None,
    };
    if crate::parser::is_reserved(name) || locals.contains_key(name) { return None; }
    if base.get(end+1)?.tok!=Tok::Semi { return None; }
    let following=base.get(end+2..)?;
    let stop=following.iter().position(|t| t.tok==Tok::Semi)?;
    let [write,target,comma,value @ ..]=&following[..stop] else { return None; };
    if word(write)!=Some("writech") || word(target)!=Some(name) || comma.tok!=Tok::Comma { return None; }
    let value_num=signed_literal(value)?;
    if width.accepts_literal(value_num) { return None; }
    Some(error(value[0].pos,"E_CHANNEL_LITERAL_RANGE","write literal does not fit the established generic Channel result width"))
}

fn check_direct_channel_call(template: &Template, signature: &ChannelSignature, base: &[Token], at: usize) -> Diagnostic {
    use crate::channel_width::{PayloadWidth, WidthSlots};
    let pos = base[at].pos;
    let unknown = || error(pos, "E_INFER", "Channel generic call needs complete direct constructor width witnesses");
    let mut ledger = WidthSlots::default();
    let mut cursor = at + 1;
    if base.get(cursor).map(|t| &t.tok) == Some(&Tok::Lt) {
        cursor += 1;
        for slot in 0..template.parameters.len() {
            let Some(width) = base.get(cursor).and_then(word).and_then(PayloadWidth::from_source) else {
                return error(pos,"E_UNSUPPORTED_TYPE","Channel generic argument needs a concrete signed source width");
            };
            if let Err(e) = ledger.observe(slot,width,pos) { return e; }
            cursor += 1;
            let expected = if slot + 1 == template.parameters.len() { Tok::Gt } else { Tok::Comma };
            if base.get(cursor).map(|t| &t.tok) != Some(&expected) {
                return error(pos,"E_TYPE","Channel generic type argument arity mismatch");
            }
            cursor += 1;
        }
    }
    let Some(end) = pair(base,cursor,Tok::LParen,Tok::RParen) else { return unknown(); };
    // Direct constructor or authenticated straight-line immutable local.
    let locals = local_channel_witnesses(base, at);
    let actuals: Vec<_> = base[cursor + 1..end].split(|t| t.tok == Tok::Comma).collect();
    if actuals.len() != signature.formals.len() { return error(pos,"E_TYPE","Channel generic call argument arity mismatch"); }
    // Collect invariant Channel witnesses before checking contextual literals,
    // so changing formal order cannot change the inferred width.
    for (formal, actual) in signature.formals.iter().zip(actuals.iter().copied()) {
        let ChannelFormal::Channel(slot)=formal else { continue; };
        let width = constructor_width(actual).or_else(|| match actual {
            [name] => word(name).and_then(|n| locals.get(n).copied()),
            _ => None,
        });
        let Some(width) = width else { return unknown(); };
        if let Err(e) = ledger.observe(*slot,width,actual[0].pos) { return e; }
    }
    for (formal, actual) in signature.formals.iter().zip(actuals.iter().copied()) {
        let ChannelFormal::Scalar(slot)=formal else { continue; };
        let Some(width)=ledger.get(*slot) else { return unknown(); };
        let Some(value)=signed_literal(actual) else { return unknown(); };
        if !width.accepts_literal(value) {
            return error(actual[0].pos,"E_CHANNEL_LITERAL_RANGE","contextual integer literal does not fit the established generic Channel width");
        }
    }
    if (0..template.parameters.len()).any(|slot| ledger.get(slot).is_none()) { return unknown(); }
    // Only a complete, direct typed val RHS provides a result expectation.
    // Do not infer from member access, ascription, nested calls or later code.
    if base.get(end+1).is_some_and(|t| t.tok==Tok::Semi) {
        let start=base[..at].iter().rposition(|t| matches!(t.tok,Tok::Semi|Tok::LBrace)).map_or(0,|i|i+1);
        if let [v,ch,lt,ty,gt,name,eq]=&base[start..at] {
            if word(v)==Some("val") && word(ch)==Some("Channel") && lt.tok==Tok::Lt && gt.tok==Tok::Gt
                && word(name).is_some() && eq.tok==Tok::Assign {
                if let Some(expected)=word(ty).and_then(PayloadWidth::from_source) {
                    if let Err(e)=ledger.observe(signature.result_slot,expected,ty.pos) { return e; }
                }
            }
        }
    }
    if let Some(width)=ledger.get(signature.result_slot) {
        if let Some(diagnostic)=direct_result_write(template,signature,base,at,end,&locals,width) { return diagnostic; }
    }
    error(pos,"E_CHANNEL_GUEST_UNSUPPORTED","Channel generic width witnesses agree; checked transport, ownership and guest ABI are not implemented")
}

// Diagnostic-only projection for a deliberately limited mixed-nominal profile.
// The normal checker owns lexical lookup and type-versus-value classification.
// Never use a successful projection as evidence that generic execution is valid.
// The dummy scalar choice is only for a rejection probe, not type inference.
fn mixed_nominal_value_diagnostic(tokens: &[Token], templates: &[Template]) -> Option<Diagnostic> {
    let [template] = templates else { return None };
    if template.parameters.len()!=1 { return None; }
    // Do not project programs whose authority, nominal identities, or method
    // resolution require another lowering pass. Unknown cases keep E_UNSUPPORTED.
    if tokens.iter().any(|t| matches!(word(t),
        Some("import" | "use" | "module" | "namespace" | "export" | "actor" |
             "state" | "enum" | "trait" | "struct" | "interface" | "declare" |
             "mtd" | "constructor"))) {
        return None;
    }
    let private_name = "__atto_generic_diagnostic_only";
    if tokens.iter().any(|t| word(t) == Some(private_name)) {
        return None;
    }
    // No recursion, higher-order use, or synthetic call-site inference.
    if template.source.iter().enumerate().any(|(i, t)|
        i != template.name_offset && word(t) == Some(template.name.as_str())) {
        return None;
    }
    let instance = specialize(template, &["int".to_string()], private_name).ok()?;
    let mut projected = Vec::with_capacity(tokens.len());
    let mut positions = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if i == template.start {
            projected.extend_from_slice(&instance);
            i = template.end;
            continue;
        }
        if word(&tokens[i]) == Some(template.name.as_str()) {
            // Every remaining occurrence must be a plain direct unary call.
            // A binder, member, explicit type argument or nontrivial expression
            // is outside this diagnostic-only subset.
            if i == 0 || matches!(tokens[i - 1].tok, Tok::Dot | Tok::ColonColon) ||
                tokens.get(i + 1).map(|t| &t.tok) != Some(&Tok::LParen) ||
                tokens.get(i + 2).and_then(word).is_none() ||
                tokens.get(i + 3).map(|t| &t.tok) != Some(&Tok::RParen) {
                return None;
            }
            positions.push(tokens[i + 2].pos);
            projected.push(Token { tok: Tok::Ident(private_name.into()), pos: tokens[i].pos });
        } else {
            projected.push(tokens[i].clone());
        }
        i += 1;
    }
    if positions.is_empty() || projected.len() > MAX_TOKENS {
        return None;
    }
    let program = crate::parser::Parser::new(projected).parse_program().ok()?;
    let diagnostic = crate::check::check(&program).err()?;
    // Only propagate an ordinary checker type-as-value rejection at an
    // original bare argument position. Discard all other probe outcomes.
    if diagnostic.code == "E_TYPE_NOT_VALUE" && positions.contains(&diagnostic.pos) {
        Some(diagnostic)
    } else {
        None
    }
}

/// Rewrites direct generic invocations into source-local monomorphic instances.
/// Underconstrained calls and unverified uninstantiated bodies fail closed.
// Closed whole-unit pilot: private one-input generic shared identity plus
// direct-new scalar-field classes and a straight-line main. Inline only the
// proved, effect-free identity; let the actual checker create a lexical loan.
// This deliberately does not implement a general generic callable ABI.
fn lower_shared_identity_guest(tokens: &[Token]) -> Option<Vec<Token>> {
    use std::collections::BTreeSet;
    let w = |i:usize| tokens.get(i).and_then(word);
    let at = |i:usize| tokens.get(i).map(|t| &t.tok);
    let identifier = |i:usize| -> Option<&str> {
        let id=w(i)?;
        (!crate::parser::is_reserved(id) && scalar(&tokens[i]).is_none()).then_some(id)
    };
    let mut p=0;
    let mut classes=BTreeMap::<&str,&str>::new();
    // Keep all class declarations verbatim for actual parser and checker.
    // One public scalar field, no constructor effects or callable shadowing.
    while w(p)==Some("define") && w(p+1)==Some("class") {
        let class=identifier(p+2)?;
        let field=identifier(p+7)?;
        if w(p+3)!=Some("as") || w(p+4)!=Some("pub") || w(p+5)!=Some("let")
            || w(p+6)!=Some("int") || at(p+8)!=Some(&Tok::Assign)
            || !matches!(at(p+9),Some(Tok::Int(Some(_))))
            || at(p+10)!=Some(&Tok::Semi) || w(p+11)!=Some("end")
            || classes.len()>=16 || classes.insert(class,field).is_some() { return None; }
        p+=12;
    }
    if classes.is_empty() { return None; }
    let start=p;
    let name=identifier(p+1)?;
    let type_name=identifier(p+3)?;
    let lifetime=identifier(p+7)?;
    if w(p)!=Some("fnc") || at(p+2)!=Some(&Tok::Lt) || at(p+4)!=Some(&Tok::Comma)
        || !matches!(w(p+5),Some("lt"|"lifetime")) || at(p+6)!=Some(&Tok::Bang)
        || at(p+8)!=Some(&Tok::Gt) || at(p+9)!=Some(&Tok::LParen)
        || name=="main" || lifetime=="static" || classes.contains_key(name) || type_name==name {
        return None;
    }
    let bang=tokens.get(p+6)?.pos;
    let marker=tokens.get(p+5)?.pos;
    let id_pos=tokens.get(p+7)?.pos;
    if bang.line!=marker.line || bang.col!=marker.col+w(p+5)?.len() as u32
        || (id_pos.line==bang.line && id_pos.col<=bang.col+1) {return None;}
    let is_borrow=|j:usize| w(j)==Some("Borrow") && at(j+1)==Some(&Tok::Lt)
        && w(j+2)==Some(type_name) && at(j+3)==Some(&Tok::Comma)
        && w(j+4)==Some("lt") && at(j+5)==Some(&Tok::Assign)
        && w(j+6)==Some(lifetime) && at(j+7)==Some(&Tok::Gt);
    // Only literal-Boolean calls to the closed selector are supported. The
    // whole unit has no moving/rebinding owners and all roots remain live.
    // Both possible body origins must pass the same universal region bound.
    let selector=w(p+10)==Some("bool");
    if selector {
        let flag=identifier(p+11)?;
        let left=identifier(p+21)?;
        let right=identifier(p+31)?;
        if [flag,left,right].iter().any(|x|*x==name||*x==type_name)
            || flag==left||flag==right||left==right
            || at(p+12)!=Some(&Tok::Comma) || !is_borrow(p+13)
            || at(p+22)!=Some(&Tok::Comma) || !is_borrow(p+23)
            || at(p+32)!=Some(&Tok::RParen)
            || !matches!(at(p+33),Some(Tok::Colon|Tok::Arrow))
            || !is_borrow(p+34) || at(p+42)!=Some(&Tok::LBrace)
            || w(p+43)!=Some("if") || w(p+44)!=Some(flag)
            || at(p+45)!=Some(&Tok::LBrace) || w(p+46)!=Some("return")
            || w(p+47)!=Some(left) || at(p+48)!=Some(&Tok::Semi)
            || at(p+49)!=Some(&Tok::RBrace) || w(p+50)!=Some("return")
            || w(p+51)!=Some(right) || at(p+52)!=Some(&Tok::Semi)
            || at(p+53)!=Some(&Tok::RBrace) {return None;}
        p+=54;
    } else {
        let param=identifier(p+18)?;
        if !is_borrow(p+10) || at(p+19)!=Some(&Tok::RParen)
            || !matches!(at(p+20),Some(Tok::Colon|Tok::Arrow)) || !is_borrow(p+21)
            || at(p+29)!=Some(&Tok::LBrace) || w(p+30)!=Some("return")
            || w(p+31)!=Some(param) || at(p+32)!=Some(&Tok::Semi) || at(p+33)!=Some(&Tok::RBrace)
            || param==name || param==type_name {return None;}
        if explicit_lifetime_signature(tokens,p+3,p+8).code!="E_LIFETIME_GUEST_UNSUPPORTED" {return None;}
        p+=34;
    }
    if w(p)!=Some("pub") || w(p+1)!=Some("fnc") || w(p+2)!=Some("main")
        || at(p+3)!=Some(&Tok::LParen) || at(p+4)!=Some(&Tok::RParen)
        || !matches!(at(p+5),Some(Tok::Colon|Tok::Arrow)) || w(p+6)!=Some("int")
        || at(p+7)!=Some(&Tok::LBrace) { return None; }
    let mut out=tokens[..start].to_vec();
    out.extend_from_slice(&tokens[p..p+8]); p+=8;
    let mut owners=BTreeMap::<&str,&str>::new();
    let mut locals=BTreeSet::<&str>::new();
    let mut calls=0;
    loop {
        // Optional initialization writes before any loan exists; no later
        // mutation, shadowing, moves or observable side-effectful argument.
        if selector && calls==0 && at(p+1)==Some(&Tok::Dot) {
            let owner=w(p)?;
            let class=owners.get(owner)?;
            if w(p+2)!=classes.get(class).copied() || at(p+3)!=Some(&Tok::Assign)
                || !matches!(at(p+4),Some(Tok::Int(Some(_)))) || at(p+5)!=Some(&Tok::Semi) {return None;}
            out.extend_from_slice(&tokens[p..p+6]);p+=6;continue;
        }
        // Preserve the qualifier through selector lowering. The ordinary
        // checker still decides whether the initialization write is legal.
        if selector && matches!(w(p), Some("let" | "val")) && w(p+1)==Some("mut") && w(p+4)==Some("new") {
            out.push(tokens[p].clone());
            p+=1;
        } else if w(p)!=Some("val") && !(selector && w(p)==Some("let") && w(p+3)==Some("new")){break;}
        let local=identifier(p+1)?;
        if local==name || classes.contains_key(local) || !locals.insert(local)
            || locals.len()>64 || at(p+2)!=Some(&Tok::Assign) { return None; }
        if w(p+3)==Some("new") {
            let class=w(p+4)?;
            if !classes.contains_key(class) || at(p+5)!=Some(&Tok::LParen)
                || at(p+6)!=Some(&Tok::RParen) || at(p+7)!=Some(&Tok::Semi) { return None; }
            owners.insert(local,class);
            out.extend_from_slice(&tokens[p..p+8]); p+=8;
        } else {
            if w(p+3)!=Some(name) || at(p+4)!=Some(&Tok::LParen) { return None; }
            use crate::lifetime_regions_v1::{instantiate_shared_return,InputLoanRegion,SharedReturnSignature};
            let (owner_at,semi)=if selector {
                let selected=match w(p+5)? {"true"=>0,"false"=>1,_=>return None};
                if at(p+6)!=Some(&Tok::Comma)||at(p+8)!=Some(&Tok::Comma)
                    ||at(p+10)!=Some(&Tok::RParen)||at(p+11)!=Some(&Tok::Semi){return None;}
                let a=owners.get(w(p+7)?)?;
                let b=owners.get(w(p+9)?)?;
                if a!=b{return None;}
                let sig=SharedReturnSignature{binders:1,input_binders:&[0,0],result_binder:0,result_origins:&[0,1],outlives:&[]};
                let proof=instantiate_shared_return(1,&sig,&[InputLoanRegion{required:1,allowed:1};2],1).ok()?;
                if proof.original_parameter_slots!=3{return None;}
                (p+7+2*selected,p+11)
            }else{
                if at(p+6)!=Some(&Tok::RParen)||at(p+7)!=Some(&Tok::Semi){return None;}
                owners.get(w(p+5)?)?;
                let sig=SharedReturnSignature{binders:1,input_binders:&[0],result_binder:0,result_origins:&[0],outlives:&[]};
                instantiate_shared_return(1,&sig,&[InputLoanRegion{required:1,allowed:1}],1).ok()?;
                (p+5,p+7)
            };
            out.extend_from_slice(&tokens[p..p+3]);
            let pos=tokens[p+3].pos;
            out.push(Token{tok:Tok::Ident("borrow".into()),pos});
            out.push(Token{tok:Tok::Bang,pos:Pos{line:pos.line,col:pos.col+6}});
            out.push(tokens[owner_at].clone());
            out.push(tokens[semi].clone());
            calls+=1;p=semi+1;
        }
    }
    if calls==0 || w(p)!=Some("return") { return None; }
    // No other executable expression, call, escape, mutation or nested scope.
    // The ordinary parser still checks the arithmetic grammar and field types.
    let mut j=p+1;
    while at(j)!=Some(&Tok::Semi) {
        match at(j)? {
            Tok::Int(Some(_))|Tok::Plus|Tok::Minus|Tok::Star|Tok::Slash|Tok::LParen|Tok::RParen => j+=1,
            Tok::Ident(id) if locals.contains(id.as_str()) && at(j+1)==Some(&Tok::Dot) => {
                let field=identifier(j+2)?;
                if !classes.values().any(|&x|x==field) {return None;}
                j+=3;
            },
            _=>return None,
        }
    }
    if at(j+1)!=Some(&Tok::RBrace)||at(j+2)!=Some(&Tok::Eof)||j+3!=tokens.len(){return None;}
    out.extend_from_slice(&tokens[p..]);
    Some(out)
}

// Closed, effect-free readonly forwarding pilot. The entire unit must fit
// this grammar. Only inline the call chain after verifying all formals,
// names, exact origins and backward-only edges; the real checker still
// admits the actual caller-owned loan and checks every field/arithmetic op.
// This is NOT an arbitrary borrow formal ABI or a general reborrow rule.
fn lower_readonly_forwarding_guest(tokens: &[Token]) -> Option<Vec<Token>> {
    use std::collections::BTreeSet;
    let w = |i:usize| tokens.get(i).and_then(word);
    let at = |i:usize| tokens.get(i).map(|t| &t.tok);
    let ident = |i:usize| -> Option<&str> {
        let id=w(i)?;
        (!crate::parser::is_reserved(id) && scalar(&tokens[i]).is_none()).then_some(id)
    };
    let bang = |i:usize| -> bool {
        w(i)==Some("borrow") && at(i+1)==Some(&Tok::Bang)
            && tokens[i].pos.line==tokens[i+1].pos.line
            && tokens[i].pos.col.checked_add(6)==Some(tokens[i+1].pos.col)
    };
    let result = |i:usize| matches!(at(i),Some(Tok::Colon|Tok::Arrow)) && w(i+1)==Some("int");
    let loan_name="atto_forward_loan_v1";
    if tokens.len()>1024 || tokens.iter().any(|t|word(t)==Some(loan_name)) {return None;}
    if w(0)!=Some("define") || w(1)!=Some("class") || w(3)!=Some("as"){return None;}
    let class=ident(2)?;
    let mut fields=BTreeSet::new();
    let mut p=4;
    while w(p)==Some("pub") {
        if w(p+1)!=Some("let") || w(p+2)!=Some("int") || at(p+4)!=Some(&Tok::Assign)
            || !matches!(at(p+5),Some(Tok::Int(Some(_)))) || at(p+6)!=Some(&Tok::Semi)
            || fields.len()>=8 || !fields.insert(ident(p+3)?){return None;}
        p+=7;
    }
    if fields.is_empty() || w(p)!=Some("end"){return None;}
    p+=1;
    let class_end=p;
    // A helper maps to its already-proven leaf expression, with all
    // receiver occurrences replaced by the eventual single loan binding.
    let mut helpers=BTreeMap::<&str,Vec<Token>>::new();
    while w(p)==Some("fnc") {
        let name=ident(p+1)?;
        if helpers.len()>=8 || name==class || name=="main" || helpers.contains_key(name)
            || at(p+2)!=Some(&Tok::LParen) || !bang(p+3)
            || w(p+5)!=Some(class) || at(p+7)!=Some(&Tok::RParen)
            || !result(p+8) || at(p+10)!=Some(&Tok::LBrace) || w(p+11)!=Some("return"){return None;}
        let formal=ident(p+6)?;
        if formal==class || formal==name || helpers.contains_key(formal){return None;}
        p+=12;
        let leaf=if w(p)==Some(formal) {
            let mut expr=Vec::new();
            let mut count=0;
            loop {
                if w(p)!=Some(formal) || at(p+1)!=Some(&Tok::Dot) || !fields.contains(w(p+2)?)
                    || count>=8 {return None;}
                let mut receiver=tokens[p].clone();
                receiver.tok=Tok::Ident(loan_name.into());
                expr.push(receiver);expr.extend_from_slice(&tokens[p+1..p+3]);
                p+=3;count+=1;
                if !matches!(at(p),Some(Tok::Plus|Tok::Minus)){break;}
                expr.push(tokens[p].clone());p+=1;
            }
            expr
        } else {
            let target=w(p)?;
            let expr=helpers.get(target)?.clone(); // excludes forward refs and recursion
            if at(p+1)!=Some(&Tok::LParen){return None;}
            p+=2;
            if bang(p){p+=2;}
            if w(p)!=Some(formal) || at(p+1)!=Some(&Tok::RParen){return None;}
            p+=2;expr
        };
        if at(p)!=Some(&Tok::Semi) || at(p+1)!=Some(&Tok::RBrace){return None;}
        helpers.insert(name,leaf);p+=2;
    }
    if helpers.is_empty() || w(p)!=Some("pub") || w(p+1)!=Some("fnc") || w(p+2)!=Some("main")
        || at(p+3)!=Some(&Tok::LParen) || at(p+4)!=Some(&Tok::RParen)
        || !result(p+5) || at(p+7)!=Some(&Tok::LBrace){return None;}
    let main_start=p;p+=8;
    if w(p)!=Some("let") && w(p)!=Some("val"){return None;}
    // Preserve the original root binding; do not synthesize an owner or
    // turn a received alias into a fresh root.
    let root_start=p;
    p+=1;if w(p)==Some(class){p+=1;}
    let owner=ident(p)?;
    if owner==class || helpers.contains_key(owner) || at(p+1)!=Some(&Tok::Assign)
        || w(p+2)!=Some("new") || w(p+3)!=Some(class) || at(p+4)!=Some(&Tok::LParen)
        || at(p+5)!=Some(&Tok::RParen) || at(p+6)!=Some(&Tok::Semi){return None;}
    p+=7;
    let root_end=p;
    if w(p)!=Some("return") || at(p+2)!=Some(&Tok::LParen) || !bang(p+3)
        || w(p+5)!=Some(owner) || at(p+6)!=Some(&Tok::RParen)
        || at(p+7)!=Some(&Tok::Semi) || at(p+8)!=Some(&Tok::RBrace)
        || at(p+9)!=Some(&Tok::Eof) || p+10!=tokens.len(){return None;}
    let expr=helpers.get(w(p+1)?)?;
    let pos=tokens[p].pos;
    let mut out=tokens[..class_end].to_vec();
    out.extend_from_slice(&tokens[main_start..root_start]);
    out.extend_from_slice(&tokens[root_start..root_end]);
    out.extend([Token{tok:Tok::Ident("val".into()),pos},
                Token{tok:Tok::Ident(loan_name.into()),pos},Token{tok:Tok::Assign,pos}]);
    out.extend_from_slice(&tokens[p+3..p+6]); // exact attached bang + owner
    out.push(tokens[p+7].clone());
    out.push(tokens[p].clone());
    out.extend(expr.iter().cloned());
    out.extend_from_slice(&tokens[p+7..]);
    Some(out)
}

/// Compatibility diagnostic witness for the two closed whole-unit
/// specialization pilots only. Do not fall back to general generic lowering.
pub(crate) fn closed_loan_witness_tokens(tokens:&[Token])->Option<Vec<Token>>{
    lower_shared_identity_guest(tokens).or_else(||lower_readonly_forwarding_guest(tokens))
}

pub fn lower(tokens: Vec<Token>) -> Result<Vec<Token>, Diagnostic> {
    if let Some(lowered)=lower_shared_identity_guest(&tokens).or_else(|| lower_readonly_forwarding_guest(&tokens)) {
        // These inline whole functions away before the checker sees them, so a
        // coverage map would silently omit them.
        if crate::coverage_export::enabled() { return Err(crate::coverage_unsupported()); }
        return Ok(lowered);
    }
    let mut templates = Vec::<Template>::new();
    let mut i = 0;
    let mut braces = 0usize;
    let mut nominal_blocks = 0usize;
    while i < tokens.len() {
        if word(&tokens[i]) == Some("define")
            && tokens
                .get(i + 1)
                .and_then(word)
                .is_some_and(|kind| matches!(kind, "class" | "actor" | "enum" | "module"))
        {
            nominal_blocks += 1;
        }
        if word(&tokens[i]) == Some("end") && braces == 0 && nominal_blocks > 0 {
            nominal_blocks -= 1;
        }
        if tokens[i].tok == Tok::LBrace {
            braces += 1;
        }
        if tokens[i].tok == Tok::RBrace {
            braces = braces.saturating_sub(1);
        }
        if let Some(template) = template_at(&tokens, i)? {
            if braces > 0 || nominal_blocks > 0 {
                return Err(error(
                    template.pos,
                    "E_UNSUPPORTED",
                    "generic methods or nested generic functions are not supported by the browser compiler",
                ));
            }
            if templates.len() == MAX_GENERIC_FUNCTIONS {
                return Err(error(template.pos, "E_SOURCE_LIMIT", "too many generic function templates"));
            }
            if templates.iter().any(|t| t.name == template.name) {
                return Err(error(template.pos, "E_DUPLICATE", "duplicate generic function template"));
            }
            i = template.end;
            templates.push(template);
        } else {
            i += 1;
        }
    }
    if templates.is_empty() {
        return Ok(tokens);
    }
    // The current scalar profile has no lexical resolution between methods,
    // actor scopes and source-local generic callables. Refuse mixed nominal
    // source rather than redirecting a method invocation into a free function.
    if tokens
        .windows(2)
        .any(|w| word(&w[0]) == Some("define") && matches!(word(&w[1]), Some("class" | "actor" | "state" | "module" | "enum")))
    {
        if let Some(diagnostic) = mixed_nominal_value_diagnostic(&tokens, &templates) {
            return Err(diagnostic);
        }
        return Err(error(
            templates[0].pos,
            "E_UNSUPPORTED",
            "scalar generics mixed with nominal declarations need scope-aware resolution",
        ));
    }
    let mut base = Vec::new();
    let mut begin = 0;
    for template in &templates {
        base.extend_from_slice(&tokens[begin..template.start]);
        begin = template.end;
    }
    base.extend_from_slice(&tokens[begin..]);
    // There is no safe overloading or shadowed callable resolution in the
    // bounded specializer. A same-named concrete callable or binding must
    // not have its references rewritten into a different generic function.
    for template in &templates {
        if base
            .windows(2)
            .any(|w| (word(&w[0]) == Some("fnc") || word(&w[0]) == Some("routine")) && word(&w[1]) == Some(template.name.as_str()))
            || base
                .windows(2)
                .any(|w| matches!(word(&w[0]), Some("val" | "let" | "const")) && word(&w[1]) == Some(template.name.as_str()))
            || base.windows(3).any(|w| {
                (word(&w[1]) == Some(template.name.as_str())
                    && scalar(&w[0]).is_some()
                    && matches!(w[2].tok, Tok::Comma | Tok::RParen | Tok::Assign | Tok::LParen))
                    || (word(&w[0]) == Some(template.name.as_str())
                        && w[1].tok == Tok::Colon
                        && scalar(&w[2]).is_some())
            })
        {
            return Err(error(
                template.pos,
                "E_DUPLICATE",
                "generic function name conflicts with a callable or local binding",
            ));
        }
    }
    let eof = base.pop().ok_or_else(|| error(Pos::default(), "E_SYNTAX", "empty source"))?;
    if eof.tok != Tok::Eof {
        return Err(error(eof.pos, "E_SYNTAX", "missing end-of-source"));
    }
    let mut out = Vec::new();
    let mut requested: BTreeMap<(usize, Vec<String>), String> = BTreeMap::new();
    let mut at = 0;
    while at < base.len() {
        let tid = word(&base[at]).and_then(|name| templates.iter().position(|template| template.name == name));
        let Some(tid) = tid else {
            out.push(base[at].clone());
            at += 1;
            continue;
        };
        if at > 0 && matches!(base[at - 1].tok, Tok::Dot | Tok::ColonColon) {
            return Err(error(
                base[at].pos,
                "E_GENERIC_SCOPE",
                "generic function name cannot be rebound through member or namespace access",
            ));
        }
        if let Some(slots) = channel_formal_slots(&templates[tid]) {
            return Err(check_direct_channel_call(&templates[tid], &slots, &base, at));
        }
        let mut args_at = at + 1;
        let explicit = if base.get(args_at).map(|t| &t.tok) == Some(&Tok::Lt) {
            Some(explicit_slots(&templates[tid], &base, &mut args_at)?)
        } else {
            None
        };
        let bare = base.get(args_at).map(|t| &t.tok) != Some(&Tok::LParen);
        let bare_args;
        let (actuals, end) = if bare {
            if explicit.is_some() {
                return Err(error(base[at].pos, "E_INFER", "explicit generic arguments require a parenthesized call"));
            }
            let (args, end) = bare_values(&base, at)?;
            bare_args = args;
            (bare_args.as_slice(), end)
        } else {
            let end = pair(&base, args_at, Tok::LParen, Tok::RParen)
                .ok_or_else(|| error(base[at].pos, "E_SYNTAX", "unclosed generic call"))?;
            (&base[args_at + 1..end], end)
        };
        // The first compiler profile must not silently leave nested generic
        // calls in rewritten arguments, which could change overload meaning.
        if actuals
            .iter()
            .any(|token| word(token).is_some_and(|name| templates.iter().any(|candidate| candidate.name == name)))
        {
            return Err(error(
                base[at].pos,
                "E_UNSUPPORTED",
                "nested generic calls require a scope-aware type solver",
            ));
        }
        let inferred = context(&base, at, if bare { end - 1 } else { end });
        let template = &templates[tid];
        let ordered;
        let witness = if value_label(actuals).is_some() {
            ordered = named_witnesses(template, &base[..at], actuals, base[at].pos)?;
            ordered.as_slice()
        } else {
            actuals
        };
        let types = bind_types(template, explicit, witness, inferred, base[at].pos)?;
        let key = (tid, types.clone());
        if !requested.contains_key(&key) {
            if requested.len() == MAX_INSTANCES {
                return Err(error(base[at].pos, "E_SOURCE_LIMIT", "too many generic instances"));
            }
            let generated = format!("__atto_generic_{tid}_{}", types.join("_"));
            if tokens.iter().any(|t| word(t) == Some(generated.as_str())) {
                return Err(error(base[at].pos, "E_DUPLICATE", "generated generic name collides with source"));
            }
            requested.insert(key.clone(), generated);
        }
        let generated = requested.get(&key).expect("specialization inserted");
        out.push(Token {
            tok: Tok::Ident(generated.clone()),
            pos: base[at].pos,
        });
        out.push(Token { tok: Tok::LParen, pos: base[args_at].pos });
        out.extend_from_slice(actuals);
        out.push(Token { tok: Tok::RParen, pos: base[if bare { end - 1 } else { end }].pos });
        at = if bare { end } else { end + 1 };
    }
    if templates
        .iter()
        .enumerate()
        .any(|(tid, _)| !requested.keys().any(|key| key.0 == tid))
    {
        return Err(error(
            templates[0].pos,
            "E_UNSUPPORTED",
            "uninstantiated generic definition cannot be type-checked in this browser profile",
        ));
    }
    // Bound all expanded instances before cloning any template body.
    let projected = requested.keys().fold(out.len().checked_add(1), |total, (tid, _)| {
        let t = &templates[*tid];
        let removed = t.binder_end.checked_sub(t.name_offset + 1)?;
        let length = t.source.len().checked_sub(removed)?
            .checked_sub(usize::from(word(&t.source[0]) == Some("pub")))?;
        total?.checked_add(length)
    });
    if projected.is_none_or(|n| n > MAX_TOKENS) {
        return Err(error(templates[0].pos, "E_SOURCE_LIMIT", "expanded generics exceed token budget"));
    }
    for ((tid, to), generated) in &requested {
        out.extend(specialize(&templates[*tid], to, generated)?);
    }
    out.push(eof);
    debug_assert!(out.len() <= MAX_TOKENS);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    const GENERIC: &str = "fnc calculate<T>(int x): T { return (x + 3) as T; }";

    #[test]
    fn scalar_specialization_rewrites_both_template_and_call() {
        let src = format!("{GENERIC} pub fnc main(): int {{ val y = calculate(5) as float; return 0; }}");
        let lowered = lower(lex(&src).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.iter().filter(|w| **w == "__atto_generic_0_float").count() >= 2);
        assert!(!words.iter().any(|w| *w == "calculate"));
        assert!(!words.iter().any(|w| *w == "T"));
        assert_eq!(lowered.last().map(|t| &t.tok), Some(&Tok::Eof));
    }

    #[test]
    fn distinct_types_create_distinct_instances() {
        let src = format!("{GENERIC} pub fnc main(): int {{ val x = calculate<int>(5); val y = calculate(5) : float; return x; }}");
        let lowered = lower(lex(&src).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.contains(&"__atto_generic_0_int"));
        assert!(words.contains(&"__atto_generic_0_float"));
    }

    #[test]
    fn no_generic_source_keeps_identical_tokens() {
        let src = "pub fnc main(): int { return 42; }";
        let lexed = lex(src).unwrap();
        let lowered = lower(lexed.clone()).unwrap();
        assert_eq!(
            lowered.iter().map(|t| &t.tok).collect::<Vec<_>>(),
            lexed.iter().map(|t| &t.tok).collect::<Vec<_>>()
        );
    }

    #[test]
    fn ambiguous_and_shadowed_instances_are_rejected() {
        for (src, code) in [
            (
                format!("{GENERIC} pub fnc main(): int {{ val x = calculate(5); return 0; }}"),
                "E_INFER",
            ),
            (
                format!("{GENERIC} pub fnc main(): int {{ val x = calculate<int>(5) as float; return 0; }}"),
                "E_TYPE",
            ),
            (
                format!("{GENERIC} pub fnc main(): int {{ val calculate = 9; return 0; }}"),
                "E_DUPLICATE",
            ),
        ] {
            assert_eq!(lower(lex(&src).unwrap()).unwrap_err().code, code);
        }
    }

    #[test]
    fn template_type_variable_does_not_rewrite_runtime_bindings_or_values() {
        for source in [
            "fnc calculate<T>(int x): T { val T = 5; return x as T; } pub fnc main(): int { return calculate<int>(5); }",
            "fnc calculate<T>(int x): T { return T; } pub fnc main(): int { return calculate<int>(5); }",
            "fnc calculate<T>(int x): T { return x.T as T; } pub fnc main(): int { return calculate<int>(5); }",
        ] {
            assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_GENERIC_SCOPE", "{source}");
        }
    }

    #[test]
    fn member_and_nested_generic_invocations_are_explicitly_rejected() {
        for (source, expected) in [
            (
                "fnc calculate<T>(int x): T { return x as T; } pub fnc main(): int { return obj.calculate<int>(5); }",
                "E_GENERIC_SCOPE",
            ),
            (
                "fnc calculate<T>(int x): T { return x as T; } pub fnc main(): int { return calculate<int>(calculate<int>(5)); }",
                "E_UNSUPPORTED",
            ),
        ] {
            assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, expected, "{source}");
        }
    }

    #[test]
    fn type_first_formal_parameter_can_use_the_generic_type_variable() {
        let source = "fnc identity<T>(T x): T { return x; } pub fnc main(): int { return identity<int>(5); }";
        let lowered = lower(lex(source).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.contains(&"__atto_generic_0_int"));
        assert!(!words.contains(&"T"));
    }

    #[test]
    fn scalar_type_first_formal_cannot_shadow_generic_callable() {
        let source = "fnc calculate<T>(int x): T { return x as T; } \
                      fnc evaluate(int calculate): int { return calculate; } \
                      pub fnc main(): int { return calculate<int>(5); }";
        assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_DUPLICATE");
    }

    #[test]
    fn colon_formal_and_typed_local_cannot_shadow_generic_callable() {
        let generic = "fnc calculate<T>(int x): T { return x as T; } ";
        for fragment in [
            "fnc evaluate(calculate: int): int { return calculate; } ",
            "fnc evaluate(): int { let calculate: int = 1; return calculate; } ",
            "fnc evaluate(): int { const calculate: int = 1; return calculate; } ",
        ] {
            let source = format!("{generic}{fragment}pub fnc main(): int {{ return calculate<int>(5); }}");
            assert_eq!(lower(lex(&source).unwrap()).unwrap_err().code, "E_DUPLICATE", "{fragment}");
        }
    }

    #[test]
    fn specialization_budget_rejects_before_materializing_large_instances() {
        let mut source = String::new();
        for n in 0..MAX_GENERIC_FUNCTIONS {
            source.push_str(&format!("fnc repeat{n}<T>(int x): T {{ "));
            for _ in 0..120 {
                source.push_str("val unused = 1; ");
            }
            source.push_str("return x as T; } ");
        }
        source.push_str("pub fnc main(): int { ");
        for n in 0..MAX_GENERIC_FUNCTIONS {
            for ty in ["int", "float", "bool", "string"] {
                source.push_str(&format!("val v = repeat{n}<{ty}>(5); "));
            }
        }
        source.push_str("return 0; }");
        let tokens = lex(&source).unwrap();
        assert!(tokens.len() < MAX_TOKENS, "test must start under the original lexer limit");
        assert_eq!(lower(tokens).unwrap_err().code, "E_SOURCE_LIMIT");
    }

    #[test]
    fn ternary_value_arm_is_not_a_generic_type_position() {
        for body in [
            "return true ? 1 : T;",
            "return (true ? 1 : T);",
            "return true ? (1 + 2) : T;",
            "return true ? 1 : (false ? 2 : T);",
        ] {
            let source = format!("fnc choose<T>(): T {{ {body} }} pub fnc main(): int {{ return choose<int>(); }}");
            assert_eq!(lower(lex(&source).unwrap()).unwrap_err().code, "E_GENERIC_SCOPE", "{source}");
        }
    }

    #[test]
    fn ordinary_generic_type_positions_survive_ternary_guard() {
        for body in ["return (true ? 1 : 2) as T;", "return (true ? 1 : 2) : T;", "val x: T = 1; return x;"] {
            let source = format!("fnc choose<T>(): T {{ {body} }} pub fnc main(): int {{ return choose<int>(); }}");
            let lowered = lower(lex(&source).unwrap()).unwrap();
            assert!(lowered.iter().all(|t| word(t) != Some("T")));
            assert!(lowered.iter().any(|t| word(t) == Some("__atto_generic_0_int")));
        }
    }

    #[test]
    fn nested_generic_method_never_becomes_an_unchecked_free_function() {
        let src = "define class C as pub fnc calculate<T>(int x): T { return x as T; } end pub fnc main(): int { return 0; }";
        assert_eq!(lower(lex(src).unwrap()).unwrap_err().code, "E_UNSUPPORTED");
    }
    #[test]
    fn ternary_value_arms_do_not_become_type_tokens() {
        for body in ["return true ? 1 : T;", "return (true ? 1 : T);",
            "return true ? (1 + 2) : T;", "return true ? 1 : (false ? 2 : T);"] {
            let source = format!("fnc choose<T>(): T {{ {body} }} pub fnc main(): int {{ return choose<int>(); }}");
            assert_eq!(lower(lex(&source).unwrap()).unwrap_err().code, "E_GENERIC_SCOPE", "{source}");
        }
        let source = "fnc first<T,U>(T a,U b): T { return true ? a : U; } pub fnc main(): int { return first<int,bool>(42,true); }";
        assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_GENERIC_SCOPE");
        for body in ["return (true ? 1 : 2) as T;", "return (true ? 1 : 2) : T;", "val x: T = 1; return x;"] {
            let source = format!("fnc choose<T>(): T {{ {body} }} pub fnc main(): int {{ return choose<int>(); }}");
            let lowered = lower(lex(&source).unwrap()).unwrap();
            assert!(lowered.iter().all(|t| word(t) != Some("T")));
        }
    }

    #[test]
    fn ordered_multi_slot_instances_and_cross_slot_rejection() {
        let source = "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val b = first<bool,int>(true,1); return first<int,bool>(20,b) + first<int,bool>(22,false); }";
        let lowered = lower(lex(source).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert_eq!(words.iter().filter(|w| **w == "__atto_generic_0_int_bool").count(), 3);
        assert_eq!(words.iter().filter(|w| **w == "__atto_generic_0_bool_int").count(), 2);
        assert!(crate::compile(source).is_ok());
        let four = "fnc first<T,U,V,W>(T a,U b,V c,W d): T { return a; } pub fnc main(): int { return first<int,bool,int,bool>(42,true,1,false); }";
        assert!(crate::compile(four).is_ok());
        let inferred = "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first(42,true); }";
        assert!(crate::compile(inferred).is_ok());
        let ambiguous = "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val x = 42; return first(x,true); }";
        assert!(crate::compile(ambiguous).is_err());
        for expression in ["first<int,bool>(42,1)", "first<int,int>(42,true)", "first<int>(42,true)",
            "first<int,bool,int>(42,true)", "first<i8,bool>(42,true)"] {
            let src = format!("fnc first<T,U>(T a,U b): T {{ return a; }} pub fnc main(): int {{ return {expression}; }}");
            assert!(crate::compile(&src).is_err(), "{expression}");
        }
    }

    #[test]
    fn generic_shadow_and_preclone_expansion_are_bounded() {
        for formal in ["int identity", "identity: int"] {
            let source = format!("fnc identity<T>(T x): T {{ return x; }} fnc other({formal}): int {{ return identity; }} pub fnc main(): int {{ return identity<int>(42); }}");
            assert_eq!(lower(lex(&source).unwrap()).unwrap_err().code, "E_DUPLICATE");
        }
        let mut source = String::new();
        for n in 0..MAX_GENERIC_FUNCTIONS {
            source.push_str(&format!("fnc repeat{n}<T>(int x): T {{ "));
            for _ in 0..120 { source.push_str("val unused = 1; "); }
            source.push_str("return x as T; } ");
        }
        source.push_str("pub fnc main(): int { ");
        for n in 0..MAX_GENERIC_FUNCTIONS {
            for ty in ["int", "float", "bool", "string"] {
                source.push_str(&format!("val v = repeat{n}<{ty}>(5); "));
            }
        }
        source.push_str("return 0; }");
        let tokens = lex(&source).unwrap();
        assert!(tokens.len() < MAX_TOKENS);
        assert_eq!(lower(tokens).unwrap_err().code, "E_SOURCE_LIMIT");
    }

    #[test]
    fn channel_generic_direct_witnesses_remain_non_executable() {
        let first = "fnc carry<T>(Channel<T> x): Channel<T> { return x; } ";
        let choose = "fnc choose<T,U>(Channel<T> x,Channel<U> y): Channel<T> { return x; } ";
        let same = "fnc choose<T>(Channel<T> x,Channel<T> y): Channel<T> { return x; } ";
        for (decl,call,code) in [
            (first,"carry<i8>(Channel.new<i8>(1))","E_CHANNEL_GUEST_UNSUPPORTED"),
            (first,"carry(Channel.new<i8>(1))","E_CHANNEL_GUEST_UNSUPPORTED"),
            (first,"carry<int>(Channel.new<i8>(1))","E_CHANNEL_WIDTH"),
            (first,"carry<i64>(Channel.new<int>(1))","E_CHANNEL_GUEST_UNSUPPORTED"),
            (choose,"choose<i8,int>(Channel.new<i8>(1),Channel.new<int>(1))","E_CHANNEL_GUEST_UNSUPPORTED"),
            (choose,"choose(Channel.new<i8>(1),Channel.new<int>(1))","E_CHANNEL_GUEST_UNSUPPORTED"),
            (choose,"choose<i8,i8>(Channel.new<i8>(1),Channel.new<int>(1))","E_CHANNEL_WIDTH"),
            (same,"choose(Channel.new<i8>(1),Channel.new<int>(1))","E_CHANNEL_WIDTH"),
            (same,"choose(Channel.new<i8>(1),Channel.new<i8>(1))","E_CHANNEL_GUEST_UNSUPPORTED"),
            (first,"carry<i8>(unknown)","E_INFER"),
            (first,"carry<i8,int>(Channel.new<i8>(1))","E_TYPE"),
            (first,"carry<i8>(Channel.new<i8>(0))","E_INFER"),
        ] {
            let source=format!("{decl} pub fnc main(): int {{ val x = {call}; return 42; }}");
            let e=lower(lex(&source).unwrap()).unwrap_err();
            assert_eq!(e.code,code,"{source}: {e}");
            let e=crate::compile(&source).expect_err(&source);
            assert_eq!(e.code,code,"{source}: {e}");
        }
    }

    #[test]
    fn channel_immutable_local_witnesses_fail_closed_at_scope_boundaries() {
        let decl="fnc carry<T>(Channel<T> x): Channel<T> { return x; } ";
        for (body,code) in [
            ("val original = Channel.new<i8>(1); val output = carry<i8>(original);","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val Channel<i8> original = Channel.new<i8>(1); val output = carry<int>(original);","E_CHANNEL_WIDTH"),
            ("val original = Channel.new<i8>(1); val alias = original; val output = carry(alias);","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val original = Channel.new<i8>(1); val alias = original; val output = carry<i64>(alias);","E_CHANNEL_WIDTH"),
            ("let original = Channel.new<i8>(1); val output = carry<i8>(original);","E_INFER"),
            ("val original = Channel.new<i8>(1); original = Channel.new<int>(1); val output = carry<i8>(original);","E_INFER"),
            ("val original = Channel.new<i8>(1); val original = Channel.new<int>(1); val output = carry<i8>(original);","E_INFER"),
            ("val Channel<int> original = Channel.new<i8>(1); val output = carry<i8>(original);","E_INFER"),
            ("val original = Channel.new<i8>(1); val original = carry<i8>(original);","E_INFER"),
            ("val original = Channel.new<i8>(1); if true then val output = carry<i8>(original); fi","E_INFER"),
        ] {
            let src=format!("{decl} pub fnc main(): int {{ {body} return 42; }}");
            assert_eq!(lower(lex(&src).unwrap()).unwrap_err().code,code,"{src}");
            assert_eq!(crate::compile(&src).expect_err(&src).code,code,"{src}");
        }
    }

    #[test]
    fn channel_mixed_scalar_and_result_width_diagnostics() {
        let cases=[
            ("fnc choose<T>(Channel<T> a,Channel<T> b,T seed): Channel<T> { return a; }","val a = Channel.new<i8>(1); val b = Channel.new<i8>(1); val out = choose(a,b,127);","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("fnc choose<T>(Channel<T> a,Channel<T> b,T seed): Channel<T> { return a; }","val a = Channel.new<i8>(1); val b = Channel.new<int>(1); val out = choose(a,b,42);","E_CHANNEL_WIDTH"),
            ("fnc choose<T>(Channel<T> a,T seed): Channel<T> { return a; }","val a = Channel.new<i8>(1); val out = choose(a,128);","E_CHANNEL_LITERAL_RANGE"),
            ("fnc choose<T>(T seed,Channel<T> a): Channel<T> { return a; }","val a = Channel.new<i8>(1); val out = choose(-128,a);","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("fnc choose<T>(T seed,Channel<T> a): Channel<T> { return a; }","val a = Channel.new<i8>(1); val out = choose(-129,a);","E_CHANNEL_LITERAL_RANGE"),
            ("fnc choose<T>(Channel<T> a,T seed): Channel<T> { return a; }","val a = Channel.new<i8>(1); val out = choose(a,unknown);","E_INFER"),
            ("fnc choose<T,U>(Channel<T> a,U seed): Channel<T> { return a; }","val a = Channel.new<i8>(1); val out = choose(a,42);","E_INFER"),
            ("fnc carry<T>(Channel<T> a): Channel<T> { return a; }","val Channel<i8> a = Channel.new<i8>(1); val Channel<int> out = carry<i8>(a);","E_CHANNEL_WIDTH"),
            ("fnc carry<T>(Channel<T> a): Channel<T> { return a; }","val Channel<i8> a = Channel.new<i8>(1); val Channel<i8> out = carry<i8>(a);","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("fnc choose<T,U>(Channel<T> a,Channel<U> b): Channel<U> { return b; }","val a = Channel.new<i8>(1); val b = Channel.new<int>(1); val Channel<i8> out = choose(a,b);","E_CHANNEL_WIDTH"),
            ("fnc choose<T,U>(Channel<T> a,Channel<U> b): Channel<U> { return b; }","val a = Channel.new<i8>(1); val b = Channel.new<int>(1); val Channel<int> out = choose(a,b);","E_CHANNEL_GUEST_UNSUPPORTED"),
        ];
        for (decl,body,code) in cases {
            let src=format!("{decl} fnc compute(): int {{ {body} return 42; }}");
            assert_eq!(lower(lex(&src).unwrap()).unwrap_err().code,code,"{src}");
            assert_eq!(crate::compile(&src).expect_err(&src).code,code,"{src}");
        }
    }

    #[test]
    fn channel_identity_write_checks_immediate_literal_only() {
        let decl="fnc carry<T>(Channel<T> input): Channel<T> { return input; }";
        for (body,code) in [
            ("val original = Channel.new<i8>(1); val transported = carry<i8>(original); writech transported, 127;","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val original = Channel.new<i8>(1); val transported = carry<i8>(original); writech transported, 128;","E_CHANNEL_LITERAL_RANGE"),
            ("val original = Channel.new<i8>(1); val transported = carry(original); writech transported, -129;","E_CHANNEL_LITERAL_RANGE"),
            ("val original = Channel.new<i8>(1); val transported = carry(original); writech transported, -128;","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val original = Channel.new<i8>(1); val Channel<i8> transported = carry(original); writech transported, 128;","E_CHANNEL_LITERAL_RANGE"),
            ("val original = Channel.new<i8>(1); val transported = carry(original); writech original, 128;","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val original = Channel.new<i8>(1); val transported = carry(original); transported = original; writech transported, 128;","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val original = Channel.new<i8>(1); val transported = carry(original); if true then writech transported, 128; fi","E_CHANNEL_GUEST_UNSUPPORTED"),
            ("val original = Channel.new<i8>(1); val transported = carry(original); writech transported, 127+1;","E_CHANNEL_GUEST_UNSUPPORTED"),
        ] {
            let src=format!("{decl} fnc compute(): int {{ {body} return 9; }}");
            assert_eq!(lower(lex(&src).unwrap()).unwrap_err().code,code,"{src}");
            assert_eq!(crate::compile(&src).expect_err(&src).code,code,"{src}");
        }
        let src="fnc carry<T>(Channel<T> input): Channel<T> { return unknown; } fnc compute(): int { val original = Channel.new<i8>(1); val transported = carry(original); writech transported, 128; return 9; }";
        assert_eq!(crate::compile(src).expect_err(src).code,"E_CHANNEL_GUEST_UNSUPPORTED");
    }

}

#[cfg(test)]
mod generic_lifetime_source_tests {
    use super::*;
    use crate::lexer::lex;
    #[test]
    fn explicit_lifetime_signatures_fail_closed_with_precise_origin_diagnostics() {
        for (decl, code) in [
            ("fnc id<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }", "E_LIFETIME_GUEST_UNSUPPORTED"),
            ("fnc id<T, lifetime! a>(Borrow<T, lt=a> x) -> Borrow<T, lt=a> { return x; }", "E_LIFETIME_GUEST_UNSUPPORTED"),
            ("fnc id<T, lt! a, lt! b>(Borrow<T, lt=a> x, Borrow<T, lt=b> y): Borrow<T, lt=a> { return y; }", "E_LIFETIME"),
            ("fnc id<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=static> { return x; }", "E_LIFETIME"),
            ("fnc id<T, lt! a, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }", "E_LIFETIME"),
            ("fnc id<T, lt! a>(Borrow<T, lt=b> x): Borrow<T, lt=a> { return x; }", "E_LIFETIME"),
            ("fnc id<T, lt!a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }", "E_LIFETIME"),
            ("fnc id<T, lt ! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }", "E_LIFETIME"),
            ("fnc id<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return missing; }", "E_LIFETIME"),
            ("fnc id<T, U, lt! a>(Borrow<T, lt=a> x): Borrow<U, lt=a> { return x; }", "E_LIFETIME"),
        ] {
            let source=format!("{decl} pub fnc main(): int {{ return 42; }}");
            assert_eq!(lower(lex(&source).unwrap()).unwrap_err().code,code,"{source}");
            assert_eq!(crate::compile(&source).unwrap_err().code,code,"{source}");
        }
    }
    #[test]
    fn scalar_generic_and_opaque_comment_control() {
        let source="/* fnc id<T, lt! a> */ fnc id<T>(T x): T { return x; } pub fnc main(): int { return id<int>(42); }";
        assert!(crate::compile(source).is_ok());
    }
}

#[cfg(test)]
mod shared_identity_guest_tests {
    use super::*;
    use crate::lexer::lex;
    const DECL:&str="define class Left as pub let int value = 20; end define class Right as pub let int value = 22; end fnc identity<T, lt! a>(Borrow<T, lt=a> x): Borrow<T, lt=a> { return x; }";
    fn source(body:&str)->String{format!("{DECL} pub fnc main(): int {{ {body} }}")}
    #[test]
    fn real_checked_loan_lowering_two_types() {
        let src=source("val x = new Left(); val y = new Right(); val first = identity(x); val second = identity(y); return 2 * first.value + second.value - 20;");
        let lowered=lower(lex(&src).unwrap()).unwrap();
        assert_eq!(lowered.iter().filter(|x|word(x)==Some("borrow")).count(),2);
        assert!(lowered.iter().all(|x|word(x)!=Some("identity")));
        let emitted=crate::compile(&src).unwrap();
        let (checked,loans)=crate::compile_with_loan_binding_census(&src).unwrap();
        assert_eq!(checked,emitted);
        assert!(crate::compile_with_original_source_loan_binding_census(&src).is_err());
        assert_eq!(loans.len(),2);
        assert!(loans.iter().all(|l|l.kind==crate::loan_binding_census::Kind::SharedClass && l.field.is_none() && !l.reads.is_empty() && l.end.is_some()));
        assert_ne!(loans[0].owner,loans[1].owner);
        assert_ne!(loans[0].alias,loans[1].alias);
        assert!(crate::compile(&src.replace("lt! a","lifetime! a")).is_ok());
    }
    #[test]
    fn no_ownership_escape_or_scope_guessing() {
        for body in [
            "val x = new Left(); val a = identity(x); val b = identity(a); return b.value;",
            "val x = new Left(); val a = identity(x); x.value = 3; return a.value;",
            "val x = new Left(); val a = identity(x); val b = take! x; return a.value;",
            "val x = new Left(); val a = identity(x); return a;",
            "val x = new Left(); return identity(x).value;",
            "val x = new Left(); val identity = identity(x); return identity.value;",
            "val x = new Left(); val a = identity(new Left()); return a.value;",
            "val x = new Left(); val a = identity(x); val x = new Right(); return a.value;",
            "val x = new Left(); val a = identity(x); return a.missing;",
        ] {
            let s=source(body);
            assert!(crate::compile(&s).is_err(),"{s}");
        }
    }
}

#[cfg(test)]
mod readonly_forwarding_guest_tests {
    use super::*;
    use crate::lexer::lex;
    const IMPLICIT:&str=include_str!("../tests/fixtures/canonical-formal-forwarding/canonical_formal_forward_implicit.atto");
    const EXPLICIT:&str=include_str!("../tests/fixtures/canonical-formal-forwarding/canonical_formal_forward_explicit.atto");
    #[test]
    fn exact_shared_fixtures_checked_loan_and_equal_wasm() {
        for source in [IMPLICIT,EXPLICIT] {
            let lower=lower_readonly_forwarding_guest(&lex(source).unwrap()).expect("closed forwarding profile");
            assert_eq!(lower.iter().filter(|t|word(t)==Some("borrow")).count(),1);
            assert!(lower.iter().all(|t|word(t)!=Some("process")&&word(t)!=Some("calculate")));
            let bytes=crate::compile(source).unwrap();
            let (checked,loans)=crate::compile_with_loan_binding_census(source).unwrap();
            assert_eq!(bytes,checked);
            assert!(crate::compile_with_original_source_loan_binding_census(source).is_err());
            assert_eq!(loans.len(),1);
            assert_eq!(loans[0].kind,crate::loan_binding_census::Kind::SharedClass);
            assert!(loans[0].reads.len()>=2&&loans[0].end.is_some());
        }
        assert_eq!(crate::compile(IMPLICIT).unwrap(),crate::compile(EXPLICIT).unwrap());
    }
    #[test]
    fn deny_unproven_origins_authority_and_effects() {
        for (old,new) in [
            ("process(borrow! data)","process(data)"),
            ("borrow! Data","borrow ! Data"),
            ("borrow! Data","borrow! mut Data"),
            ("calculate(data)","calculate(borrow! mut data)"),
            ("calculate(data)","process(data)"),
            ("calculate(data)","calculate(other)"),
            ("data.x + data.y","data.x + data.missing"),
            ("return data.x","data.x = 7; return data.x"),
            ("fnc calculate","pub fnc calculate"),
            ("let Data data","let Data atto_forward_loan_v1"),
        ] {
            let source=IMPLICIT.replace(old,new);
            assert_ne!(source,IMPLICIT);
            assert!(lower_readonly_forwarding_guest(&lex(&source).unwrap()).is_none(),"{source}");
            assert!(crate::compile(&source).is_err(),"{source}");
        }
    }
}

#[cfg(test)]
mod shared_selector_guest_tests {
    const DECL:&str="define class C as pub let int value = 21; end define class D as pub let int value = 22; end fnc choose<T, lt! a>(bool first, Borrow<T, lt=a> x, Borrow<T, lt=a> y): Borrow<T, lt=a> { if first { return x; } return y; }";
    fn source(body:&str)->String{format!("{DECL} pub fnc main(): int {{ {body} }}")}
    #[test]
    fn literal_selector_both_origins_and_census() {
        let src=source("val x = new C(); let mut y = new C(); y.value = 22; val a = choose(true, x, y); val b = choose(false, x, y); return 2 * a.value + b.value - 22;");
        let (bytes,loans)=crate::compile_with_loan_binding_census(&src).unwrap();
        assert_eq!(bytes,crate::compile(&src).unwrap());
        assert!(crate::compile_with_original_source_loan_binding_census(&src).is_err());
        assert_eq!(loans.len(),2);
        assert_ne!(loans[0].owner,loans[1].owner);
        assert!(loans.iter().all(|l|l.kind==crate::loan_binding_census::Kind::SharedClass&&l.end.is_some()));
        let same=source("val x = new C(); val a = choose(false, x, x); return a.value + x.value;");
        assert!(crate::compile(&same).is_ok());
    }
    #[test]
    fn dynamic_or_unproved_selector_fails_closed() {
        for body in [
            "val x = new C(); val y = new D(); val a = choose(true, x, y); return a.value;",
            "val x = new C(); val y = new C(); val a = choose(x.value == 21, x, y); return a.value;",
            "val x = new C(); let y = new C(); val a = choose(true, x, y); y.value = 22; return a.value;",
            "val x = new C(); val y = new C(); val a = choose(true, x, y); val b = choose(false, x, a); return b.value;",
            "val x = new C(); val y = new C(); val a = choose(true, x, y); return a;",
        ] {assert!(crate::compile(&source(body)).is_err(),"{body}");}
        let good=source("val x = new C(); val y = new C(); val a = choose(true, x, y); return a.value;");
        assert!(crate::compile(&good.replace("if first { return x; }","if first { return y; }")).is_err());
    }
}

#[cfg(test)]
mod named_single_slot_tests {
    use super::*;
    use crate::lexer::lex;

    #[test]
    fn named_and_positional_calls_use_one_checked_specialization() {
        let source = "fnc identity<T>(T x): T { return x; } pub fnc main(): int { return identity<T=int>(20) + identity<int>(22); }";
        let lowered = lower(lex(source).unwrap()).unwrap();
        assert_eq!(lowered.iter().filter(|t| word(t) == Some("__atto_generic_0_int")).count(), 3);
        assert!(crate::compile(source).is_ok());
        assert_eq!(crate::compile(source).unwrap(), crate::compile(source).unwrap());
    }

    #[test]
    fn malformed_or_mixed_named_bindings_fail_closed() {
        for expr in ["identity<U=int>(42)", "identity<t=int>(42)", "identity<T=3>(42)",
            "identity<T=int,T=int>(42)", "identity<T=int,bool>(42)", "identity[T=int](42)",
            "identity<T=int](42)", "identity<T=int>", "identity<T=int>(true)"] {
            let source = format!("fnc identity<T>(T x): T {{ return x; }} pub fnc main(): int {{ return {expr}; }}");
            assert!(crate::compile(&source).is_err(), "{expr}");
        }
    }

    #[test]
    fn named_slots_preserve_scope_and_check_each_specialized_argument() {
        let shadow = "fnc identity<T>(T x): T { return x; } fnc other(int identity): int { return identity; } pub fnc main(): int { return identity<T=int>(42); }";
        assert_eq!(lower(lex(shadow).unwrap()).unwrap_err().code, "E_DUPLICATE");
        let multi = "fnc first<T,U>(T x,U y): T { return x; } pub fnc main(): int { return first<T=int,U=bool>(42,true); }";
        assert!(crate::compile(multi).is_ok());
        assert!(crate::compile(&multi.replace("U=bool", "U=int")).is_err());
    }
    #[test]
    fn mixed_nominal_generic_argument_uses_ordinary_value_lookup() {
        let source = include_str!("../tests/fixtures/fail/1000-class-type-as-generic-value.atto");
        let tokens = lex(source).unwrap();
        let argument = tokens.iter().rev().find(|t| word(t) == Some("Parcel")).unwrap().pos;
        let rejected = lower(tokens).unwrap_err();
        assert_eq!(rejected.code, "E_TYPE_NOT_VALUE");
        assert_eq!(rejected.pos, argument);
        let rejected = crate::compile(source).unwrap_err();
        assert_eq!(rejected.code, "E_TYPE_NOT_VALUE");
        assert_eq!(rejected.pos, argument);
    }

    #[test]
    fn diagnostic_projection_never_admits_mixed_nominal_programs() {
        for source in [
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { val int Parcel = 42; return identity(Parcel); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return identity<int>(42); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return identity(42); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { return other.identity(Parcel); }",
            "define class Parcel as end fnc identity<T>(T item): T { return item; } pub fnc main(): int { val identity = 1; return identity(Parcel); }",
        ] {
            assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_UNSUPPORTED", "{source}");
        }
    }

}
