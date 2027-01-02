//! Elaborate initialized scalar actors into typed functions. Caller
//! expressions stay in token order and go through the normal type checker.
//! Only the generated spawn helpers and startup dispatcher need a new ABI.
use crate::{
    diag::Diagnostic,
    lexer::{lex, Tok, Token},
};
use Tok::*;
const PREFIX: &str = "attoInternalInit";
pub(crate) const LIMIT: usize = 256;
const INTERNAL: &str = "#attoInternalInit";
pub fn internal(name: &str) -> bool {
    name.starts_with(INTERNAL)
}
pub fn site_name(name: &str) -> bool {
    name.starts_with("#attoInternalInitSite")
}
pub struct Plan {
    pub slots: usize,
    pub schemas: Vec<(String, Vec<String>)>,
    pub sites: Vec<(usize, Vec<usize>)>,
}
impl Plan {
    pub fn start(&self, kind: usize) -> String {
        format!("{INTERNAL}Start{kind}")
    }
    pub fn site(&self, name: &str) -> Option<&(usize, Vec<usize>)> {
        let i = name.strip_prefix(INTERNAL)?.strip_prefix("Site")?.parse::<usize>().ok()?;
        self.sites.get(i)
    }
}
type R<T> = Result<T, Diagnostic>;
struct Cursor<'a> {
    t: &'a [Token],
    i: usize,
}
impl Cursor<'_> {
    fn err(&self, code: &'static str) -> Diagnostic {
        Diagnostic::new(
            self.t[self.i.min(self.t.len() - 1)].pos,
            code,
            "invalid or unsupported integer actor startup",
        )
    }
    fn at(&self, t: &Tok) -> bool {
        self.t.get(self.i).is_some_and(|x| x.tok == *t)
    }
    fn eat(&mut self, t: Tok) -> bool {
        if self.at(&t) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, t: Tok) -> R<()> {
        if self.eat(t) {
            Ok(())
        } else {
            Err(self.err("E_INIT_SCHEMA"))
        }
    }
    fn word(&mut self, w: &str) -> R<()> {
        self.need(id(w))
    }
    fn name(&mut self) -> R<String> {
        if let Some(Token { tok: Ident(w), .. }) = self.t.get(self.i) {
            if !matches!(
                w.as_str(),
                "self"
                    | "int"
                    | "actor"
                    | "true"
                    | "false"
                    | "let"
                    | "val"
                    | "const"
                    | "return"
                    | "spawn"
                    | "end"
                    | "mail"
                    | "fnc"
                    | "void"
                    | "define"
                    | "as"
                    | "if"
                    | "do"
                    | "fi"
            ) {
                self.i += 1;
                return Ok(w.clone());
            }
        }
        Err(self.err("E_INIT_SCHEMA"))
    }
}
fn id(w: &str) -> Tok {
    Ident(w.to_owned())
}
fn generated(text: &str) -> R<Vec<Token>> {
    let mut t = lex(text)?;
    t.pop();
    // The lexer cannot produce a source identifier containing '#'.
    for tok in &mut t {
        if let Ident(w) = &mut tok.tok {
            if w.starts_with(PREFIX) {
                w.insert(0, '#');
            }
        }
    }
    Ok(t)
}
pub fn lower(input: &mut Vec<Token>) -> R<Option<Plan>> {
    let tokens = &*input;
    if tokens.len() < 6
        || tokens[0].tok != id("define")
        || tokens[1].tok != id("actor")
        || tokens[3].tok != id("as")
        || tokens[4].tok != id("init")
        || tokens[5].tok != LBrace
    {
        return Ok(None);
    }
    let mut c = Cursor { t: tokens, i: 2 };
    if tokens.iter().any(|t| matches!(&t.tok,Ident(w) if w.starts_with(PREFIX))) {
        return Err(c.err("E_INIT_RESERVED"));
    }
    let mut out = Vec::new();
    let mut helpers = Vec::new();
    let mut plan = Plan {
        slots: 0,
        schemas: vec![],
        sites: vec![],
    };
    c.i = 0;
    while c.at(&id("define")) && tokens.get(c.i + 1).is_some_and(|t| t.tok == id("actor")) {
        let from = c.i;
        c.i += 2;
        let actor = c.name()?;
        c.word("as")?;
        out.extend_from_slice(&tokens[from..c.i]);
        c.word("init")?;
        c.need(LBrace)?;
        let kind = plan.schemas.len();
        if kind >= 256 || plan.schemas.iter().any(|(n, _)| n == &actor) {
            return Err(c.err("E_INIT_SCHEMA"));
        }

        let mut keys = Vec::new();
        while !c.eat(RBrace) {
            if !c.eat(id("int")) {
                return Err(c.err("E_INIT_TYPE"));
            }
            let key = c.name()?;
            if keys.contains(&key) {
                return Err(c.err("E_INIT_DUPLICATE"));
            }
            // The values travel as parameters. The language allows up to 256 fields.
            if keys.len() == LIMIT {
                return Err(c.err("E_INIT_LIMIT"));
            }
            keys.push(key);
            c.need(Semi)?;
        }
        if keys.is_empty() {
            return Err(c.err("E_INIT_SCHEMA"));
        }
        plan.slots = plan.slots.max(keys.len());
        let field_start = c.i;
        c.word("state")?;
        c.need(LBrace)?;
        c.word("let")?;
        c.word("int")?;
        let field = c.name()?;
        out.extend_from_slice(&tokens[field_start..c.i]);
        out.extend(generated("= 0; }")?);
        c.need(Semi)?;
        c.need(RBrace)?;
        for t in [id("on_start"), LParen, RParen, Colon, id("void"), LBrace] {
            if !c.eat(t) {
                return Err(c.err("E_INIT_TAKE"));
            }
        }
        if !c.eat(id("const")) && !c.eat(id("val")) {
            return Err(c.err("E_INIT_TAKE"));
        }
        let data = c.name()?;
        for t in [Assign, id("self"), Dot, id("take_init"), LParen, RParen, Semi] {
            if !c.eat(t) {
                return Err(c.err("E_INIT_TAKE"));
            }
        }
        // State is only reachable through a critical write, as everywhere else.
        c.word("self")?;
        c.need(Dot)?;
        if c.at(&id(&field)) {
            return Err(c.err("E_SEALED"));
        }
        if c.at(&id("take_init")) {
            return Err(c.err("E_INIT_TAKE"));
        }
        for t in [id("handle_state"), LParen, id("critical"), Minus, id("write"), Pipe] {
            c.need(t)?;
        }
        let state = c.name()?;
        if state == data {
            return Err(c.err("E_INIT_SCHEMA"));
        }
        for t in [Pipe, Arrow, LBrace, id(&state), Dot, id(&field), Assign] {
            c.need(t)?;
        }
        let params = (0..keys.len()).map(|i| format!("int slot{i}")).collect::<Vec<_>>().join(",");
        helpers.extend(generated(&format!("fnc {PREFIX}Start{kind}({params}): int {{ return"))?);
        // Keep arithmetic in the checked frontend. Only schema projections
        // become parameter names, so the helper cannot capture parent locals.
        while !c.eat(Semi) {
            if c.eat(id(&data)) {
                c.need(Dot)?;
                let key = c.name()?;
                let slot = keys.iter().position(|k| k == &key).ok_or_else(|| c.err("E_INIT_UNKNOWN"))?;
                helpers.extend(generated(&format!("slot{slot}"))?);
            } else if matches!(tokens[c.i].tok, Int(_) | Plus | Minus | Star | LParen | RParen) {
                helpers.push(tokens[c.i].clone());
                c.i += 1;
            } else {
                return Err(c.err("E_INIT_TYPE"));
            }
        }
        helpers.extend(generated("; }")?);
        for t in [RBrace, RParen, Semi] {
            c.need(t)?;
        }
        c.word("return")?;
        c.need(Semi)?;
        c.need(RBrace)?;
        if !c.at(&id("receive")) || !tokens.get(c.i + 4).is_some_and(|t| t.tok == id("int")) {
            return Err(c.err("E_INIT_SCHEMA"));
        }
        plan.schemas.push((actor, keys));
        // Keep the complete receive body for the regular checker. Collect all
        // declarations before resolving any nested or forward spawn sites.
        let begin = c.i;
        let mut depth = 0usize;
        while !c.at(&id("end")) || depth > 0 {
            match tokens.get(c.i).map(|t| &t.tok) {
                Some(LBrace) => depth += 1,
                Some(RBrace) if depth > 0 => depth -= 1,
                None | Some(Eof) => return Err(c.err("E_INIT_SCHEMA")),
                _ => {}
            }
            c.i += 1;
        }
        c.i += 1;
        out.extend_from_slice(&tokens[begin..c.i]);
    }
    out.extend_from_slice(&tokens[c.i..]);
    let body = out;
    let tokens = &body;
    let mut c = Cursor { t: tokens, i: 0 };
    let mut out = Vec::new();
    let mut receiving = false;
    let mut main_body = false;
    let mut braces = 0usize;
    while c.i < tokens.len() - 1 {
        if c.at(&id("take_init")) {
            return Err(c.err("E_INIT_TAKE"));
        }
        if braces == 0
            && c.at(&id("pub"))
            && tokens.get(c.i + 1).is_some_and(|t| t.tok == id("fnc"))
            && tokens.get(c.i + 2).is_some_and(|t| t.tok == id("main"))
        {
            main_body = true;
        }
        if braces == 0 && c.at(&id("receive")) {
            receiving = true;
        }
        if c.at(&LBrace) {
            braces += 1;
        }
        if c.at(&RBrace) {
            braces = braces.saturating_sub(1);
            if braces == 0 {
                main_body = false;
                receiving = false;
            }
        }
        // Infer the actor type for the short immutable spawn binding.
        if (main_body || receiving)
            && braces > 0
            && c.at(&id("const"))
            && tokens.get(c.i + 1).is_some_and(|t| t.tok == id("ActorRef"))
            && tokens.get(c.i + 2).is_some_and(|t| matches!(t.tok, Ident(_)))
            && tokens.get(c.i + 3).is_some_and(|t| t.tok == Assign)
            && tokens.get(c.i + 4).is_some_and(|t| t.tok == id("spawn"))
        {
            out.extend(generated("val")?);
            c.i += 2;
            continue;
        }
        if !c.eat(id("spawn")) {
            out.push(tokens[c.i].clone());
            c.i += 1;
            continue;
        }
        if !(main_body || receiving) || braces == 0 {
            return Err(c.err("E_INIT_PROFILE"));
        }
        let actor = c.name()?;
        let kind = plan
            .schemas
            .iter()
            .position(|(n, _)| n == &actor)
            .ok_or_else(|| c.err("E_INIT_UNKNOWN"))?;
        let keys = &plan.schemas[kind].1;
        let params = (0..keys.len()).map(|i| format!("int slot{i}")).collect::<Vec<_>>().join(",");
        c.need(LParen)?;
        c.need(RParen)?;
        if !c.eat(id("with")) {
            return Err(c.err("E_INIT_MISSING"));
        }
        c.need(LBrace)?;
        let under = if c.eat(id("supervisor")) {
            c.need(Assign)?;
            c.word("workers")?;
            c.need(Semi)?;
            " under workers"
        } else {
            ""
        };
        c.word("init")?;
        c.need(LBrace)?;
        let name = format!("{PREFIX}Site{}", plan.sites.len());
        out.extend(generated(&format!("{name}("))?);
        let mut order = vec![];
        while !c.eat(RBrace) {
            let key = c.name()?;
            let slot = keys.iter().position(|k| k == &key).ok_or_else(|| c.err("E_INIT_UNKNOWN"))?;
            if order.contains(&slot) {
                return Err(c.err("E_SPAWN_OPTION_DUPLICATE"));
            }
            if !order.is_empty() {
                out.extend(generated(",")?);
            }
            order.push(slot);
            c.need(Assign)?;
            let begin = c.i;
            let mut depth = 0;
            while !c.at(&Semi) {
                let t = tokens.get(c.i).ok_or_else(|| c.err("E_INIT_TYPE"))?;
                match &t.tok {
                    LParen => depth += 1,
                    RParen if depth > 0 => depth -= 1,
                    RParen | LBrace | RBrace | Eof => return Err(c.err("E_INIT_TYPE")),
                    Comma if depth == 0 => return Err(c.err("E_INIT_TYPE")),
                    Ident(w) if w == "spawn" || w == "take_init" => return Err(c.err("E_INIT_TYPE")),
                    _ => {}
                }
                c.i += 1;
            }
            if c.i == begin || depth != 0 {
                return Err(c.err("E_INIT_TYPE"));
            }
            out.extend_from_slice(&tokens[begin..c.i]);
            c.i += 1;
        }
        if order.len() != keys.len() {
            return Err(c.err("E_INIT_MISSING"));
        }
        c.need(RBrace)?;
        out.extend(generated(")")?);
        helpers.extend(generated(&format!(
            "fnc {name}({params}): ActorRef<{actor}> {{return spawn {actor}(){under};}}"
        ))?);
        plan.sites.push((kind, order));
        if helpers.len() > 32768 {
            return Err(c.err("E_INIT_LIMIT"));
        }
    }
    if plan.sites.is_empty() {
        return Err(c.err("E_INIT_MISSING"));
    }
    out.extend(helpers);
    out.push(tokens.last().unwrap().clone());
    if out.len() > 32768 {
        return Err(c.err("E_INIT_LIMIT"));
    }
    *input = out;
    Ok(Some(plan))
}
