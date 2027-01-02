//! One token spelling for every function type.
//!
//! The spec gives one type many spellings (atto-spec decision
//! 2026-12-31-function-types-and-async): `fnc(A) => R`, `(A) => R`, `(A) -> R`,
//! `(A). => R`, `|A|. => R` and `Fnc<R, (A)>`, each with either arrow. This pass
//! rewrites them to `fnc(A) => R` where a type is declared, so that the later
//! passes and the parser see one form. Everything else keeps its tokens.
use crate::lexer::{Tok, Token};

const MAX_DEPTH: usize = 32;

struct Found {
    end: usize,
    tokens: Vec<Token>,
}

fn word(t: &[Token], i: usize) -> Option<&str> {
    match t.get(i).map(|t| &t.tok) {
        Some(Tok::Ident(word)) => Some(word),
        _ => None,
    }
}

fn is(t: &[Token], i: usize, tok: &Tok) -> bool {
    t.get(i).is_some_and(|t| t.tok == *tok)
}

/// A type: a function type, or a name with optional type arguments.
fn any_type(t: &[Token], i: usize, depth: usize) -> Option<Found> {
    if depth > MAX_DEPTH {
        return None;
    }
    if let Some(found) = function_type(t, i, depth) {
        return Some(found);
    }
    let name = word(t, i)?;
    if matches!(name, "fnc" | "val" | "let" | "const" | "mut" | "rebind" | "return") {
        return None;
    }
    let mut end = i + 1;
    if is(t, end, &Tok::Lt) {
        loop {
            end = any_type(t, end + 1, depth + 1)?.end;
            if !is(t, end, &Tok::Comma) {
                break;
            }
        }
        if !is(t, end, &Tok::Gt) {
            return None;
        }
        end += 1;
    }
    Some(Found { end, tokens: t[i..end].to_vec() })
}

/// `(A, B)` or `|A, B|`, rewritten to `(A, B)`.
fn parameters(t: &[Token], i: usize, depth: usize) -> Option<Found> {
    let close = match &t.get(i)?.tok {
        Tok::LParen => Tok::RParen,
        Tok::Pipe => Tok::Pipe,
        _ => return None,
    };
    // `(|A, B|)` is `(A, B)`.
    if close == Tok::RParen && is(t, i + 1, &Tok::Pipe) {
        if let Some(inner) = parameters(t, i + 1, depth + 1) {
            if is(t, inner.end, &Tok::RParen) {
                return Some(Found { end: inner.end + 1, ..inner });
            }
        }
    }
    let mut tokens = vec![Token { tok: Tok::LParen, pos: t[i].pos }];
    let mut at = i + 1;
    while !is(t, at, &close) {
        let item = any_type(t, at, depth + 1)?;
        at = item.end;
        tokens.extend(item.tokens);
        if is(t, at, &Tok::Comma) {
            tokens.push(t[at].clone());
            at += 1;
        } else if !is(t, at, &close) {
            return None;
        }
    }
    tokens.push(Token { tok: Tok::RParen, pos: t[at].pos });
    Some(Found { end: at + 1, tokens })
}

fn function_type(t: &[Token], i: usize, depth: usize) -> Option<Found> {
    let pos = t.get(i)?.pos;
    let mut tokens = vec![Token { tok: Tok::Ident("fnc".into()), pos }];
    if word(t, i) == Some("Fnc") && is(t, i + 1, &Tok::Lt) {
        let result = any_type(t, i + 2, depth + 1)?;
        if !is(t, result.end, &Tok::Comma) {
            return None;
        }
        let dot = usize::from(is(t, result.end + 1, &Tok::Dot));
        let list = parameters(t, result.end + 1 + dot, depth + 1)?;
        if !is(t, list.end, &Tok::Gt) {
            return None;
        }
        tokens.extend(list.tokens);
        tokens.push(Token { tok: Tok::FatArrow, pos });
        tokens.extend(result.tokens);
        return Some(Found { end: list.end + 1, tokens });
    }
    let start = if word(t, i) == Some("fnc") { i + 1 } else { i };
    let list = parameters(t, start, depth + 1)?;
    let dot = is(t, list.end, &Tok::Dot);
    let arrow = list.end + usize::from(dot);
    // `|a| -> b` without the dot is a lambda.
    let lambda = start == i && !dot && is(t, i, &Tok::Pipe) && is(t, arrow, &Tok::Arrow);
    if lambda || !(is(t, arrow, &Tok::FatArrow) || is(t, arrow, &Tok::Arrow)) {
        return None;
    }
    let result = any_type(t, arrow + 1, depth + 1)?;
    tokens.extend(list.tokens);
    tokens.push(Token { tok: Tok::FatArrow, pos: t[arrow].pos });
    tokens.extend(result.tokens);
    Some(Found { end: result.end, tokens })
}

