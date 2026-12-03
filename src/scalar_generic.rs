//! Bounded scalar generic specialization before the production Rust parser.
//! This does not implement general generics. Only braced, source-local
//! named callables with up to two unconstrained scalar type parameters are eligible.
//! Two-slot instances require explicit positional scalar arguments and signature-only
//! type variables; Channel/nominal specialization and multi-slot inference remain unsupported.
//! Every instantiated body is checked by the normal parser and Wasm backend.

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token, MAX_TOKENS};
use std::collections::BTreeMap;

const MAX_GENERIC_FUNCTIONS: usize = 16;
const MAX_INSTANCES: usize = 64;

#[derive(Clone)]
struct Template {
    name: String,
    parameters: Vec<String>,
    generic_tokens: usize,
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
    let mut cursor = i + 3;
    loop {
        let token = tokens.get(cursor).ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "missing generic type parameter"))?;
        let parameter = word(token).ok_or_else(|| error(token.pos, "E_UNSUPPORTED", "generic type parameter required"))?;
        if scalar(token).is_some() || name == parameter || crate::parser::is_reserved(parameter)
            || parameters.iter().any(|p| p == parameter) {
            return Err(error(token.pos, "E_TYPE", "generic type parameter conflicts with a reserved type, function name or other slot"));
        }
        if parameters.len() == 2 {
            return Err(error(token.pos, "E_UNSUPPORTED", "at most two unconstrained scalar type parameters"));
        }
        parameters.push(parameter.into());
        cursor += 1;
        match tokens.get(cursor).map(|t| &t.tok) {
            Some(Tok::Comma) => cursor += 1,
            Some(Tok::Gt) => break,
            _ => return Err(error(token.pos, "E_UNSUPPORTED", "generic parameter list requires comma or closing angle")),
        }
    }
    let open = cursor + 1;
    if tokens.get(open).map(|t| &t.tok) != Some(&Tok::LParen) {
        return Err(error(tokens[i].pos, "E_UNSUPPORTED", "generic function requires formal parameter list"));
    }
    let params_end = pair(tokens, open, Tok::LParen, Tok::RParen)
        .ok_or_else(|| error(tokens[i].pos, "E_SYNTAX", "unclosed generic parameters"))?;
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
        generic_tokens: cursor - (i + 2) + 1,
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

