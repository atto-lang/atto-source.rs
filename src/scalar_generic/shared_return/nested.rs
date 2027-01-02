//! Scalar replacement of a nonescaping, single-field wrapper around a fresh
//! leaf. The only observable state is the leaf's scalar field. The original
//! parent binding is the loan root and retains its mutability qualifiers.
//! Reject any other construction, identity observation or escaping use.
use super::*;

fn path(c: &mut Cursor<'_>, root: &str, member: &str) -> Option<()> {
    c.keyword(root)?;
    c.eat(Tok::Dot)?;
    c.keyword(member)
}

pub(super) fn lower(tokens: &[Token]) -> Option<Vec<Token>> {
    let mut c = Cursor { tokens, i: 0 };
    c.keyword("define")?;
    c.keyword("class")?;
    let leaf = c.id()?;
    c.keyword("as")?;
    let fields = c.i;
    for kw in ["pub", "let", "int"] {
        c.keyword(kw)?;
    }
    let scalar = c.id()?;
    c.eat(Tok::Assign)?;
    if !matches!(tokens.get(c.i)?.tok, Tok::Int(Some(_))) {
        return None;
    }
    c.i += 1;
    c.eat(Tok::Semi)?;
    c.keyword("end")?;
    let mut out = tokens[..c.i].to_vec();
    let parent_start = c.i;
    c.keyword("define")?;
    c.keyword("class")?;
    let parent = c.id()?;
    if leaf == parent {
        return None;
    }
    c.keyword("as")?;
    out.extend_from_slice(&tokens[parent_start..c.i]);
    out.extend_from_slice(&tokens[fields..parent_start]);
    for kw in ["pub", "let"] {
        c.keyword(kw)?;
    }
    let writable = c.keyword("mut").is_some();
    c.keyword(leaf)?;
    let member = c.id()?;
    let initialized = c.eat(Tok::Assign).is_some();
    if initialized {
        c.keyword("new")?;
        c.keyword(leaf)?;
        c.eat(Tok::LParen)?;
        c.eat(Tok::RParen)?;
    }
    c.eat(Tok::Semi)?;
    let method = c.keyword("pub").is_some();
    if !method {
        c.keyword("end")?;
        c.keyword("fnc")?;
    }
    let getter = c.id()?;
    if [parent, leaf, "main"].contains(&getter) || (method && getter == member) {
        return None;
    }
    c.eat(Tok::LParen)?;
    let receiver = if method {
        "self"
    } else {
        c.keyword(parent)?;
        c.id()?
    };
    c.eat(Tok::RParen)?;
    c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
    if c.borrow(&[], true)?.0 != leaf {
        return None;
    }
    c.eat(Tok::LBrace)?;
    c.ret()?;
    path(&mut c, receiver, member)?;
    c.eat(Tok::Semi)?;
    c.eat(Tok::RBrace)?;
    if method {
        c.keyword("end")?;
    }

    // A private update helper may perform exactly one checked scalar
    // increment. The caller must supply an explicit mutable argument.
    let update = if c.keyword("fnc").is_some() {
        let name = c.id()?;
        if [getter, parent, leaf, "main"].contains(&name) {
            return None;
        }
        c.eat(Tok::LParen)?;
        c.keyword("mut")?;
        c.keyword(parent)?;
        let arg = c.id()?;
        c.eat(Tok::RParen)?;
        c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
        c.keyword("void")?;
        c.eat(Tok::LBrace)?;
        if !writable { return None; }
        c.keyword("set")?;
        path(&mut c, arg, member)?;
        c.eat(Tok::Dot)?;
        c.keyword(scalar)?;
        c.eat(Tok::LeftArrow)?;
        path(&mut c, arg, member)?;
        c.eat(Tok::Dot)?;
        c.keyword(scalar)?;
        c.eat(Tok::Plus)?;
        let delta = tokens.get(c.i)?;
        if !matches!(delta.tok, Tok::Int(Some(_))) {
            return None;
        }
        c.i += 1;
        c.eat(Tok::Semi)?;
        if c.keyword("return").is_some() { c.eat(Tok::Semi)?; }
        c.eat(Tok::RBrace)?;
        Some((name, delta))
    } else {
        None
    };
    let main = c.i;
    for kw in ["pub", "fnc", "main"] {
        c.keyword(kw)?;
    }
    c.eat(Tok::LParen)?;
    c.eat(Tok::RParen)?;
    c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
    c.keyword("int")?;
    c.eat(Tok::LBrace)?;
    out.extend_from_slice(&tokens[main..c.i]);
    let mut owners = BTreeMap::<&str, bool>::new();
    let mut views = BTreeSet::new();
    let mut values = BTreeSet::new();
    let mut locals = BTreeSet::new();
    loop {
        let start = c.i;
        if let Some((name, delta)) = update {
            if c.keyword(name).is_some() {
                c.eat(Tok::LParen)?;
                c.keyword("borrow")?;
                c.eat(Tok::Bang)?;
                let root = tokens.get(c.i)?.clone();
                if !*owners.get(c.id()?)? {
                    return None;
                }
                c.eat(Tok::RParen)?;
                c.eat(Tok::Semi)?;
                let pos = tokens[start].pos;
                let access = [
                    root,
                    Token { tok: Tok::Dot, pos },
                    Token {
                        tok: Tok::Ident(scalar.into()),
                        pos,
                    },
                ];
                out.push(Token { tok: Tok::Ident("set".into()), pos });
                out.extend_from_slice(&access);
                out.push(Token { tok: Tok::LeftArrow, pos });
                out.extend(access);
                out.push(Token { tok: Tok::Plus, pos });
                out.push(delta.clone());
                out.push(Token { tok: Tok::Semi, pos });
                continue;
            }
        }
        if !matches!(c.peek(), Some("let" | "val")) {
            break;
        }
        let fixed = c.peek() == Some("val");
        c.i += 1;
        let mutable = c.keyword("mut").is_some();
        let annotated = c.keyword(parent).is_some();
        let local = c.id()?;
        if [parent, leaf, getter].contains(&local)
            || update.is_some_and(|(name, _)| name == local)
            || !locals.insert(local)
            || locals.len() > 64
        {
            return None;
        }
        c.eat(Tok::Assign)?;
        if c.keyword("new").is_some() {
            c.keyword(parent)?;
            c.eat(Tok::LParen)?;
            out.extend_from_slice(&tokens[start..c.i]);
            if !initialized {
                // A fresh, default-constructed child has exactly the same
                // scalar initializer as the reduced parent layout.
                c.keyword("new")?;
                c.keyword(leaf)?;
                c.eat(Tok::LParen)?;
                c.eat(Tok::RParen)?;
            }
            let tail = c.i;
            c.eat(Tok::RParen)?;
            c.eat(Tok::Semi)?;
            owners.insert(local, mutable || fixed);
            out.extend_from_slice(&tokens[tail..c.i]);
            continue;
        }
        if !fixed || annotated || mutable {
            return None;
        }
        if c.peek().is_some_and(|id| views.contains(id)) {
            c.id()?;
            c.eat(Tok::Dot)?;
            c.keyword(scalar)?;
            c.eat(Tok::Semi)?;
            values.insert(local);
            out.extend_from_slice(&tokens[start..c.i]);
            continue;
        }
        if !method {
            c.keyword(getter)?;
            c.eat(Tok::LParen)?;
        }
        let root = tokens.get(c.i)?.clone();
        owners.get(c.id()?)?;
        if method {
            c.eat(Tok::Dot)?;
            c.keyword(getter)?;
            c.eat(Tok::LParen)?;
        }
        c.eat(Tok::RParen)?;
        c.eat(Tok::Semi)?;
        views.insert(local);
        out.extend_from_slice(&tokens[start..start + 3]);
        loan(&mut out, tokens[start + 3].pos, root);
    }
    if views.is_empty() {
        return None;
    }
    out.push(tokens.get(c.i)?.clone());
    c.ret()?;
    while tokens.get(c.i)?.tok != Tok::Semi {
        let t = &tokens[c.i];
        match &t.tok {
            Tok::Ident(id) => {
                out.push(t.clone());
                c.i += 1;
                if values.contains(id.as_str()) {
                    continue;
                }
                if owners.contains_key(id.as_str()) {
                    c.eat(Tok::Dot)?;
                    c.keyword(member)?;
                } else if !views.contains(id.as_str()) {
                    return None;
                }
                let dot = c.i;
                c.eat(Tok::Dot)?;
                c.keyword(scalar)?;
                out.extend_from_slice(&tokens[dot..c.i]);
            }
            Tok::Int(Some(_)) | Tok::Plus | Tok::Minus | Tok::Star | Tok::Slash | Tok::LParen | Tok::RParen => {
                out.push(t.clone());
                c.i += 1;
            }
            _ => return None,
        }
    }
    let end = c.i;
    c.eat(Tok::Semi)?;
    c.eat(Tok::RBrace)?;
    c.eat(Tok::Eof)?;
    if c.i != tokens.len() {
        return None;
    }
    out.extend_from_slice(&tokens[end..]);
    (out.len() <= MAX_TOKENS).then_some(out)
}
