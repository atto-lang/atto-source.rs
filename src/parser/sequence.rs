use super::*;
impl Parser {
    /// Parse the extra top-level operands of `return a, b, ...;` and
    /// `^ a, b, ...;` after the first complete expression. Reuses the
    /// existing Sequence AST so checker, ownership and Wasm lowering are
    /// identical to explicit `return seq a, b, ...;`.
    ///
    /// No tuple fallback, no silent comma operator and no speculative
    /// backtracking into a different statement-body grammar.
    pub(super) fn parse_return_comma_sequence(&mut self, first: Expr, pos: Pos) -> R<Expr> {
        self.enter()?;
        let result = (|| -> R<Expr> {
            let mut steps = vec![Stmt::Expr(first)];
            loop {
                if steps.len() >= MAX_MEMBERS {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_SOURCE_LIMIT",
                        "too many return-sequence steps",
                    ));
                }
                self.expect(Tok::Comma, "',' between return-sequence values")?;
                if matches!(self.peek(), Tok::Comma | Tok::Semi | Tok::RBrace | Tok::Eof)
                    || matches!(
                        self.word_at(0),
                        Some("end" | "fi" | "done" | "else" | "elif" | "elseif")
                    )
                {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_SYNTAX",
                        "missing expression after comma in return sequence",
                    ));
                }
                let value = self.parse_expr()?;
                if *self.peek() != Tok::Comma {
                    return Ok(Expr {
                        kind: ExprKind::Sequence(steps, Box::new(value)),
                        pos,
                    });
                }
                steps.push(Stmt::Expr(value));
            }
        })();
        self.leave();
        result
    }

    /// A bounded, lexical comma sequence: `(> a, b)`, `begin a, b end`,
    /// or statement-position `seq a, b;`. No tuple or comma operator.
    /// Caller consumes the final delimiter (it is intentionally not swallowed).
    pub(super) fn parse_comma_sequence(&mut self, close: Tok, pos: Pos) -> R<Expr> {
        // Guard before entering the next expression's precedence ladder.
        // The unoptimized wasm32 compiler has a particularly small host stack.
        if self.sequence_depth >= 3 {
            return Err(Diagnostic::new(
                pos,
                "E_NESTING",
                "sequence nesting limit exceeded",
            ));
        }
        self.enter()?;
        self.sequence_depth += 1;
        let parsed = (|| -> R<Expr> {
            if *self.peek() == close {
                return Err(Diagnostic::new(
                    self.pos(),
                    "E_EMPTY_SEQUENCE",
                    "empty comma sequence",
                ));
            }
            let mut steps = Vec::new();
            loop {
                if steps.len() >= MAX_MEMBERS {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_SOURCE_LIMIT",
                        "too many sequence steps",
                    ));
                }
                if matches!(self.word_at(0), Some("let" | "const" | "val")) {
                    let local = self.parse_binding()?;
                    steps.push(local);
                    if !self.eat(&Tok::Comma) {
                        return Err(Diagnostic::new(
                            self.pos(),
                            "E_SYNTAX",
                            "sequence requires a final value expression after bindings",
                        ));
                    }
                } else if self.is_word("set")
                    && matches!(self.peek_at(1), Tok::Ident(_))
                    && matches!(self.peek_at(2), Tok::LeftArrow | Tok::Assign)
                {
                    let at = self.pos();
                    self.advance();
                    steps.push(self.parse_set_arrow(at)?);
                    self.expect(Tok::Comma, "',' after sequence assignment")?;
                } else {
                    let expression = self.parse_expr()?;
                    if let (Tok::Assign, ExprKind::Var(name)) = (self.peek(), &expression.kind) {
                        return Err(assign_needs_arrow(expression.pos, name));
                    }
                    // Assignment is a statement, not a value: it can occur in
                    // a sequence prefix, but never as the terminal value.
                    // Reuse the checked Stmt::Assign path (including for +=).
                    if matches!(self.peek(), Tok::Assign | Tok::PlusAssign) {
                        let assignment_pos = expression.pos;
                        let additive = *self.peek() == Tok::PlusAssign;
                        self.advance();
                        let rhs = self.parse_expr()?;
                        let name = match expression.kind {
                            ExprKind::Var(name) => name,
                            _ => {
                                return Err(Diagnostic::new(
                                    assignment_pos,
                                    "E_ASSIGN_TARGET",
                                    "sequence assignment requires a mutable local",
                                ))
                            }
                        };
                        let value = if additive {
                            Expr {
                                kind: ExprKind::Binary(
                                    BinOp::Add,
                                    Box::new(Expr {
                                        kind: ExprKind::Var(name.clone()),
                                        pos: assignment_pos,
                                    }),
                                    Box::new(rhs),
                                ),
                                pos: assignment_pos,
                            }
                        } else {
                            rhs
                        };
                        self.expect(Tok::Comma, "',' after sequence assignment")?;
                        steps.push(Stmt::Assign {
                            name,
                            value,
                            pos: assignment_pos,
                        });
                    } else {
                        if *self.peek() == close {
                            return Ok(Expr {
                                kind: ExprKind::Sequence(steps, Box::new(expression)),
                                pos,
                            });
                        }
                        self.expect(Tok::Comma, "',' between sequence steps")?;
                        steps.push(Stmt::Expr(expression));
                    }
                }
                if *self.peek() == close {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_SYNTAX",
                        "trailing comma in sequence",
                    ));
                }
                if *self.peek() == Tok::Eof {
                    return Err(Diagnostic::new(self.pos(), "E_EOF", "unclosed sequence"));
                }
            }
        })();
        self.sequence_depth -= 1;
        self.leave();
        parsed
    }
    pub(super) fn unbounded_sequence(&self) -> bool {
        matches!(self.word_at(0), Some("seq" | "seq!"))
            && !matches!(
                self.peek_at(1),
                Tok::ColonColon | Tok::Dot | Tok::Semi | Tok::RParen | Tok::Assign | Tok::Comma
            )
            && (*self.peek_at(1) != Tok::LParen
                || (*self.peek_at(2) == Tok::Gt && self.joined_at(1)))
    }
}
