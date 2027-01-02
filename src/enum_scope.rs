// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which names in an enum declaration belong to the enum itself: its variants,
//! the names of their fields and its type parameters. Everything else in it is
//! a use of another name. Import linking and module lowering rename only uses.
use crate::lexer::{Tok, Token};
use std::collections::BTreeSet;
use std::ops::Range;

fn word(t: &[Token], at: usize) -> Option<&str> {
    match t.get(at).map(|t| &t.tok) {
        Some(Tok::Ident(name)) => Some(name),
        _ => None,
    }
}

fn is(t: &[Token], at: usize, tok: &Tok) -> bool {
    t.get(at).is_some_and(|t| t.tok == *tok)
}

/// The end of the enum whose name stands at `name`, just after its `end` or
/// `}`, and the positions of its own names. `None` if it is not complete.
pub(crate) fn own_names(t: &[Token], name: usize) -> Option<(usize, BTreeSet<usize>)> {
    let mut own = BTreeSet::new();
    let mut params = BTreeSet::new();
    let mut at = name + 1;
    if is(t, at, &Tok::Lt) {
        let close = item_end(t, at + 1, &Tok::Gt)?;
        for param in items(t, at + 1..close) {
            own.insert(param.start);
            params.extend(word(t, param.start));
        }
        at = close + 1;
    }
    let braced = is(t, at, &Tok::LBrace);
    if !braced && word(t, at) != Some("as") {
        return None;
    }
    at += 1;
    loop {
        match &t.get(at)?.tok {
            Tok::RBrace if braced => break,
            Tok::Ident(end) if !braced && end == "end" => break,
            Tok::Ident(_) => {
                own.insert(at);
            }
            Tok::LBrace => {
                let close = item_end(t, at + 1, &Tok::RBrace)?;
                for field in items(t, at + 1..close) {
                    // `name: Type` or `Type name`.
                    own.insert(if is(t, field.start + 1, &Tok::Colon) { field.start } else { field.end - 1 });
                    own.extend(field.filter(|&i| word(t, i).is_some_and(|name| params.contains(name))));
                }
                at = close;
            }
            Tok::Eof => return None,
            _ => {}
        }
        at += 1;
    }
    Some((at + 1, own))
}

/// The own names of every enum in these tokens.
pub(crate) fn all_own_names(t: &[Token]) -> BTreeSet<usize> {
    (1..t.len())
        .filter(|&at| word(t, at - 1) == Some("enum") && word(t, at).is_some())
        .filter_map(|at| own_names(t, at))
        .flat_map(|(_, own)| own)
        .collect()
}

/// Where the list that starts at `at` closes, past any nested brackets.
fn item_end(t: &[Token], mut at: usize, close: &Tok) -> Option<usize> {
    let mut depth = 0usize;
    loop {
        let tok = &t.get(at)?.tok;
        if depth == 0 && tok == close {
            return Some(at);
        }
        depth = match step(tok) {
            1 => depth + 1,
            -1 => depth.checked_sub(1)?,
            _ => depth,
        };
        at += 1;
    }
}

/// The parts between the commas of a list, without empty ones.
fn items(t: &[Token], list: Range<usize>) -> Vec<Range<usize>> {
    let (mut found, mut start, mut depth) = (Vec::new(), list.start, 0i32);
    for at in list.clone() {
        depth += step(&t[at].tok);
        if depth == 0 && t[at].tok == Tok::Comma {
            found.push(start..at);
            start = at + 1;
        }
    }
    found.push(start..list.end);
    found.retain(|item| !item.is_empty());
    found
}

fn step(tok: &Tok) -> i32 {
    match tok {
        Tok::Lt | Tok::LParen | Tok::LBrace | Tok::LBracket => 1,
        Tok::Gt | Tok::RParen | Tok::RBrace | Tok::RBracket => -1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(source: &str) -> Vec<String> {
        let tokens = crate::lexer::lex(source).unwrap();
        all_own_names(&tokens).into_iter().filter_map(|at| word(&tokens, at).map(str::to_owned)).collect()
    }

    #[test]
    fn variants_are_names_and_field_types_are_uses() {
        assert_eq!(own("define enum Color as Red Green end fnc f(Red r): int { return 1; }"), ["Red", "Green"]);
        assert_eq!(own("define enum Shape { Dot, Line { from: Point, Point to } }"), ["Dot", "Line", "from", "to"]);
        assert_eq!(own("define enum Shape as Dot Line { Array<Point> all, by: Dot } end"), ["Dot", "Line", "all", "by"]);
    }

    #[test]
    fn type_parameters_belong_to_the_enum() {
        let source = "define enum Tree<T, E = Point> { Leaf, Node { left: Tree<T>, T value, error: E } }";
        assert_eq!(own(source), ["T", "E", "Leaf", "Node", "left", "T", "T", "value", "error", "E"]);
    }

    #[test]
    fn an_incomplete_enum_has_no_end() {
        for source in ["define enum A as B", "define enum A { B {", "define enum A<T", "define enum A B"] {
            assert!(own(source).is_empty(), "{source}");
        }
    }
}
