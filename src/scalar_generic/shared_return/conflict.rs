//! Diagnose conflicts before the ordinary parser rejects an unsupported
//! ownership formal or named argument. Never admits or rewrites a program.
//! Only resolve backward, unambiguous calls on named roots in a straight-line
//! body. Preserve source evaluation order independently of formal order.
use super::*;
use crate::diag::Diagnostic;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Read,
    Write,
    Take,
}
use Mode::*;

fn mode(c: &mut Cursor<'_>) -> Option<Mode> {
    if matches!(c.peek(), Some("take" | "borrow")) {
        let take = c.peek() == Some("take");
        let word = c.tokens.get(c.i)?;
        c.i += 1;
        let bang = c.tokens.get(c.i)?;
        if word.pos.line != bang.pos.line || word.pos.col + if take { 4 } else { 6 } != bang.pos.col {
            return None;
        }
        c.eat(Tok::Bang)?;
        if take {
            return Some(Take);
        }
    }
    Some(if c.keyword("mut").is_some() { Write } else { Read })
}

pub(in crate::scalar_generic) fn check(tokens: &[Token]) -> Option<Diagnostic> {
    if tokens.len() > 4096 {
        return None;
    }
    let mut c = Cursor { tokens, i: 0 };
    let mut classes = BTreeSet::new();
    while c.keyword("define").is_some() {
        c.keyword("class")?;
        if !classes.insert(c.id()?) {
            return None;
        }
        c.keyword("as")?;
        while c.keyword("pub").is_some() {
            c.keyword("let")?;
            c.keyword("int")?;
            c.id()?;
            c.eat(Tok::Assign)?;
            if !matches!(tokens.get(c.i)?.tok, Tok::Int(Some(_))) {
                return None;
            }
            c.i += 1;
            c.eat(Tok::Semi)?;
        }
        c.keyword("end")?;
    }
    let mut signatures = BTreeMap::new();
    let mut bodies = Vec::new();
    while c.keyword("pub").is_some() || c.peek() == Some("fnc") {
        c.keyword("fnc")?;
        let name = c.id()?;
        c.eat(Tok::LParen)?;
        let mut params = Vec::new();
        let mut roots = BTreeMap::new();
        if c.eat(Tok::RParen).is_none() {
            loop {
                let access = mode(&mut c)?;
                let ty = c.id()?;
                let id = c.id()?;
                if !classes.contains(ty) || roots.insert(id, (ty, access)).is_some() {
                    return None;
                }
                params.push((id, ty, access));
                if c.eat(Tok::RParen).is_some() {
                    break;
                }
                c.eat(Tok::Comma)?;
            }
        }
        c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
        c.keyword("int")?;
        let end = super::super::pair(tokens, c.i, Tok::LBrace, Tok::RBrace)?;
        if signatures.insert(name, (c.i, params)).is_some() {
            return None;
        }
        bodies.push((c.i + 1, end, roots));
        c.i = end + 1;
    }
    c.eat(Tok::Eof)?;
    for (start, end, mut roots) in bodies {
        c.i = start;
        while matches!(c.peek(), Some("val" | "let")) {
            c.i += 1;
            c.keyword("mut");
            let annotation = if c.peek().is_some_and(|t| classes.contains(t)) {
                Some(c.id()?)
            } else {
                None
            };
            let id = c.id()?;
            c.eat(Tok::Assign)?;
            c.keyword("new")?;
            let ty = c.id()?;
            if !classes.contains(ty) || annotation.is_some_and(|t| t != ty) || roots.insert(id, (ty, Take)).is_some() {
                return None;
            }
            c.eat(Tok::LParen)?;
            c.eat(Tok::RParen)?;
            c.eat(Tok::Semi)?;
        }
        if c.ret().is_none() || tokens.get(c.i + 1)?.tok != Tok::LParen {
            continue;
        }
        let (decl, params) = signatures.get(c.id()?)?;
        if *decl >= start - 1 {
            return None;
        }
        c.eat(Tok::LParen)?;
        let mut seen = BTreeMap::new();
        let mut supplied = BTreeSet::new();
        let mut failure = None;
        for i in 0..params.len() {
            if i != 0 {
                c.eat(Tok::Comma)?;
            }
            let slot = if tokens.get(c.i + 1)?.tok == Tok::Colon {
                let label = c.id()?;
                c.eat(Tok::Colon)?;
                params.iter().position(|p| p.0 == label)?
            } else {
                i
            };
            if !supplied.insert(slot) {
                return None;
            }
            let pos = tokens.get(c.i)?.pos;
            let actual = mode(&mut c)?;
            let id = c.id()?;
            let &(ty, authority) = roots.get(id)?;
            let (_, expected, formal) = params[slot];
            if ty != expected {
                return None;
            }
            let prior = seen.insert(id, actual);
            let error = if prior == Some(Take) {
                Some(("E_MOVED", "an earlier argument already consumed this owner"))
            } else if actual != formal || (authority == Read && actual != Read) || (authority == Write && actual == Take) {
                Some(("E_BORROW", "argument exceeds the declared loan authority"))
            } else if prior.is_some_and(|m| m != Read || actual != Read) {
                Some(("E_BORROW", "argument conflicts with a live loan in the same call"))
            } else {
                None
            };
            if let Some((code, why)) = error {
                failure.get_or_insert_with(|| Diagnostic::new(pos, code, why));
            }
        }
        c.eat(Tok::RParen)?;
        c.eat(Tok::Semi)?;
        if c.i != end {
            return None;
        }
        if failure.is_some() {
            return failure;
        }
    }
    None
}
