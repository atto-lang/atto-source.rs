//! Whole-unit lowering for private, pure shared-return functions. Only
//! direct-new owners and scalar field reads are admitted. Unsupported shapes
//! fall through intact to normal diagnostics. Never erase an unproved body.
use super::{scalar, word, Pos, Tok, Token, MAX_TOKENS};
use crate::lifetime_regions_v1::{instantiate_shared_return, InputLoanRegion, SharedReturnSignature};
use std::collections::{BTreeMap, BTreeSet};

mod nested;

struct Cursor<'a> {
    tokens: &'a [Token],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.i).and_then(word)
    }
    fn eat(&mut self, t: Tok) -> Option<()> {
        (self.tokens.get(self.i)?.tok == t).then(|| self.i += 1)
    }
    fn keyword(&mut self, s: &str) -> Option<()> {
        (self.peek() == Some(s)).then(|| self.i += 1)
    }
    fn id(&mut self) -> Option<&'a str> {
        let s = self.peek()?;
        if crate::parser::is_reserved(s) || scalar(&self.tokens[self.i]).is_some() {
            return None;
        }
        self.i += 1;
        Some(s)
    }
    fn ret(&mut self) -> Option<()> {
        self.keyword("return").or_else(|| self.eat(Tok::Caret))
    }
    fn borrow(&mut self, regions: &[&str], result: bool) -> Option<(&'a str, usize)> {
        self.keyword("Borrow")?;
        self.eat(Tok::Lt)?;
        let ty = if result && self.keyword("int").is_some() {
            "int"
        } else {
            self.id()?
        };
        let region = if regions.is_empty() {
            0
        } else {
            self.eat(Tok::Comma)?;
            self.keyword("lt")?;
            self.eat(Tok::Assign)?;
            let name = self.id()?;
            regions.iter().position(|r| *r == name)?
        };
        self.eat(Tok::Gt)?;
        Some((ty, region))
    }
}

struct Plan<'a> {
    name: &'a str,
    concrete: Option<&'a str>,
    inputs: Vec<usize>,
    regions: usize,
    result: usize,
    origins: Vec<usize>,
    field: Option<&'a str>,
}

