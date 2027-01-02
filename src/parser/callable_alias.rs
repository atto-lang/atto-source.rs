//! Closed scalar callable declarations. No guest handles or runtime indirection.
use super::*;

impl Parser {
    /// Reuse one interned identity for every spelling of the same signature.
    fn intern_callable(&mut self, params: Vec<Type>, result: Type, pos: Pos) -> R<Type> {
        if params.len() > MAX_PARAMS {
            return Err(Diagnostic::new(
                pos,
                "E_SOURCE_LIMIT",
                "callable signature exceeds maximum parameter count",
            ));
        }
        if params
            .iter()
            .any(|t| !matches!(t, Type::Int | Type::Bool | Type::Float | Type::Str))
            || !matches!(
                result,
                Type::Int | Type::Bool | Type::Float | Type::Str | Type::Void
            )
        {
            return Err(Diagnostic::new(
                pos,
                "E_UNSUPPORTED_TYPE",
                "callable signatures currently admit scalar parameters and scalar/void results",
            ));
        }
        let spelling = format!(
            "fnc({})->{}",
            params
                .iter()
                .map(|t| t.name())
                .collect::<Vec<_>>()
                .join(","),
            result.name()
        );
        let id = match self
            .type_names
            .iter()
            .position(|(name, _)| name == &spelling)
        {
            Some(i) => i as u32,
            None => self.type_name(spelling, pos),
        };
        Ok(Type::Callable(id))
    }

    pub(super) fn parse_callable_delimited(
        &mut self,
        end: Tok,
        pos: Pos,
        allow_slim_arrow: bool,
    ) -> R<Type> {
        let mut params = Vec::new();
        if *self.peek() != end {
            loop {
                if params.len() >= MAX_PARAMS {
                    return Err(Diagnostic::new(
                        self.pos(),
                        "E_SOURCE_LIMIT",
                        "callable signature exceeds maximum parameter count",
                    ));
                }
                let at = self.pos();
                self.reject_signature_operator()?;
                let arg = self.parse_type_until(end == Tok::Pipe)?;
                if !matches!(arg, Type::Callable(_))
                    && !matches!(arg, Type::Int | Type::Bool | Type::Float | Type::Str)
                {
                    return Err(Diagnostic::new(
                        at,
                        "E_UNSUPPORTED_TYPE",
                        "callable parameter must be a non-void scalar type",
                    ));
                }
                params.push(arg);
                if !self.eat(&Tok::Comma) {
                    break;
                }
            }
        }
        self.expect(end.clone(), "closing delimiter after callable parameters")?;
        if end == Tok::RParen
            && !allow_slim_arrow
            && params.len() == 1
            && matches!(params[0], Type::Callable(_))
            && *self.peek() != Tok::FatArrow
        {
            return Ok(params[0]);
        }
        if !allow_slim_arrow && end == Tok::RParen && params.len() > 1 && *self.peek() == Tok::LBrace {
            return Err(Diagnostic::new(pos, "E_UNSUPPORTED_TYPE", "tuple result requires a supported tuple type"));
        }
        if !(self.eat(&Tok::FatArrow) || allow_slim_arrow && self.eat(&Tok::Arrow)) {
            return Err(self.expected("'=>' before callable result type"));
        }
        let result = self.parse_type()?;
        self.intern_callable(params, result, pos)
    }

    pub(super) fn callable_alias_ahead(&self) -> bool {
        self.is_word("type")
            && *self.peek_at(2) == Tok::Assign
            && (matches!(self.peek_at(3), Tok::LParen | Tok::Pipe)
                || self
                    .word_at(3)
                    .is_some_and(|n| n == "fnc" || self.callable_aliases.contains_key(n)))
    }

    pub(super) fn parse_callable_alias(&mut self) -> R<()> {
        self.expect_word("type")?;
        let pos = self.pos();
        if self
            .word_at(0)
            .is_some_and(|n| is_reserved(n) || is_builtin_type_word(n))
        {
            return Err(Diagnostic::new(pos, "E_DUPLICATE", "reserved type alias"));
        }
        let (name, _) = self.ident("a callable type alias")?;
        if self.callable_aliases.len() >= 128 {
            return Err(Diagnostic::new(
                pos,
                "E_SOURCE_LIMIT",
                "callable alias limit",
            ));
        }
        if self.callable_aliases.contains_key(&name)
            || self.pattern_type_aliases.contains_key(&name)
            || self.scalar_denotations.contains_key(&name)
            || self.named_pattern_enums.contains_key(&name)
        {
            return Err(Diagnostic::new(pos, "E_DUPLICATE", "duplicate type alias"));
        }
        self.expect(Tok::Assign, "'='")?;
        let ty = self.parse_type()?;
        if !matches!(ty, Type::Callable(_)) {
            return Err(Diagnostic::new(
                pos,
                "E_UNSUPPORTED_TYPE",
                "expected callable signature",
            ));
        }
        self.expect(Tok::Semi, "';' after type alias")?;
        self.callable_aliases.insert(name, ty);
        Ok(())
    }

    pub(super) fn parse_callable_constant(&mut self) -> R<Func> {
        use crate::check::callable_ir::CallableSignature;
        let start = self.pos();
        let binding = self.parse_binding()?;
        self.expect(Tok::Semi, "';' after callable constant")?;
        let Stmt::Bind {
            kind: BindKind::Const,
            name,
            ty: Some(ty @ Type::Callable(_)),
            init,
            pos,
        } = binding
        else {
            return Err(Diagnostic::new(
                start,
                "E_UNSUPPORTED_TYPE",
                "expected typed callable constant",
            ));
        };
        let expected = CallableSignature::from_source_type(ty, &self.type_names, pos)?;
        let checked = CallableSignature::from_noncapturing(
            &init,
            Some(&expected.params),
            Some(expected.result),
        )?;
        if checked != expected {
            return Err(Diagnostic::new(
                pos,
                "E_TYPE",
                "lambda differs from declaration",
            ));
        }
        let ExprKind::Lambda { params, body, .. } = init.kind else {
            return Err(Diagnostic::new(
                pos,
                "E_TYPE",
                "expected lambda initializer",
            ));
        };
        let body = match body {
            LambdaBody::Expression(e) => vec![Stmt::Return(Some(*e), pos)],
            LambdaBody::Statement(s) => vec![*s],
            LambdaBody::Block(stmts) => stmts,
        };
        let params = params
            .into_iter()
            .zip(checked.params)
            .map(|(name, ty)| Param {
                name,
                ty,
                pos,
                mutable: false,
                omittable: false,
                none_default: None, receives: None,
                omission_default: None,
            })
            .collect();
        Ok(Func {
            name,
            pos,
            params,
            body,
            ret: checked.result,
            is_pure: false,
            is_suspending: false,
            is_generator: false,
            declared_effects: None,
        })
    }
}
