use super::{Diagnostic, Parser, R, Tok, Token};

impl Parser {
    fn receiver_name(&mut self) -> R<String> {
        let (name, pos) = self.ident("receiver identifier")?;
        if matches!(name.as_str(), "self" | "main") {
            return Err(Diagnostic::new(pos, "E_RECEIVER_NAME", "reserved receiver identifier"));
        }
        Ok(name)
    }

    fn receiver_literal(&mut self) -> R<Token> {
        if !matches!(self.peek(), Tok::Int(_)) {
            return Err(self.expected("integer literal"));
        }
        Ok(self.advance())
    }

    // A single, fresh local cannot escape or alias in this grammar. Preserve
    // each operation and its order for the usual scalar checker and Wasm emitter.
    pub(super) fn lower_closed_receiver(&mut self) -> R<()> {
        let writer = if self.word_at(10) == Some("pub") { 11 } else { 10 };
        if self.i != 0 || self.word_at(0) != Some("define") || self.word_at(1) != Some("class")
            || self.word_at(3) != Some("as") || self.word_at(4) != Some("let")
            || self.word_at(5) != Some("int") || self.peek_at(9) != &Tok::Semi
            || self.peek_at(writer + 1) != &Tok::LParen || self.word_at(writer + 2) != Some("mut")
            || self.word_at(writer + 3) != Some("self") || self.peek_at(writer + 4) != &Tok::RParen
            || self.peek_at(writer + 5) != &Tok::LParen
        {
            return Ok(());
        }
        macro_rules! punct {
            ($t:ident) => { self.expect(Tok::$t, stringify!($t))? };
        }
        self.expect_word("define")?;
        self.expect_word("class")?;
        let ty = self.receiver_name()?;
        self.expect_word("as")?;
        self.expect_word("let")?;
        self.expect_word("int")?;
        let field = self.receiver_name()?;
        punct!(Assign);
        let mut expression = vec![self.receiver_literal()?];
        punct!(Semi);
        let visible = self.eat_word("pub");
        let write = self.receiver_name()?;
        punct!(LParen);
        self.expect_word("mut")?;
        self.expect_word("self")?;
        punct!(RParen);
        punct!(LParen);
        self.expect_word("int")?;
        let arg = self.receiver_name()?;
        punct!(RParen);
        punct!(Colon);
        self.expect_word("void")?;
        punct!(LBrace);
        self.expect_word("self")?;
        punct!(Dot);
        self.expect_word(&field)?;
        punct!(Assign);
        self.expect_word("self")?;
        punct!(Dot);
        self.expect_word(&field)?;
        if !matches!(self.peek(), Tok::Plus | Tok::Minus) {
            return Err(self.expected("scalar update"));
        }
        let op = self.advance();
        self.expect_word(&arg)?;
        punct!(Semi);
        self.expect_word("return")?;
        punct!(Semi);
        punct!(RBrace);
        self.expect_word("pub")?;
        let read = self.receiver_name()?;
        if field == write || field == read || write == read {
            return Err(self.expected("distinct receiver members"));
        }
        punct!(LParen);
        punct!(RParen);
        punct!(Colon);
        self.expect_word("int")?;
        punct!(LBrace);
        self.expect_word("return")?;
        self.expect_word("self")?;
        punct!(Dot);
        self.expect_word(&field)?;
        punct!(Semi);
        punct!(RBrace);
        self.expect_word("end")?;
        let start = self.i;
        self.expect_word("pub")?;
        self.expect_word("fnc")?;
        self.expect_word("main")?;
        punct!(LParen);
        punct!(RParen);
        punct!(Colon);
        self.expect_word("int")?;
        punct!(LBrace);
        let mut out = self.toks[start..self.i].to_vec();
        self.expect_word("let")?;
        let mutable = self.eat_word("mut");
        self.expect_word(&ty)?;
        let local = self.receiver_name()?;
        punct!(Assign);
        self.expect_word("new")?;
        self.expect_word(&ty)?;
        punct!(LParen);
        punct!(RParen);
        punct!(Semi);
        while self.eat_word(&local) {
            punct!(Dot);
            self.expect_word(&write)?;
            let pos = self.toks[self.i].pos;
            punct!(LParen);
            if !visible {
                return Err(Diagnostic::new(pos, "E_RECEIVER_PRIVATE", "inaccessible writer"));
            }
            if !mutable {
                return Err(Diagnostic::new(pos, "E_RECEIVER_MUT", "immutable binding"));
            }
            if self.peek() == &Tok::RParen || self.peek_at(1) == &Tok::Comma {
                return Err(Diagnostic::new(pos, "E_RECEIVER_ARITY", "expected one argument"));
            }
            expression.push(op.clone());
            expression.push(self.receiver_literal()?);
            punct!(RParen);
            punct!(Semi);
            if expression.len() > 33 {
                return Err(self.expected("at most 16 receiver updates"));
            }
        }
        self.expect_word("return")?;
        out.push(self.toks[self.i - 1].clone());
        out.extend(expression);
        self.expect_word(&local)?;
        punct!(Dot);
        self.expect_word(&read)?;
        punct!(LParen);
        punct!(RParen);
        out.extend_from_slice(&self.toks[self.i..]);
        punct!(Semi);
        punct!(RBrace);
        punct!(Eof);
        self.toks = out;
        self.i = 0;
        Ok(())
    }
}