impl<'a> Plan<'a> {
    fn parse(
        c: &mut Cursor<'a>,
        classes: &BTreeMap<&str, &str>,
        checked: &BTreeMap<&str, Self>,
    ) -> Option<Self> {
        c.keyword("fnc")?;
        let name = c.id()?;
        if name == "main" || classes.contains_key(name) || checked.contains_key(name) {
            return None;
        }
        let mut generic = None;
        let mut regions = Vec::new();
        if c.eat(Tok::Lt).is_some() {
            loop {
                if matches!(c.peek(), Some("lt" | "lifetime")) {
                    let marker = &c.tokens[c.i];
                    let len = c.peek()?.len() as u32;
                    c.i += 1;
                    let bang = c.tokens.get(c.i)?.pos;
                    c.eat(Tok::Bang)?;
                    let pos = c.tokens.get(c.i)?.pos;
                    let region = c.id()?;
                    if marker.pos.line != bang.line
                        || marker.pos.col + len != bang.col
                        || (pos.line == bang.line && pos.col <= bang.col + 1)
                        || region == "static"
                        || regions.contains(&region)
                        || regions.len() == 2
                    {
                        return None;
                    }
                    regions.push(region);
                } else {
                    let ty = c.id()?;
                    if generic.is_some() || ty == name || classes.contains_key(ty) {
                        return None;
                    }
                    generic = Some(ty);
                }
                if c.eat(Tok::Gt).is_some() {
                    break;
                }
                c.eat(Tok::Comma)?;
            }
        }
        c.eat(Tok::LParen)?;
        let flag = if c.keyword("bool").is_some() {
            let id = c.id()?;
            c.eat(Tok::Comma)?;
            Some(id)
        } else {
            None
        };
        let mut params = Vec::new();
        let mut inputs = Vec::new();
        let mut pointee = None;
        loop {
            let (ty, region) = if regions.is_empty() && c.peek() != Some("Borrow") {
                // An ordinary class formal is a shared loan in this profile.
                let ty = c.id()?;
                if !classes.contains_key(ty) {
                    return None;
                }
                (ty, 0)
            } else {
                c.borrow(&regions, false)?
            };
            if pointee.is_some_and(|p| p != ty) || params.len() == 2 {
                return None;
            }
            pointee = Some(ty);
            let param = c.id()?;
            if params.contains(&param) || flag == Some(param) || param == name || generic == Some(param)
                || checked.contains_key(param) {
                return None;
            }
            params.push(param);
            inputs.push(region);
            if c.eat(Tok::RParen).is_some() {
                break;
            }
            c.eat(Tok::Comma)?;
        }
        if regions.is_empty() && params.len() != 1 {
            return None;
        }
        c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
        let (ty, result) = c.borrow(&regions, true)?;
        let input_ty = pointee?;
        if ty != input_ty && ty != "int" {
            return None;
        }
        let concrete = match generic {
            Some(t) if t == input_ty && ty == input_ty => None,
            None if classes.contains_key(input_ty) => Some(input_ty),
            _ => return None,
        };
        c.eat(Tok::LBrace)?;
        let mut field = None;
        let origins = if let Some(flag) = flag {
            if ty == "int" || params.len() != 2 || flag == name || Some(flag) == generic {
                return None;
            }
            c.keyword("if")?;
            c.keyword(flag)?;
            let block = c.keyword("do").is_some();
            if !block { c.eat(Tok::LBrace)?; }
            c.ret()?;
            c.keyword(params[0])?;
            c.eat(Tok::Semi)?;
            if block { c.keyword("fi")?; } else { c.eat(Tok::RBrace)?; }
            c.ret()?;
            c.keyword(params[1])?;
            vec![0, 1]
        } else {
            c.ret()?;
            let head = c.id()?;
            let origin = if c.eat(Tok::LParen).is_some() {
                // A callee proof establishes which actual argument the returned
                // loan came from. Substitute that argument, then prove the
                // caller's own lifetime relationship independently. Only look
                // backwards, so a recursive cycle cannot justify itself.
                let callee = checked.get(head)?;
                if callee.concrete.is_some() && callee.concrete != concrete
                    || callee.origins.len() != 1
                    || callee.field.is_some() != (ty == "int")
                    || generic == Some(head)
                {
                    return None;
                }
                let mut selected = None;
                for i in 0..callee.inputs.len() {
                    if i > 0 { c.eat(Tok::Comma)?; }
                    let arg = c.id()?;
                    if !params.contains(&arg) { return None; }
                    if i == callee.origins[0] { selected = Some(arg); }
                }
                c.eat(Tok::RParen)?;
                field = callee.field;
                selected?
            } else { head };
            if ty == "int" && field.is_none() {
                c.eat(Tok::Dot)?;
                let member = c.id()?;
                if classes.get(input_ty).copied() != Some(member) {
                    return None;
                }
                field = Some(member);
            }
            vec![params.iter().position(|x| *x == origin)?]
        };
        c.eat(Tok::Semi)?;
        c.eat(Tok::RBrace)?;
        Some(Self {
            name,
            concrete,
            inputs,
            regions: regions.len().max(1),
            result,
            origins,
            field,
        })
    }

    fn call(&self, c: &mut Cursor<'a>, owners: &BTreeMap<&str, &str>) -> Option<Token> {
        c.keyword(self.name)?;
        c.eat(Tok::LParen)?;
        let selected = if self.origins.len() == 2 {
            let branch = match c.peek()? {
                "true" => 0,
                "false" => 1,
                _ => return None,
            };
            c.i += 1;
            c.eat(Tok::Comma)?;
            branch
        } else {
            self.origins[0]
        };
        let mut ty = self.concrete;
        let mut root = None;
        for slot in 0..self.inputs.len() {
            if slot > 0 {
                c.eat(Tok::Comma)?;
            }
            let arg = c.i;
            let class = *owners.get(c.id()?)?;
            if ty.is_some_and(|t| t != class) {
                return None;
            }
            ty = Some(class);
            if slot == selected {
                root = Some(c.tokens[arg].clone());
            }
        }
        c.eat(Tok::RParen)?;
        root
    }