fn specialize(template: &Template, to: &[String], private_name: &str) -> Result<Vec<Token>, Diagnostic> {
    let mut result = template.source.clone();
    result[template.name_offset].tok = Tok::Ident(private_name.into());
    result.drain(template.name_offset + 1..template.name_offset + 1 + template.generic_tokens);
    // Do not use a global identifier substitution: a type parameter is not
    // a value binding, a member name, a function name, or a capture.
    // Only scoped type positions in this bounded profile are admitted.
    let params_end = pair(&result, template.name_offset + 1, Tok::LParen, Tok::RParen)
        .ok_or_else(|| error(template.pos, "E_SYNTAX", "generic formal parameter list is unclosed"))?;
    for i in 0..result.len() {
        let Some(slot) = word(&result[i]).and_then(|w| template.parameters.iter().position(|p| p == w)) else {
            continue;
        };
        // Multi-slot profile does not rewrite expressions or body ascriptions.
        // Only direct signature positions are admissible; the production parser
        // still checks the entire instantiated body.
        let marker_type = if template.parameters.len() == 1 {
            i > 0 && (result[i - 1].tok == Tok::Colon || word(&result[i - 1]) == Some("as"))
        } else {
            i > template.name_offset + 1 && i < params_end && result[i - 1].tok == Tok::Colon
                || i == params_end + 2 && matches!(result[i - 1].tok, Tok::Colon | Tok::Arrow)
        };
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
        result[i].tok = Tok::Ident(to[slot].clone());
    }
    if word(&result[0]) == Some("pub") {
        result.remove(0);
    }
    Ok(result)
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
            // Port the conservative scope guard from #478 onto current main.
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
        let mut args_at = at + 1;
        let arity = templates[tid].parameters.len();
        let explicit = if base.get(args_at).map(|t| &t.tok) == Some(&Tok::Lt) {
            let mut value_at = args_at + 1;
            let mut chosen = Vec::<String>::new();
            for slot in 0..arity {
                if base.get(value_at + 1).map(|t| &t.tok) == Some(&Tok::Assign) {
                    if arity != 1 || base.get(value_at).and_then(word) != Some(templates[tid].parameters[slot].as_str()) {
                        return Err(error(base[at].pos, "E_TYPE", "named generic arguments are admitted only for one scalar slot"));
                    }
                    value_at += 2;
                }
                let ty = base.get(value_at).and_then(scalar).ok_or_else(||
                    error(base[at].pos, "E_UNSUPPORTED_TYPE", "generic type argument must be an admitted scalar"))?;
                chosen.push(ty.into());
                value_at += 1;
                let separator = if slot + 1 == arity { Tok::Gt } else { Tok::Comma };
                if base.get(value_at).map(|t| &t.tok) != Some(&separator) {
                    return Err(error(base[at].pos, "E_UNSUPPORTED", "generic call type argument count differs from template"));
                }
                value_at += 1;
            }
            args_at = value_at;
            Some(chosen)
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
        let inferred = if arity == 1 { context(&base, at, end).map(|t| vec![t.to_string()]) } else { None };
        if explicit.is_some() && inferred.is_some() && explicit != inferred {
            return Err(error(base[at].pos, "E_TYPE", "explicit type argument conflicts with expected result"));
        }
        let to = explicit.or(inferred).ok_or_else(|| {
            error(base[at].pos, "E_INFER", "unknown generic result type: use explicit scalar type arguments")
        })?;
        let key = (tid, to.clone());
        if !requested.contains_key(&key) {
            if requested.len() == MAX_INSTANCES {
                return Err(error(base[at].pos, "E_SOURCE_LIMIT", "too many generic instances"));
            }
            let generated = format!("__atto_generic_{tid}_{}", to.join("_"));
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
        // A single named runtime slot can be statically bound without a
        // general multi-argument reorder or changing lexical evaluation.
        // Admit only exact one-formal scalar signatures; every argument
        // expression still passes the production parser and type checker.
        if base.get(args_at + 2).map(|t| &t.tok) == Some(&Tok::Colon)
            && base.get(args_at + 1).and_then(word).is_some()
        {
            let template = &templates[tid];
            if arity != 1 {
                return Err(error(base[at].pos, "E_UNSUPPORTED", "named runtime arguments for multi-slot generics are not admitted"));
            }
            let open = template.name_offset + 1 + template.generic_tokens;
            let close = pair(&template.source, open, Tok::LParen, Tok::RParen)
                .ok_or_else(|| error(template.pos, "E_SYNTAX", "unclosed generic formal list"))?;
            let formal = &template.source[open + 1..close];
            let type_ok = |t: &Token| scalar(t).is_some() || word(t) == Some(template.parameters[0].as_str());
            let label = match formal {
                [ty, name] if type_ok(ty) => word(name),
                [name, colon, ty] if colon.tok == Tok::Colon && type_ok(ty) => word(name),
                _ => None,
            }.ok_or_else(|| error(base[at].pos, "E_UNSUPPORTED", "named generic call requires one scalar formal"))?;
            if base.get(args_at + 1).and_then(word) != Some(label) || args_at + 3 >= end {
                return Err(error(base[at].pos, "E_TYPE", "unknown or empty named runtime argument"));
            }
            out.push(base[args_at].clone());
            out.extend_from_slice(&base[args_at + 3..=end]);
        } else {
            out.extend_from_slice(&base[args_at..=end]);
        }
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
    // Bound expansion before cloning any template (#478 current-main port).
    let projected = requested.iter().fold(out.len().checked_add(1), |total, ((tid, _), _)| {
        let instance = &templates[*tid].source;
        let length = instance.len().checked_sub(templates[*tid].generic_tokens)?
            .checked_sub(usize::from(word(&instance[0]) == Some("pub")))?;
        total?.checked_add(length)
    });
    if !projected.is_some_and(|length| length <= MAX_TOKENS) {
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
    fn nested_generic_method_never_becomes_an_unchecked_free_function() {
        let src = "define class C as pub fnc calculate<T>(int x): T { return x as T; } end pub fnc main(): int { return 0; }";
        assert_eq!(lower(lex(src).unwrap()).unwrap_err().code, "E_UNSUPPORTED");
    }
    #[test]
    fn named_and_positional_scalar_types_share_one_specialization() {
        let source = "fnc identity<T>(T x): T { return x; } pub fnc main(): int { return identity<T=int>(20) + identity<int>(22); }";
        let lowered = lower(lex(source).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert_eq!(words.iter().filter(|w| **w == "__atto_generic_0_int").count(), 3);
        assert!(!words.contains(&"T"));
        assert!(crate::compile(source).is_ok());
    }

    #[test]
    fn malformed_named_scalar_generics_fail_before_wasm_emission() {
        for expression in ["identity<U=int>(42)", "identity<t=int>(42)",
            "identity<T=3>(42)", "identity<T=int,T=int>(42)",
            "identity<T=int,bool>(42)", "identity[T=int](42)",
            "identity<T=int](42)", "identity<T=int>"] {
            let source = format!("fnc identity<T>(T x): T {{ return x; }} pub fnc main(): int {{ return {expression}; }}");
            assert!(crate::compile(&source).is_err(), "{expression}");
        }
    }

    #[test]
    fn named_specialization_does_not_bypass_shadow_checks() {
        let source = "fnc identity<T>(T x): T { return x; } fnc other(int identity): int { return identity; } pub fnc main(): int { return identity<T=int>(42); }";
        assert_eq!(lower(lex(source).unwrap()).unwrap_err().code, "E_DUPLICATE");
    }

    #[test]
    fn projected_generic_expansion_is_bounded() {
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
                source.push_str(&format!("val v = repeat{n}<T={ty}>(5); "));
            }
        }
        source.push_str("return 0; }");
        let tokens = lex(&source).unwrap();
        assert!(tokens.len() < MAX_TOKENS);
        assert_eq!(lower(tokens).unwrap_err().code, "E_SOURCE_LIMIT");
    }

    #[test]
    fn named_runtime_slot_of_generic_scalar_is_checked() {
        let source = "fnc identity<T>(T value): T { return value; } pub fnc main(): int { return identity<T=int>(value:42); }";
        assert!(crate::compile(source).is_ok());
        for expression in ["identity<T=int>(wrong:42)", "identity<T=int>(value:)",
            "identity<T=int>(value:42,value:42)", "identity<T=int>(value:42,42)",
            "identity<T=int>(value:true)"] {
            let source = format!("fnc identity<T>(T value): T {{ return value; }} pub fnc main(): int {{ return {expression}; }}");
            assert!(crate::compile(&source).is_err(), "{expression}");
        }
    }

    #[test]
    fn independent_explicit_scalar_slots_compile_and_reuse_instances() {
        let source = "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { return first<int,bool>(20,true) + first<int,bool>(22,false); }";
        let lowered = lower(lex(source).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert_eq!(words.iter().filter(|w| **w == "__atto_generic_0_int_bool").count(), 3);
        assert!(!words.contains(&"T") && !words.contains(&"U"));
        assert!(crate::compile(source).is_ok());
        let reverse = "fnc first<T,U>(T a,U b): T { return a; } pub fnc main(): int { val b = first<bool,int>(true,1); return first<int,bool>(42,b); }";
        let lowered = lower(lex(reverse).unwrap()).unwrap();
        let words: Vec<_> = lowered.iter().filter_map(word).collect();
        assert!(words.contains(&"__atto_generic_0_bool_int") && words.contains(&"__atto_generic_0_int_bool"));
        assert!(crate::compile(reverse).is_ok());
    }

    #[test]
    fn independent_slots_reject_cross_slot_retag_and_unbound_inference() {
        for expression in ["first<int,bool>(42,1)", "first<int,int>(42,true)",
            "first<int>(42,true)", "first<int,bool,int>(42,true)",
            "first<T=int,U=bool>(42,true)", "first(42,true)",
            "first<i8,bool>(42,true)", "first<int,bool>(a:42,b:true)"] {
            let source = format!("fnc first<T,U>(T a,U b): T {{ return a; }} pub fnc main(): int {{ return {expression}; }}");
            assert!(crate::compile(&source).is_err(), "{expression}");
        }
        for source in [
            "fnc first<T,T>(T a,T b): T { return a; } pub fnc main(): int { return first<int,int>(1,2); }",
            "fnc first<T,U,V>(T a,U b,V c): T { return a; } pub fnc main(): int { return first<int,int,int>(1,2,3); }",
            "fnc first<T,U>(T a,U b): T { return true ? a : T; } pub fnc main(): int { return first<int,bool>(42,true); }",
        ] { assert!(crate::compile(source).is_err(), "{source}"); }
    }

}