/// Whether the type at `start..end` is where a declaration has a type.
fn declares(t: &[Token], start: usize, end: usize) -> bool {
    let named = word(t, end).is_some_and(|w| !matches!(w, "as" | "is" | "then" | "do" | "over" | "and" | "or" | "xor"))
        && t.get(end + 1).is_some_and(|t| matches!(t.tok, Tok::Comma | Tok::RParen | Tok::Assign | Tok::LeftArrow));
    let before = start.checked_sub(1).map(|i| &t[i].tok);
    // After a lambda head, `: (A, B) -> body` is a tuple result and a body.
    let annotated = before == Some(&Tok::Colon)
        && !matches!(start.checked_sub(2).map(|i| &t[i].tok), Some(Tok::Pipe))
        && t.get(end).is_some_and(|t| matches!(t.tok, Tok::LBrace | Tok::Assign | Tok::LeftArrow | Tok::Comma | Tok::RParen));
    let alias = before == Some(&Tok::Assign) && is(t, end, &Tok::Semi) && start >= 3 && word(t, start - 3) == Some("type");
    named || annotated || alias
}

pub(crate) fn normalize(t: Vec<Token>) -> Vec<Token> {
    let starts = |t: &Token| matches!(&t.tok, Tok::FatArrow | Tok::Arrow) || matches!(&t.tok, Tok::Ident(w) if w == "Fnc");
    if !t.iter().any(starts) {
        return t;
    }
    let mut out = Vec::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        let candidate = matches!(&t[i].tok, Tok::LParen | Tok::Pipe) || matches!(word(&t, i), Some("fnc" | "Fnc"));
        // `name(` is a call or a parameter list, never a type.
        let called = is(&t, i, &Tok::LParen) && i > 0 && word(&t, i - 1).is_some_and(|w| !matches!(w, "val" | "let" | "const" | "mut" | "rebind"));
        if candidate && !called {
            if let Some(found) = function_type(&t, i, 0).filter(|found| declares(&t, i, found.end)) {
                out.extend(found.tokens);
                i = found.end;
                continue;
            }
        }
        out.push(t[i].clone());
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::lex;

    fn spelled(source: &str) -> Vec<Tok> {
        normalize(lex(source).unwrap()).into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn every_spelling_gives_the_same_tokens() {
        let want = spelled("fnc f(fnc(int, int) => int g): int { return 1; }");
        for ty in [
            "fnc(int, int) -> int", "(int, int) => int", "(int, int) -> int", "(int, int). => int", "(int, int). -> int",
            "|int, int|. => int", "|int, int|. -> int", "|int, int| => int", "Fnc<int, (int, int)>", "Fnc<int, .(int, int)>",
            "Fnc<int, (|int, int|)>",
        ] {
            assert_eq!(spelled(&format!("fnc f({ty} g): int {{ return 1; }}")), want, "{ty}");
        }
    }

    #[test]
    fn lambdas_calls_and_declarations_keep_their_tokens() {
        for source in [
            "fnc f(int a, int b): (int, int) { return (a, b); }",
            "val f = |a, b| -> a;",
            "val f = |int a, int b| : (int, int) -> (b, a);",
            "val x = f(a) -> b;",
            "fnc f(Fnc<int, int> g, int x): int { return g(x); }",
            "match x { on 1 -> y, on 2 -> z }",
            "val m = { (a) => b, (c) => d };",
        ] {
            let plain: Vec<Tok> = lex(source).unwrap().into_iter().map(|t| t.tok).collect();
            assert_eq!(spelled(source), plain, "{source}");
        }
    }
}