    fn prove(&self) -> Option<()> {
        // All owners remain live in this straight-line scope. Check every
        // possible origin before specializing a literal selector. The normal
        // checker then tracks the selected loan through its last field read.
        let sig = SharedReturnSignature {
            binders: self.regions,
            input_binders: &self.inputs,
            result_binder: self.result,
            result_origins: &self.origins,
            outlives: &[],
        };
        let args = [InputLoanRegion { required: 1, allowed: 1 }; 2];
        let proof = instantiate_shared_return(1, &sig, &args[..self.inputs.len()], 1).ok()?;
        (proof.original_parameter_slots != 0).then_some(())
    }
}

fn loan(out: &mut Vec<Token>, pos: Pos, owner: Token) {
    out.push(Token {
        tok: Tok::Ident("borrow".into()),
        pos,
    });
    out.push(Token {
        tok: Tok::Bang,
        pos: Pos {
            line: pos.line,
            col: pos.col + 6,
        },
    });
    out.push(owner);
    out.push(Token { tok: Tok::Semi, pos });
}

pub(super) fn lower(tokens: &[Token]) -> Option<Vec<Token>> {
    if let Some(lowered) = nested::lower(tokens) {
        return Some(lowered);
    }
    let mut c = Cursor { tokens, i: 0 };
    let mut classes = BTreeMap::new();
    let mut actors = BTreeSet::new();
    while c.keyword("define").is_some() {
        if c.keyword("actor").is_some() {
            // Preserve the entire actor for the regular parser and type
            // checker. Only a single braced receive handler is in scope.
            let actor = c.id()?;
            if !actors.insert(actor) || actors.len() > 16 {
                return None;
            }
            c.keyword("as")?;
            c.keyword("receive")?;
            c.i = super::pair(tokens, c.i, Tok::LParen, Tok::RParen)? + 1;
            c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
            c.keyword("void")?;
            c.i = super::pair(tokens, c.i, Tok::LBrace, Tok::RBrace)? + 1;
            c.keyword("end")?;
            continue;
        }
        c.keyword("class")?;
        let name = c.id()?;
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
        if classes.len() == 16 || classes.insert(name, field).is_some() {
            return None;
        }
    }
    let mut out = tokens[..c.i].to_vec();
    let mut checked = BTreeMap::new();
    let plan = loop {
        if checked.len() == 16 { return None; }
        let next = Plan::parse(&mut c, &classes, &checked)?;
        // Check every body, including unused helpers, before removing it.
        next.prove()?;
        if actors.contains(next.name) { return None; }
        if c.peek() != Some("fnc") { break next; }
        checked.insert(next.name, next);
    };
    let main = c.i;
    c.keyword("pub")?;
    if matches!(c.peek(), Some("susp" | "suspends")) {
        c.i += 1;
    }
    for kw in ["fnc", "main"] {
        c.keyword(kw)?;
    }
    c.eat(Tok::LParen)?;
    c.eat(Tok::RParen)?;
    c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow))?;
    c.keyword("int")?;
    c.eat(Tok::LBrace)?;
    out.extend_from_slice(&tokens[main..c.i]);
    let mut locals = BTreeSet::new();
    let mut owners = BTreeMap::new();
    let mut calls = 0;
    let mut values = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    let mut refs = BTreeSet::new();
    loop {
        let start = c.i;
        // Let the actual effect checker decide if a loan is live across
        // this operation. A scalar ready await is not a pending timer.
        if c.keyword("await").is_some() {
            if c.keyword("sleeper").is_some() {
                c.eat(Tok::LParen)?;
                if !matches!(tokens.get(c.i)?.tok, Tok::Duration(_)) {
                    return None;
                }
                c.i += 1;
                c.eat(Tok::RParen)?;
            } else if matches!(tokens.get(c.i)?.tok, Tok::Int(Some(_))) {
                c.i += 1;
            } else {
                return None;
            }
            c.eat(Tok::Semi)?;
            out.extend_from_slice(&tokens[start..c.i]);
            continue;
        }
        if c.peek().is_some_and(|id| refs.contains(id)) {
            c.id()?;
            c.eat(Tok::Dot)?;
            c.keyword("send")?;
            c.eat(Tok::LParen)?;
            let arg = c.id()?;
            if !aliases.contains(arg) || plan.field.is_some() {
                return None;
            }
            c.eat(Tok::RParen)?;
            c.eat(Tok::Semi)?;
            out.extend_from_slice(&tokens[start..c.i]);
            continue;
        }
        // Keep writes and drops as actual guest statements. For single
        // inputs the checker has the complete loan and can use last-use NLL.
        // Do not discard an unselected argument's ownership obligations.
        if calls > 0 && plan.inputs.len() == 1 && c.keyword("drop").is_some() {
            c.eat(Tok::Bang)?;
            let owner = c.id()?;
            owners.remove(owner)?;
            c.eat(Tok::Semi)?;
            out.extend_from_slice(&tokens[start..c.i]);
            continue;
        }
        let set = c.keyword("set").is_some();
        if (calls == 0 || plan.inputs.len() == 1) && c.peek().is_some_and(|id| owners.contains_key(id)) {
            let owner = c.id()?;
            c.eat(Tok::Dot)?;
            c.keyword(classes.get(owners.get(owner)?)?)?;
            c.eat(if set { Tok::LeftArrow } else { Tok::Assign })?;
            if !matches!(tokens.get(c.i)?.tok, Tok::Int(Some(_))) {
                return None;
            }
            c.i += 1;
            c.eat(Tok::Semi)?;
            out.extend_from_slice(&tokens[start..c.i]);
            continue;
        }
        if set { return None; }
        if !matches!(c.peek(), Some("val" | "let" | "const")) {
            break;
        }
        let rebind = c.peek() == Some("let");
        c.i += 1;
        let explicit_mut = c.keyword("mut").is_some();
        let annotated = if c.peek().is_some_and(|id| classes.contains_key(id)) {
            Some(c.id()?)
        } else {
            None
        };
        let local = c.id()?;
        if local == plan.name || checked.contains_key(local) || classes.contains_key(local) || !locals.insert(local) || locals.len() > 64 {
            return None;
        }
        c.eat(Tok::Assign)?;
        if c.keyword("new").is_some() {
            let ty = c.id()?;
            if !classes.contains_key(ty) || annotated.is_some_and(|t| t != ty) {
                return None;
            }
            c.eat(Tok::LParen)?;
            c.eat(Tok::RParen)?;
            c.eat(Tok::Semi)?;
            owners.insert(local, ty);
            // Preserve original binding and mutability tokens. Only the
            // normal checker can grant write or rebind permission.
            out.extend_from_slice(&tokens[start..c.i]);
        } else {
            if rebind || explicit_mut || annotated.is_some() {
                return None;
            }
            // Preserve the explicit transfer in the original statement. The
            // checker rejects an active loan or any later use of the old root.
            if calls > 0 && plan.inputs.len() == 1 && c.keyword("take").is_some() {
                c.eat(Tok::Bang)?;
                let source = c.id()?;
                let ty = owners.remove(source)?;
                c.eat(Tok::Semi)?;
                owners.insert(local, ty);
                out.extend_from_slice(&tokens[start..c.i]);
                continue;
            }
            if c.keyword("spawn").is_some() {
                if !actors.contains(c.id()?) {
                    return None;
                }
                c.eat(Tok::LParen)?;
                c.eat(Tok::RParen)?;
                c.eat(Tok::Semi)?;
                refs.insert(local);
                out.extend_from_slice(&tokens[start..c.i]);
                continue;
            }
            if plan.field.is_none() && c.peek().is_some_and(|id| aliases.contains(id)) {
                c.id()?;
                c.eat(Tok::Dot)?;
                c.id()?;
                c.eat(Tok::Semi)?;
                values.insert(local);
                out.extend_from_slice(&tokens[start..c.i]);
                continue;
            }
            aliases.insert(local);
            let pos = tokens.get(c.i)?.pos;
            let owner = plan.call(&mut c, &owners)?;
            c.eat(Tok::Semi)?;
            out.extend_from_slice(&tokens[start..start + 3]);
            loan(&mut out, pos, owner);
            calls += 1;
        }
    }
    // A direct projection acquires a fresh checked loan before the final
    // expression. Only pure reads and scalar arithmetic follow initialization.
    let mut expr = vec![tokens.get(c.i)?.clone()];
    c.ret()?;
    while tokens.get(c.i)?.tok != Tok::Semi {
        let t = &tokens[c.i];
        match &t.tok {
            Tok::Int(Some(_)) | Tok::Plus | Tok::Minus | Tok::Star | Tok::Slash | Tok::LParen | Tok::RParen => {
                expr.push(t.clone());
                c.i += 1;
            }
            Tok::Ident(id) => {
                if id == plan.name {
                    if calls >= 64 {
                        return None;
                    }
                    let owner = plan.call(&mut c, &owners)?;
                    let temp = format!("__atto_shared_result_{calls}");
                    if tokens.iter().any(|x| word(x) == Some(temp.as_str())) {
                        return None;
                    }
                    let pos = t.pos;
                    let alias = Token {
                        tok: Tok::Ident(temp),
                        pos,
                    };
                    out.push(Token {
                        tok: Tok::Ident("val".into()),
                        pos,
                    });
                    out.push(alias.clone());
                    out.push(Token { tok: Tok::Assign, pos });
                    loan(&mut out, pos, owner);
                    expr.push(alias);
                    calls += 1;
                } else {
                    if !locals.contains(id.as_str()) {
                        return None;
                    }
                    expr.push(t.clone());
                    c.i += 1;
                    if values.contains(id.as_str()) {
                        continue;
                    }
                }
                // Keep a real shared loan on the containing owner. Re-read
                // its proven scalar field at each use, never snapshot the
                // borrowed result or grant it write authority.
                if let Some(field) = plan.field {
                    if id == plan.name || aliases.contains(id.as_str()) {
                        expr.push(Token { tok: Tok::Dot, pos: t.pos });
                        expr.push(Token {
                            tok: Tok::Ident(field.into()),
                            pos: t.pos,
                        });
                        continue;
                    }
                }
                let dot = c.i;
                c.eat(Tok::Dot)?;
                c.id()?;
                expr.extend_from_slice(&tokens[dot..c.i]);
            }
            _ => return None,
        }
    }
    if calls == 0 && (!classes.is_empty() || plan.inputs.len() != 1) {
        return None;
    }
    let tail = c.i;
    c.eat(Tok::Semi)?;
    c.eat(Tok::RBrace)?;
    c.eat(Tok::Eof)?;
    if c.i != tokens.len() {
        return None;
    }
    out.extend(expr);
    out.extend_from_slice(&tokens[tail..]);
    (out.len() <= MAX_TOKENS).then_some(out)
}

