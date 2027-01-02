use super::*;
use crate::check::named_calls::LABEL;

impl Parser {
    pub(super) fn separated(&self, i: usize) -> bool {
        let prev = &self.toks[i - 1];
        let width = match &prev.tok {
            Tok::Ident(s) => s.chars().count(),
            Tok::Str(s) => s.chars().count() + 2,
            Tok::Int(Some(n)) => n.to_string().len(),
            _ => 1,
        };
        self.toks[i].pos.line != prev.pos.line || self.toks[i].pos.col > prev.pos.col + width as u32
    }

    pub(super) fn named_item_at(&self, n: usize) -> bool {
        match (self.peek_at(n), self.peek_at(n + 1)) {
            (Tok::Colon, Tok::Ident(_)) => !self.separated(self.i + n + 1),
            (Tok::Ident(name), Tok::Colon | Tok::Assign) if !is_reserved(name) => {
                !self.pair_separator(n + 1) && (matches!(self.peek_at(n + 1), Tok::Assign) || !self.separated(self.i + n + 1))
            }
            _ => false,
        }
    }

    pub(super) fn named_item(&mut self) -> R<Expr> {
        self.has_named_calls = true;
        let pos = self.pos();
        let pun = self.eat(&Tok::Colon);
        let (name, _) = self.ident("argument label")?;
        let (key, value) = if pun {
            (
                format!(":{name}"),
                Expr {
                    pos,
                    kind: ExprKind::Var(name),
                },
            )
        } else {
            self.advance();
            self.refuse_mut_argument()?;
            (name, self.parse_expr()?)
        };
        Ok(Expr {
            pos,
            kind: ExprKind::Call(format!("{LABEL}{key}"), vec![value]),
        })
    }

    // In this list a trailing :name starts the next argument. Explicit
    // grouping inside a value can still own a type annotation.
    fn without_ascription(&mut self, parse: fn(&mut Self) -> R<Expr>) -> R<Expr> {
        let old = std::mem::replace(&mut self.ascription_colon, false);
        let result = parse(self);
        self.ascription_colon = old;
        result
    }

    pub(super) fn named_line(&mut self, receiver: String, grouped: bool, mixed: bool) -> R<Expr> {
        let pos = self.advance().pos;
        let mut args = Vec::new();
        let indent = (self.pos().line > pos.line).then_some(self.pos().col);
        if mixed {
            args.push(self.without_ascription(Self::parse_expr)?);
        }
        let mut comma = None;
        loop {
            if args.len() >= MAX_PARAMS {
                return Err(Diagnostic::new(self.pos(), "E_SOURCE_LIMIT", "too many call arguments"));
            }
            if !self.named_item_at(0) || (comma != Some(true) && !self.separated(self.i)) {
                return Err(self.expected("a separated named argument"));
            }
            let line = self.pos().line;
            args.push(self.without_ascription(Self::named_item)?);
            if self.toks[self.i - 1].pos.line != line {
                return Err(self.expected("a single-line argument"));
            }
            if (grouped && *self.peek() == Tok::RParen) || (!grouped && *self.peek() == Tok::Semi) {
                break;
            }
            if self.pos().line > line && indent == Some(self.pos().col) && self.named_item_at(0) {
                continue;
            }
            if !grouped && comma != Some(true) && (self.pos().line > line || *self.peek() == Tok::Eof) {
                break;
            }
            if indent.is_some() {
                return Err(self.expected("an aligned argument on the next line"));
            }
            let sep = self.eat(&Tok::Comma);
            if comma.is_some_and(|c| c != sep) {
                return Err(self.expected("consistent argument separators"));
            }
            comma = Some(sep);
        }
        Ok(Expr {
            pos,
            kind: ExprKind::Call(receiver, args),
        })
    }
}
