//! Bounded scalar generic specialization before the production Rust parser.
//! This does not implement general generics. Only braced, source-local
//! named callables with up to four unconstrained scalar type parameters are eligible.
//! Defaults name an admitted scalar or an earlier parameter.
//! Multiple slots accept explicit arguments or complete direct scalar literal witnesses.
//! Single-slot context inference is unchanged.
//! Every instantiated body is checked by the normal parser and Wasm backend.

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token, MAX_TOKENS};
use std::collections::BTreeMap;

const MAX_GENERIC_FUNCTIONS: usize = 16;
const MAX_INSTANCES: usize = 64;
const MAX_GENERIC_SLOTS: usize = 4;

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

#[derive(Clone, Copy)]
enum DefaultType {
    Scalar(&'static str),
    Earlier(usize),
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
        let default = if tokens.get(cursor).map(|t| &t.tok) == Some(&Tok::Assign) {
            let value = tokens.get(cursor + 1).ok_or_else(|| error(token.pos, "E_SYNTAX", "generic default requires a type"))?;
            cursor += 2;
            if let Some(ty) = scalar(value) {
                Some(DefaultType::Scalar(ty))
            } else if let Some(slot) = word(value).and_then(|name| parameters.iter().position(|earlier| earlier == name)) {
                Some(DefaultType::Earlier(slot))
            } else {
                return Err(error(value.pos, "E_TYPE", "generic default must name a scalar or an earlier type parameter"));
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
    let result_slot = if tokens.get(params_end + 1).map(|t| &t.tok) == Some(&Tok::Colon)
        && tokens.get(params_end + 3).map(|t| &t.tok) == Some(&Tok::LBrace) {
        tokens.get(params_end + 2).and_then(word).and_then(|w| parameters.iter().position(|p| p == w))
    } else { None };
    let mut body = params_end + 1;
    while body < tokens.len() && tokens[body].tok != Tok::LBrace {
        if matches!(tokens[body].tok, Tok::Semi | Tok::ColonColon | Tok::Eof) {
            return Err(error(tokens[i].pos, "E_UNSUPPORTED", "generic function needs a braced body"));
        }
        body += 1;
    }
    if body == tokens.len() {
        return Err(error(tokens[i].pos, "E_SYNTAX", "generic function body missing"));
    }
    let end = pair(tokens, body, Tok::LBrace, Tok::RBrace).ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic body"))? + 1;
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

fn resolve_type_slots(
    template: &Template, mut slots: Vec<Option<&'static str>>, pos: Pos, code: &'static str,
) -> Result<Vec<String>, Diagnostic> {
    for (slot, default) in template.defaults.iter().enumerate() {
        if slots[slot].is_none() {
            slots[slot] = match default {
                Some(DefaultType::Scalar(ty)) => Some(ty),
                Some(DefaultType::Earlier(earlier)) => slots[*earlier],
                None => None,
            };
        }
        if slots[slot].is_none() {
            return Err(error(pos, code, "missing generic type argument; supply a type or a scalar witness"));
        }
    }
    Ok(slots.into_iter().flatten().map(str::to_owned).collect())
}

// The normal checker validates the specialized parameter and result types.
// Only direct scalar literals contribute argument type witnesses here.
fn infer_literal_slots(template: &Template, args: &[Token], expected: Option<&'static str>, pos: Pos) -> Result<Vec<String>, Diagnostic> {
    let fail = || error(pos, "E_INFER", "multiple generic slots require complete direct scalar literal witnesses or explicit type arguments");
    let end = pair(&template.source, template.binder_end, Tok::LParen, Tok::RParen).ok_or_else(fail)?;
    let arity = |tokens: &[Token]| {
        usize::from(!tokens.is_empty()) + tokens.iter().filter(|t| t.tok == Tok::Comma).count()
    };
    let formals = &template.source[template.binder_end + 1..end];
    let formal_count = arity(formals);
    if formal_count != arity(args) { return Err(error(pos, "E_TYPE", "generic call argument arity mismatch")); }
    let mut slots = vec![None; template.parameters.len()];
    let has_defaults = template.defaults.iter().any(Option::is_some);
    let formals = formals.split(|t| t.tok == Tok::Comma);
    let actuals = args.split(|t| t.tok == Tok::Comma);
    for (formal, actual) in formals.zip(actuals).take(formal_count) {
        let ty = match formal {
            [ty, name] if word(name).is_some() => ty,
            [name, colon, ty] if word(name).is_some() && colon.tok == Tok::Colon => ty,
            _ => return Err(fail()),
        };
        let actual_ty = match actual {
            [t] => match &t.tok {
                Tok::Int(Some(n)) if *n <= i64::MAX as u64 => Some("int"),
                Tok::Float(_) => Some("float"),
                Tok::Str(_) => Some("string"),
                Tok::Ident(v) if v == "true" || v == "false" => Some("bool"),
                _ => None,
            },
            _ => None,
        };
        let Some(actual_ty) = actual_ty else {
            if has_defaults { continue; }
            return Err(fail());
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
    if let (Some(slot), Some(want)) = (template.result_slot, expected) {
        if slots[slot].is_some_and(|old| old != want) {
            return Err(error(pos, "E_TYPE", "inferred generic result conflicts with expected type"));
        }
        if has_defaults {
            slots[slot] = Some(want);
        }
    }
    resolve_type_slots(template, slots, pos, "E_INFER")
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
pub fn lower(tokens: Vec<Token>) -> Result<Vec<Token>, Diagnostic> {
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
        let template = &templates[tid];
        let mut args_at = at + 1;
        let explicit = if base.get(args_at).map(|t| &t.tok) == Some(&Tok::Lt) {
            let mut chosen = vec![None; template.parameters.len()];
            let mut next_positional = 0;
            let mut saw_named = false;
            args_at += 1;
            loop {
                let slot = if base.get(args_at + 1).map(|t| &t.tok) == Some(&Tok::Assign) {
                    saw_named = true;
                    let slot = base.get(args_at).and_then(word)
                        .and_then(|name| template.parameters.iter().position(|p| p == name))
                        .ok_or_else(|| error(base[at].pos, "E_TYPE", "unknown named generic parameter"))?;
                    args_at += 2;
                    slot
                } else {
                    if saw_named {
                        return Err(error(base[at].pos, "E_TYPE", "positional generic argument follows a named argument"));
                    }
                    let slot = next_positional;
                    next_positional += 1;
                    slot
                };
                let ty = base.get(args_at).and_then(scalar).ok_or_else(|| {
                    error(base[at].pos, "E_UNSUPPORTED_TYPE", "generic type argument must be an admitted scalar")
                })?;
                let target = chosen.get_mut(slot).ok_or_else(|| error(base[at].pos, "E_TYPE", "generic type argument arity mismatch"))?;
                if target.replace(ty).is_some() {
                    return Err(error(base[at].pos, "E_DUPLICATE", "duplicate generic type argument"));
                }
                args_at += 1;
                match base.get(args_at).map(|t| &t.tok) {
                    Some(Tok::Comma) => args_at += 1,
                    Some(Tok::Gt) => { args_at += 1; break; }
                    _ => return Err(error(base[at].pos, "E_UNSUPPORTED", "expected generic type argument list")),
                }
            }
            Some(resolve_type_slots(template, chosen, base[at].pos, "E_TYPE")?)
        } else {
            None
        };
        if base.get(args_at).map(|t| &t.tok) != Some(&Tok::LParen) {
            return Err(error(base[at].pos, "E_INFER", "generic callable cannot escape as a value"));
        }
        let end = pair(&base, args_at, Tok::LParen, Tok::RParen).ok_or_else(|| error(base[at].pos, "E_SYNTAX", "unclosed generic call"))?;
        // The first compiler profile must not silently leave nested generic
        // calls in rewritten arguments, which could change overload meaning.
        if base[args_at + 1..end]
            .iter()
            .any(|token| word(token).is_some_and(|name| templates.iter().any(|candidate| candidate.name == name)))
        {
            return Err(error(
                base[at].pos,
                "E_UNSUPPORTED",
                "nested generic calls require a scope-aware type solver",
            ));
        }
        let inferred = context(&base, at, end);
        // A single-slot call retains its historical contextual admission rule.
        // Multiple slots require independent direct witnesses or explicit types.
        // A result annotation checks the result slot, never fills missing slots.
        let types = match explicit {
            Some(types) => {
                let slot = if template.parameters.len() == 1 { Some(0) } else { template.result_slot };
                if let (Some(slot), Some(expected)) = (slot, inferred) {
                    if types[slot] != expected {
                        return Err(error(base[at].pos, "E_TYPE", "explicit type argument conflicts with expected result"));
                    }
                }
                types
            }
            None if template.parameters.len() == 1 && template.defaults[0].is_none() => vec![inferred.ok_or_else(|| {
                error(base[at].pos, "E_INFER", "unknown generic result type: use <Type>, : Type, as Type or typed binding")
            })?.into()],
            None => infer_literal_slots(template, &base[args_at + 1..end], inferred, base[at].pos)?,
        };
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
        out.extend_from_slice(&base[args_at..=end]);
        at = end + 1;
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
    if out.len() > MAX_TOKENS {
        return Err(error(Pos::default(), "E_SOURCE_LIMIT", "expanded generics exceed token budget"));
    }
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

#[cfg(test)]
mod named_slot_tests {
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
    fn named_slots_support_scalar_reordering_without_bypassing_scope() {
        let shadow = "fnc identity<T>(T x): T { return x; } fnc other(int identity): int { return identity; } pub fnc main(): int { return identity<T=int>(42); }";
        assert_eq!(lower(lex(shadow).unwrap()).unwrap_err().code, "E_DUPLICATE");
        let multi = "fnc first<T,U>(T x,U y): T { return x; } pub fnc main(): int { return first<U=bool,T=int>(42,true); }";
        assert!(crate::compile(multi).is_ok());
    }
}
