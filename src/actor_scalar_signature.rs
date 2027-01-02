//! Restricted, lexer-backed scalar actor contract header witness.
//! Does not certify bodies, package membership, effect/ownership transfer,
//! linked actor definitions or executable admission. Not wired to codegen.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};
use crate::parser::{is_reserved, MAX_PARAMS};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission { MetadataOnly, SignatureMismatch }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scalar { Int, Bool, Void }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Param { ty: Scalar, mutable: bool }
#[derive(Debug, PartialEq, Eq)]
struct Signature { name: String, params: Vec<Param>, result: Scalar }

type R<T> = Result<T, Diagnostic>;
const MAX_SOURCE: usize = 65_536;
fn deny(pos: Pos, message: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_ACTOR_SCALAR_HEADER", message)
}
struct Cursor { tokens: Vec<Token>, at: usize }
impl Cursor {
    fn new(source: &str) -> R<Self> {
        if source.is_empty() || source.len() > MAX_SOURCE {
            return Err(deny(Pos::default(), "header source byte budget"));
        }
        Ok(Self { tokens: lex(source)?, at: 0 })
    }
    fn token(&self) -> &Tok { &self.tokens[self.at].tok }
    fn error(&self, message: &str) -> Diagnostic { deny(self.tokens[self.at].pos, message) }
    fn take(&mut self, t: &Tok) -> bool {
        if self.token() == t && *t != Tok::Eof { self.at += 1; true } else { false }
    }
    fn expect(&mut self, t: &Tok) -> R<()> {
        if self.take(t) { Ok(()) } else { Err(self.error("unexpected header token")) }
    }
    fn take_word(&mut self, w: &str) -> bool {
        if matches!(self.token(), Tok::Ident(s) if s == w) { self.at += 1; true } else { false }
    }
    fn word(&mut self, w: &str) -> R<()> {
        if self.take_word(w) { Ok(()) } else { Err(self.error("unexpected header keyword")) }
    }
    fn ident(&mut self) -> R<String> {
        if let Tok::Ident(s) = self.token() {
            if !is_reserved(s) && !matches!(s.as_str(), "declare" | "pub" | "mtd" | "use" | "mut" | "contract" | "namespace" | "self")
                && s.is_ascii() && s.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
                let out = s.clone();
                self.at += 1;
                return Ok(out);
            }
        }
        Err(self.error("expected non-reserved ASCII identity"))
    }
    fn namespace(&mut self) -> R<String> {
        self.take_word("use");
        self.word("namespace")?;
        let name = self.ident()?;
        self.expect(&Tok::Semi)?;
        Ok(name)
    }
    fn finish(&self) -> R<()> {
        if *self.token() == Tok::Eof { Ok(()) } else { Err(self.error("trailing declarations")) }
    }
    fn scalar(&mut self, result: bool) -> R<Scalar> {
        if self.take_word("int") { Ok(Scalar::Int) }
        else if self.take_word("bool") { Ok(Scalar::Bool) }
        else if result && self.take_word("void") { Ok(Scalar::Void) }
        else { Err(self.error("unsupported scalar type or ownership")) }
    }
    fn signature(&mut self) -> R<Signature> {
        let name = self.ident()?;
        if matches!(name.as_str(), "init" | "receive" | "send" | "end" | "end_with_cleanup" |
            "tear_down" | "handle_state" | "on_panic" | "on_throw" | "on_throws" |
            "on_raise" | "on_recover" | "on_start" | "on_stop" | "on_restart") {
            return Err(self.error("reserved actor method"));
        }
        self.expect(&Tok::LParen)?;
        let mut params = Vec::new();
        let mut names = BTreeSet::new();
        if !self.take(&Tok::RParen) {
            loop {
                if params.len() >= MAX_PARAMS { return Err(self.error("parameter budget")); }
                let ty = self.scalar(false)?;
                let mutable = self.take_word("mut");
                if !names.insert(self.ident()?) { return Err(self.error("duplicate parameter")); }
                params.push(Param { ty, mutable });
                if self.take(&Tok::RParen) { break; }
                self.expect(&Tok::Comma)?;
            }
        }
        self.expect(&Tok::Colon)?;
        let result = self.scalar(true)?;
        Ok(Signature { name, params, result })
    }
    fn opaque_body(&mut self) -> R<()> {
        self.expect(&Tok::LBrace)?;
        let mut depth = 1u32;
        while depth != 0 {
            match self.token() {
                Tok::Eof => return Err(self.error("unclosed body")),
                Tok::LBrace => {
                    depth += 1;
                    if depth > 128 { return Err(self.error("body depth budget")); }
                }
                Tok::RBrace => depth -= 1,
                _ => {}
            }
            self.at += 1;
        }
        Ok(())
    }
}

/// Exactly one public actor declaration, one public actor-only scalar contract
/// and one public receiver method, in three separately lexed source units.
/// Header parse/identity failures are errors, never successful mismatches.
pub fn verify(actor: &str, contract: &str, method: &str) -> R<Admission> {
    let mut a = Cursor::new(actor)?;
    let ns = a.namespace()?;
    a.word("declare")?; a.word("pub")?; a.word("actor")?;
    let owner = a.ident()?;
    a.word("implements")?;
    let api = a.ident()?;
    a.expect(&Tok::Semi)?; a.finish()?;

    let mut c = Cursor::new(contract)?;
    if c.namespace()? != ns { return Err(c.error("contract namespace mismatch")); }
    c.word("define")?; c.word("pub")?; c.word("contract")?;
    if c.ident()? != api { return Err(c.error("contract identity mismatch")); }
    c.word("for")?; c.word("actor")?; c.word("as")?; c.word("mtd")?;
    let required = c.signature()?;
    c.expect(&Tok::Semi)?; c.word("end")?; c.finish()?;

    let mut m = Cursor::new(method)?;
    if m.namespace()? != ns { return Err(m.error("method namespace mismatch")); }
    m.word("pub")?; m.word("mtd")?; m.expect(&Tok::LParen)?;
    if m.ident()? != owner { return Err(m.error("actor identity mismatch")); }
    m.word("self")?; m.expect(&Tok::RParen)?;
    let actual = m.signature()?;
    m.opaque_body()?; m.finish()?;
    Ok(if required == actual { Admission::MetadataOnly } else { Admission::SignatureMismatch })
}
