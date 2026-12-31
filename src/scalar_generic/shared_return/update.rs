//! Inline a private single-field increment as a lexical exclusive loan.
//! No effects, user-defined evaluation, or alias can escape the helper.
//! Unsupported signatures and callers remain intact for ordinary checking.
use super::*;
use crate::diag::Diagnostic;

pub(in crate::scalar_generic) fn lower(tokens: &[Token]) -> Option<Result<Vec<Token>, Diagnostic>> {
    let mut c = Cursor { tokens, i: 0 };
    c.keyword("define")?;
    c.keyword("class")?;
    let class = c.id()?;
    for kw in ["as", "pub", "let", "int"] {
        c.keyword(kw)?;
    }
    let field = c.id()?;
    c.eat(Tok::Assign)?;
    if !matches!(tokens.get(c.i)?.tok, Tok::Int(Some(_))) {
        return None;
    }
    c.i += 1;
    c.eat(Tok::Semi)?;
    c.keyword("end")?;
    let mut out = tokens[..c.i].to_vec();
    c.keyword("fnc")?;
    let name = c.id()?;
    if name == class || name == "main" {
        return None;
    }
    c.eat(Tok::LParen)?;
    c.keyword("mut")?;
    c.keyword(class)?;
    let arg = c.id()?;
    c.eat(Tok::RParen)?;
    c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
    c.keyword("void")?;
    c.eat(Tok::LBrace)?;
    c.keyword(arg)?;
    c.eat(Tok::Dot)?;
    c.keyword(field)?;
    c.eat(Tok::PlusAssign)?;
    let delta = tokens.get(c.i)?;
    if !matches!(delta.tok, Tok::Int(Some(_))) {
        return None;
    }
    c.i += 1;
    c.eat(Tok::Semi)?;
    c.eat(Tok::RBrace)?;
    let main = c.i;
    for kw in ["pub", "fnc", "main"] {
        c.keyword(kw)?;
    }
    c.eat(Tok::LParen)?;
    c.eat(Tok::RParen)?;
    c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
    c.keyword("int")?;
    c.eat(Tok::LBrace)?;
    if !matches!(c.peek(), Some("val" | "let")) {
        return None;
    }
    c.i += 1;
    let writable = c.keyword("mut").is_some();
    c.keyword(class);
    let owner = c.id()?;
    if [class, name].contains(&owner) {
        return None;
    }
    c.eat(Tok::Assign)?;
    c.keyword("new")?;
    c.keyword(class)?;
    c.eat(Tok::LParen)?;
    c.eat(Tok::RParen)?;
    c.eat(Tok::Semi)?;
    // Keep any preceding shared loans in the actual checked program.
    while c.keyword("val").is_some() {
        let view = c.id()?;
        if [class, name, owner].contains(&view) {
            return None;
        }
        c.eat(Tok::Assign)?;
        c.keyword("borrow")?;
        c.eat(Tok::Bang)?;
        c.keyword(owner)?;
        c.eat(Tok::Semi)?;
    }
    out.extend_from_slice(&tokens[main..c.i]);
    let pos = tokens.get(c.i)?.pos;
    c.keyword(name)?;
    c.eat(Tok::LParen)?;
    let exclusive = c.keyword("mut").is_some();
    let root = tokens.get(c.i)?.clone();
    c.keyword(owner)?;
    c.eat(Tok::RParen)?;
    c.eat(Tok::Semi)?;
    if !exclusive {
        return Some(Err(Diagnostic::new(
            pos,
            "E_BORROW_MUT_REQUIRED",
            "exclusive formal requires mut at the call site",
        )));
    }
    if !writable {
        return Some(Err(Diagnostic::new(
            pos,
            "E_BORROW",
            "exclusive argument requires a writable owner",
        )));
    }
    let alias = "atto_update_loan_v1";
    if tokens.iter().any(|t| word(t) == Some(alias)) {
        return None;
    }
    let ident = |s: &str| Token {
        tok: Tok::Ident(s.into()),
        pos,
    };
    let token = |tok| Token { tok, pos };
    out.extend([ident("val"), ident(alias), token(Tok::Assign)]);
    loan(&mut out, pos, root);
    out.insert(out.len() - 2, ident("mut"));
    let access = [ident(alias), token(Tok::Dot), ident(field)];
    out.extend_from_slice(&access);
    out.push(token(Tok::Assign));
    out.extend(access);
    out.extend([token(Tok::Plus), delta.clone(), token(Tok::Semi)]);
    out.extend_from_slice(&tokens[c.i..]);
    (out.len() <= MAX_TOKENS).then_some(Ok(out))
}
