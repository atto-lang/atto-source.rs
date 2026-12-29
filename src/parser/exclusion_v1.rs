//! Opt-in declaration entry. The caller supplies the resolved collection schema.
//! Each field occupies one logical slot. The range occupies two ABI words.
use super::{Diagnostic, Parser, Pos, Tok, R};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Int,
    HalfOpenIntRange,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Exclusion {
    name: String,
    collection: String,
    key: usize,
    range: usize,
}

impl Exclusion {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn collection(&self) -> &str {
        &self.collection
    }
    /// Logical schema offsets in the guest's canonical (key, range) order.
    pub fn projection(&self) -> (usize, usize) {
        (self.key, self.range)
    }
}

/// Exactly one two-term exclusion. No catch-all expression or mutation fallback.
pub fn resolve(source: &str, collection: &str, fields: &[(&str, FieldKind)]) -> R<Exclusion> {
    if source.len() > crate::SOURCE_CAP {
        return Err(Diagnostic::new(
            Pos { line: 1, col: 1 },
            "E_SOURCE_LIMIT",
            "invariant source too large",
        ));
    }
    let mut p = Parser::new(crate::lexer::lex(source)?);
    p.expect_word("invariant")?;
    let (name, _) = p.ident("invariant name")?;
    p.expect_word("over")?;
    let (scope, pos) = p.ident("collection name")?;
    if scope != collection {
        return Err(Diagnostic::new(pos, "E_INVARIANT_SCOPE", "unknown collection"));
    }
    p.expect(Tok::LBrace, "'{'")?;
    p.expect_word("exclude")?;
    p.expect(Tok::LParen, "'('")?;
    let mut key = None;
    let mut range = None;
    for term in 0..2 {
        if term == 1 {
            p.expect(Tok::Comma, "','")?;
        }
        let (field, pos) = p.ident("field name")?;
        let mut matches = fields.iter().enumerate().filter(|(_, (n, _))| *n == field);
        let Some((slot, (_, kind))) = matches.next() else {
            return Err(Diagnostic::new(pos, "E_INVARIANT_FIELD", "unknown field"));
        };
        if matches.next().is_some() {
            return Err(Diagnostic::new(pos, "E_INVARIANT_FIELD", "ambiguous field"));
        }
        p.expect_word("with")?;
        let op = p.pos();
        let target = if *kind == FieldKind::Int && p.eat_word("equality") {
            &mut key
        } else if *kind == FieldKind::HalfOpenIntRange && p.eat_word("overlap") {
            &mut range
        } else {
            return Err(Diagnostic::new(
                op,
                "E_INVARIANT_RELATION",
                "expected integer equality or half-open range overlap",
            ));
        };
        if target.replace(slot).is_some() {
            return Err(Diagnostic::new(pos, "E_INVARIANT_DUPLICATE", "repeated exclusion relation"));
        }
    }
    p.expect(Tok::RParen, "')'")?;
    p.expect(Tok::Semi, "';'")?;
    p.expect(Tok::RBrace, "'}'")?;
    p.expect(Tok::Eof, "end of invariant")?;
    match (key, range) {
        (Some(key), Some(range)) => Ok(Exclusion {
            name,
            collection: scope,
            key,
            range,
        }),
        _ => Err(Diagnostic::new(pos, "E_INVARIANT_RELATION", "incomplete exclusion")),
    }
}