/// Before falling back to the non-generic parser, check elided returns
/// across the unit. An unsupported helper must not mask a dangling return
/// in its caller. Only inspect simple class and scalar parameters here.
pub(super) fn invalid_elision(tokens: &[Token]) -> Option<Pos> {
    let classes: BTreeSet<_> = tokens.windows(3).filter_map(|w| {
        (word(&w[0]) == Some("define") && word(&w[1]) == Some("class"))
            .then(|| word(&w[2])).flatten()
    }).collect();
    for (start, t) in tokens.iter().enumerate() {
        if word(t) != Some("fnc") { continue; }
        let mut c = Cursor { tokens, i: start + 1 };
        if c.id().is_none() || c.eat(Tok::LParen).is_none() { continue; }
        let mut count = 0;
        let mut simple = true;
        if c.eat(Tok::RParen).is_none() {
            loop {
                if c.peek().is_some_and(|ty| classes.contains(ty)) {
                    count += 1;
                } else if scalar(tokens.get(c.i)?).is_none() {
                    simple = false;
                    break;
                }
                c.i += 1;
                if c.id().is_none() { simple = false; break; }
                if c.eat(Tok::RParen).is_some() { break; }
                if c.eat(Tok::Comma).is_none() { simple = false; break; }
            }
        }
        if !simple || count == 1 || c.eat(Tok::Colon).or_else(|| c.eat(Tok::Arrow)).is_none() { continue; }
        let pos = tokens.get(c.i)?.pos;
        if c.keyword("Borrow").is_some() && c.eat(Tok::Lt).is_some()
            && c.id().is_some_and(|ty| classes.contains(ty))
            && c.eat(Tok::Gt).is_some() && c.eat(Tok::LBrace).is_some() {
            return Some(pos);
        }
    }
    None
}
