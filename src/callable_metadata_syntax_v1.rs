//! Literal-only metadata fragment parser using the compiler lexer.
//! Does not admit full source or executable lowering.
use crate::callable_metadata_plan_v1::{build, Item, Slot, Type, CAP};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{lex, Tok, Token};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Literal { Int(i64), Bool(bool), String(String) }
impl Literal {
    fn ty(&self) -> Type {
        match self { Self::Int(_) => Type::I64, Self::Bool(_) => Type::Boolean, Self::String(_) => Type::String }
    }
}
struct Field { name: String, ty: Type, default: Option<Literal> }
struct Supplied { name: String, value: Literal }
struct Parser { tokens: Vec<Token>, i: usize }
impl Parser {
    fn new(source: &str) -> Result<Self, Diagnostic> {
        if source.len() > 4096 { return Err(Diagnostic::new(Pos::default(), "E_METADATA_FRAGMENT", "fragment too long")); }
        Ok(Self { tokens: lex(source)?, i: 0 })
    }
    fn bad(&self) -> Diagnostic {
        Diagnostic::new(self.tokens.get(self.i).map(|t| t.pos).unwrap_or_default(), "E_METADATA_FRAGMENT", "invalid or unsupported metadata fragment")
    }
    fn peek(&self) -> Option<&Tok> { self.tokens.get(self.i).map(|t| &t.tok) }
    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == Some(tok) { self.i += 1; true } else { false }
    }
    fn need(&mut self, tok: &Tok) -> Result<(), Diagnostic> {
        if self.eat(tok) { Ok(()) } else { Err(self.bad()) }
    }
    fn name(&mut self) -> Result<String, Diagnostic> {
        if let Some(Tok::Ident(n)) = self.peek() {
            let name = n.clone();
            self.i += 1;
            Ok(name)
        } else { Err(self.bad()) }
    }
    fn literal(&mut self) -> Result<Literal, Diagnostic> {
        let negative = self.eat(&Tok::Minus);
        let result = match self.peek() {
            Some(Tok::Int(Some(n))) if negative && *n == (1u64 << 63) => Literal::Int(i64::MIN),
            Some(Tok::Int(Some(n))) if *n <= i64::MAX as u64 => Literal::Int(if negative { -(*n as i64) } else { *n as i64 }),
            Some(Tok::Ident(s)) if !negative && s == "true" => Literal::Bool(true),
            Some(Tok::Ident(s)) if !negative && s == "false" => Literal::Bool(false),
            Some(Tok::Str(s)) if !negative => Literal::String(s.clone()),
            _ => return Err(self.bad()),
        };
        self.i += 1;
        Ok(result)
    }
    fn schema(mut self) -> Result<Vec<Field>, Diagnostic> {
        self.need(&Tok::At)?;
        if self.name()? != "bind" { return Err(self.bad()); }
        self.need(&Tok::LParen)?;
        let mut fields = Vec::new();
        loop {
            if fields.len() == CAP { return Err(self.bad()); }
            let ty = match self.name()?.as_str() {
                "int" => Type::I64, "bool" => Type::Boolean, "string" => Type::String,
                _ => return Err(self.bad()),
            };
            let name = self.name()?;
            let default = if self.eat(&Tok::Question) {
                self.need(&Tok::Assign)?;
                let v = self.literal()?;
                if v.ty() != ty { return Err(self.bad()); }
                Some(v)
            } else { None };
            fields.push(Field { name, ty, default });
            if !self.eat(&Tok::Comma) { break; }
        }
        self.need(&Tok::RParen)?;
        self.need(&Tok::Eof)?;
        Ok(fields)
    }
    fn binding(mut self) -> Result<Vec<Supplied>, Diagnostic> {
        self.need(&Tok::ColonColon)?;
        if self.peek() != Some(&Tok::LParen) && self.name()? != "bind" { return Err(self.bad()); }
        self.need(&Tok::LParen)?;
        let mut items = Vec::new();
        if !self.eat(&Tok::RParen) {
            loop {
                if items.len() == CAP { return Err(self.bad()); }
                let name = self.name()?;
                self.need(&Tok::Assign)?;
                items.push(Supplied { name, value: self.literal()? });
                if !self.eat(&Tok::Comma) { break; }
            }
            self.need(&Tok::RParen)?;
        }
        self.need(&Tok::Eof)?;
        Ok(items)
    }
}

/// Returns a separate typed context in declaration order. Not a callable or
/// a checked declaration witness. Rust lexer trivia is deliberately retained.
pub fn prepare(schema_text: &str, binding_text: &str, ordinary: &[&str]) -> Result<Vec<Literal>, Diagnostic> {
    let fields = Parser::new(schema_text)?.schema()?;
    let items = Parser::new(binding_text)?.binding()?;
    let schema: Vec<_> = fields.iter().map(|f| Slot { name: &f.name, ty: f.ty, has_default: f.default.is_some() }).collect();
    let supplied: Vec<_> = items.iter().map(|i| Item { name: &i.name, ty: i.value.ty() }).collect();
    let plan = build(&schema, &supplied, ordinary).map_err(|e| Diagnostic::new(Pos::default(), "E_METADATA_FRAGMENT", format!("{e:?}")))?;
    let mut values: Vec<Option<Literal>> = vec![None; fields.len()];
    for (i, &slot) in plan.source_to_slot().iter().enumerate() { values[slot] = Some(items[i].value.clone()); }
    for (i, f) in fields.iter().enumerate() {
        if plan.default_mask() & (1u32 << i) != 0 { values[i] = f.default.clone(); }
    }
    values.into_iter().map(|v| v.ok_or_else(|| Diagnostic::new(Pos::default(), "E_METADATA_FRAGMENT", "unfilled slot"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragments() {
        let schema = "@bind(int count ?= 9, bool active ?= true, string label ?= \"base\")";
        let want = vec![Literal::Int(42), Literal::Bool(false), Literal::String("base".into())];
        for text in ["::(count=42,active=false)", "::bind(active=false,count=42)"] {
            assert_eq!(prepare(schema, text, &["args"]).unwrap(), want);
        }
        for text in ["::(count=1,count=2)", "::(args=1)", "::(self=1)", "::(count=true)", "::(count=9223372036854775808)", "::(count=1+2)", "::(count:1)", "::(count=1,)", "::(count=1)(2)", "::binding(count=1)"] {
            assert!(prepare(schema, text, &["args"]).is_err(), "{text}");
        }
        assert!(prepare("@bind(int args ?= 0)", "::()", &["args"]).is_err());
        assert!(prepare("@bind(int count)", "::()", &["args"]).is_err());
    }
}
