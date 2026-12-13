//! Candidate declaration-only metadata preview; not ordinary program compilation.
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};
use std::collections::{BTreeMap, BTreeSet};

/// This entry point never certifies extraction or produces a guest artifact.
pub fn inspect(source: &str) -> Result<String, Diagnostic> {
    if source.is_empty() || source.len() > 32768 || source.replace("\r\n", "").contains('\r')
        || !source.bytes().all(|b| matches!(b, b'\t' | b'\r' | b'\n' | 32..=126))
    {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_ARCH_METADATA", "unsupported preview source"));
    }
    canonical_tokens(&lex(source)?)
}

pub fn canonical_tokens(tokens: &[Token]) -> Result<String, Diagnostic> {
    if tokens.len() < 2 || tokens.len() > 8192 {
        return Err(Diagnostic::new(Pos { line: 1, col: 1 }, "E_ARCH_METADATA", "token budget"));
    }
    Cursor { tokens, i: 0 }.parse()
}

// All values passed here have already been restricted to simple ASCII identifiers.
fn q(s: &str) -> String { format!("\"{s}\"") }
fn array(xs: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", xs.into_iter().collect::<Vec<_>>().join(","))
}
fn valid_name(s: &str) -> bool {
    let mut b = s.bytes();
    s.len() <= 64 && b.next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        // Conservative metadata-only name profile shared with Java and JS.
        && !matches!(s, "abstract" | "actor" | "arr" | "as" | "async" | "await" | "block" | "break" | "catch" | "cb" | "class" | "conforms" | "const" | "continue" | "contract" | "cpu" | "def" | "default" | "defer" | "define" | "do" | "done" | "elif" | "else" | "elseif" | "end" | "eq" | "export" | "extends" | "false" | "fi" | "finally" | "fnc" | "for" | "from" | "generator" | "gpu" | "guard" | "if" | "ifnot" | "impl" | "implements" | "import" | "interface" | "is" | "isoactor" | "let" | "loop" | "match" | "matches" | "module" | "mut" | "namespace" | "nb" | "neq" | "new" | "nlex" | "null" | "obj" | "of" | "over" | "panic" | "private" | "pub" | "quantum" | "raise" | "readch" | "recover" | "return" | "routine" | "rt" | "select" | "self" | "shared" | "spawn" | "static" | "stop" | "struct" | "super" | "susp" | "suspends" | "switch" | "then" | "throw" | "trait" | "trap" | "true" | "try" | "type" | "typeof" | "types" | "unless" | "unsafe" | "untrusted" | "val" | "void" | "while" | "writech" | "yield")
}
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Edge { from: String, to: String, kind: String }
impl Edge {
    fn json(&self) -> String {
        format!(r#"{{"from":{},"to":{},"kind":{}}}"#, q(&self.from), q(&self.to), q(&self.kind))
    }
}
struct Claim { kind: &'static str, from: String, to: String, via: Option<String> }
impl Claim {
    fn json(&self) -> String {
        let via = self.via.as_ref().map_or_else(String::new, |v| format!(",\"via\":{}", q(v)));
        format!(r#"{{"kind":{},"from":{},"to":{}{via}}}"#, q(self.kind), q(&self.from), q(&self.to))
    }
}
struct Cursor<'a> { tokens: &'a [Token], i: usize }
impl Cursor<'_> {
    fn current(&self) -> Option<&Tok> { self.tokens.get(self.i).map(|t| &t.tok) }
    fn fail(&self, message: &str) -> Diagnostic {
        let pos = self.tokens.get(self.i).or_else(|| self.tokens.last()).map(|t| t.pos).unwrap_or_default();
        Diagnostic::new(pos, "E_ARCH_METADATA", message)
    }
    fn at(&self, tok: &Tok) -> bool { self.current() == Some(tok) }
    fn word(&self, word: &str) -> bool {
        matches!(self.current(), Some(Tok::Ident(s)) if s == word)
    }
    fn eat(&mut self, tok: Tok) -> Result<(), Diagnostic> {
        if !self.at(&tok) { return Err(self.fail("unexpected token")); }
        self.i += 1; Ok(())
    }
    fn eat_word(&mut self, word: &str) -> Result<(), Diagnostic> {
        if !self.word(word) { return Err(self.fail("unexpected declaration word")); }
        self.i += 1; Ok(())
    }
    fn name(&mut self) -> Result<String, Diagnostic> {
        let name = match self.current() {
            Some(Tok::Ident(s)) if valid_name(s) => s.clone(),
            _ => return Err(self.fail("expected simple name")),
        };
        self.i += 1; Ok(name)
    }
    fn architecture(&mut self) -> Result<String, Diagnostic> {
        let mut components = BTreeMap::<String, String>::new();
        let mut edges = BTreeSet::<Edge>::new();
        let mut claims = Vec::<Claim>::new();
        while !self.word("end") {
            if components.len() + edges.len() + claims.len() >= 1024 { return Err(self.fail("item budget")); }
            if self.word("component") {
                self.i += 1;
                let n = self.name()?; self.eat(Tok::Colon)?;
                let typ = self.name()?; self.eat(Tok::Semi)?;
                if components.insert(n, typ).is_some() { return Err(self.fail("duplicate component")); }
            } else if self.word("dependency") {
                self.i += 1;
                let from = self.name()?; self.eat(Tok::Arrow)?;
                let to = self.name()?; self.eat(Tok::Colon)?;
                let kind = self.name()?; self.eat(Tok::Semi)?;
                if !matches!(kind.as_str(), "communication" | "build" | "startup") { return Err(self.fail("unsupported edge kind")); }
                if !edges.insert(Edge { from, to, kind }) { return Err(self.fail("duplicate dependency")); }
            } else if self.word("require") || self.word("forbid") {
                let required = self.word("require"); self.i += 1;
                let from = self.name()?; self.eat_word("reaches")?; let to = self.name()?;
                let via = if self.word("only_through") {
                    if !required { return Err(self.fail("unsupported claim")); }
                    self.i += 1; Some(self.name()?)
                } else { None };
                self.eat(Tok::Semi)?;
                claims.push(Claim { kind: if via.is_some() { "only_through" } else if required { "require_path" } else { "forbid_path" }, from, to, via });
            } else { return Err(self.fail("unsupported architecture item")); }
        }
        for e in &edges {
            if !components.contains_key(&e.from) || !components.contains_key(&e.to) { return Err(self.fail("unresolved dependency endpoint")); }
        }
        for c in &claims {
            if !components.contains_key(&c.from) || !components.contains_key(&c.to) || c.from == c.to ||
                c.via.as_ref().is_some_and(|v| !components.contains_key(v) || v == &c.from || v == &c.to)
            { return Err(self.fail("invalid claim endpoints")); }
        }
        let cs = array(components.iter().map(|(n,t)| format!(r#"{{"name":{},"type":{}}}"#, q(n), q(t))));
        let es = array(edges.iter().map(Edge::json));
        let mut ps: Vec<_> = claims.iter().map(Claim::json).collect(); ps.sort();
        Ok(format!(r#","components":{cs},"edges":{es},"claims":{}"#, array(ps)))
    }
    fn parse(mut self) -> Result<String, Diagnostic> {
        let mut declarations = BTreeMap::<String,String>::new();
        let mut kinds = BTreeMap::<String,String>::new();
        let mut references = Vec::<String>::new();
        while !self.at(&Tok::Eof) {
            if declarations.len() >= 128 { return Err(self.fail("declaration budget")); }
            self.eat_word("define")?;
            let exported = self.word("pub"); if exported { self.i += 1; }
            let mut kind = self.name()?; if kind == "arch" { kind = "architecture".into(); }
            if !matches!(kind.as_str(), "architecture" | "topic" | "deployment") { return Err(self.fail("unsupported declaration")); }
            let name = self.name()?;
            if kinds.insert(name.clone(), kind.clone()).is_some() { return Err(self.fail("duplicate declaration")); }
            self.eat_word("as")?;
            let body = match kind.as_str() {
                "topic" => {
                    self.eat_word("payload")?; self.eat(Tok::Colon)?; let payload = self.name()?; self.eat(Tok::Semi)?;
                    format!(",\"payload\":{}", q(&payload))
                }
                "deployment" => {
                    self.eat_word("architecture")?; self.eat(Tok::Colon)?; let target = self.name()?; self.eat(Tok::Semi)?;
                    let body = format!(",\"architecture\":{}", q(&target)); references.push(target); body
                }
                _ => self.architecture()?,
            };
            self.eat_word("end")?;
            declarations.insert(name.clone(), format!(r#"{{"kind":{},"name":{},"pub":{exported}{body}}}"#, q(&kind), q(&name)));
        }
        self.eat(Tok::Eof)?;
        if self.i != self.tokens.len() || declarations.is_empty() { return Err(self.fail("trailing or missing declaration")); }
        for r in references {
            if kinds.get(&r).map(String::as_str) != Some("architecture") { return Err(self.fail("unresolved architecture")); }
        }
        Ok(format!(r#"{{"version":1,"complete":false,"declarations":{}}}"#, array(declarations.into_values())))
    }
}
