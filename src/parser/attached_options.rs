//! Option formals in attached scalar values. No heap Option ABI is involved.
//! Select on logical types first, then pass payload, presence and original
//! omission separately. Inactive payloads are inaccessible to source code.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default)]
pub(crate) struct SlotDefaults {
    pub(crate) values: BTreeMap<usize, Expr>,
    options: BTreeMap<usize, Policy>,
}
#[derive(Clone, Debug)]
struct Policy {
    ty: Type,
    on_none: Option<Expr>,
    absent_present: bool,
}

fn boolean(v: bool, pos: Pos) -> Expr {
    Expr {
        kind: ExprKind::Bool(v),
        pos,
    }
}
fn inactive(ty: Type, pos: Pos) -> Expr {
    if ty == Type::Bool {
        boolean(false, pos)
    } else {
        Expr {
            kind: ExprKind::Int(Some(0)),
            pos,
        }
    }
}
fn flag(i: usize, omitted: bool) -> String {
    format!("\0option_{i}_{omitted}")
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    Plain,
    Some,
    None,
}

impl SlotDefaults {
    pub(crate) fn has_options(&self) -> bool {
        !self.options.is_empty()
    }
    pub(crate) fn same_shape(&self, other: &Self) -> bool {
        self.options.keys().eq(other.options.keys())
    }
    pub(crate) fn accepts(&self, i: usize, expected: Type, actual: Type, input: Input) -> bool {
        match (self.options.contains_key(&i), input) {
            (true, Input::None) => true,
            (true, Input::Some) | (false, Input::Plain) => expected == actual,
            _ => false,
        }
    }
    pub(crate) fn physical(&self, params: &[Param], pos: Pos) -> R<Vec<Param>> {
        if params.len() + 2 * self.options.len() > MAX_PARAMS {
            return Err(Diagnostic::new(
                pos,
                "E_SOURCE_LIMIT",
                "expanded Option parameter limit",
            ));
        }
        let mut result = params.to_vec();
        for &i in self.options.keys() {
            for omitted in [false, true] {
                result.push(Param {
                    name: flag(i, omitted),
                    ty: Type::Bool,
                    mutable: false,
                    none_default: None, receives: None, omission_default: None,
                    omittable: false,
                    pos,
                });
            }
        }
        Ok(result)
    }
    // The slot list is in lexical order, with default values appended. Only
    // literal replacements are permitted here. Never re-evaluate an argument.
    pub(crate) fn materialize(
        &self,
        slots: &[usize],
        inputs: &[Input],
        pos: Pos,
        mut replace: impl FnMut(usize, Expr),
    ) -> R<Vec<Expr>> {
        let mut flags = Vec::new();
        for (&slot, policy) in &self.options {
            let at = slots
                .iter()
                .position(|&i| i == slot)
                .ok_or_else(|| Diagnostic::new(pos, "E_TYPE", "missing Option slot"))?;
            let present = match inputs.get(at) {
                None => policy.absent_present,
                Some(Input::None) => {
                    replace(
                        at,
                        policy
                            .on_none
                            .clone()
                            .unwrap_or_else(|| inactive(policy.ty, pos)),
                    );
                    policy.on_none.is_some()
                }
                Some(Input::Some) => true,
                Some(Input::Plain) => {
                    return Err(Diagnostic::new(pos, "E_TYPE", "implicit Option conversion"))
                }
            };
            flags.push(boolean(present, pos));
            flags.push(boolean(at >= inputs.len(), pos));
        }
        Ok(flags)
    }

    pub(crate) fn rewrite(&self, params: &[Param], body: &mut [Stmt]) -> R<()> {
        if !self.has_options() {
            return Ok(());
        }
        for stmt in body {
            match stmt {
                Stmt::FieldAssign { value, .. } | Stmt::Return(Some(value), _) => {
                    self.expr(params, value)?
                }
                Stmt::If {
                    arms, otherwise, ..
                } => {
                    for (cond, branch) in arms {
                        self.expr(params, cond)?;
                        self.rewrite(params, branch)?;
                    }
                    if let Some(other) = otherwise {
                        self.rewrite(params, other)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn expr(&self, params: &[Param], e: &mut Expr) -> R<()> {
        let pos = e.pos;
        let slot = |v: &Expr| match &v.kind {
            ExprKind::Var(n) => params
                .iter()
                .position(|p| p.name == *n)
                .filter(|i| self.options.contains_key(i)),
            _ => None,
        };
        let tag = |i, omitted| Expr {
            kind: ExprKind::Var(flag(i, omitted)),
            pos,
        };
        match &mut e.kind {
            ExprKind::Call(name, args) if name == "\0is_omitted" && args.len() == 1 => {
                let i = slot(&args[0])
                    .filter(|i| self.values.contains_key(i))
                    .ok_or_else(|| {
                        Diagnostic::new(
                            pos,
                            "E_OMISSION_PROVENANCE",
                            "expected omittable Option formal",
                        )
                    })?;
                *e = tag(i, true);
            }
            ExprKind::Binary(op, l, r)
                if matches!(op, BinOp::Eq | BinOp::Ne)
                    && (slot(l).is_some() || slot(r).is_some()) =>
            {
                let (var, test) = if slot(l).is_some() { (l, r) } else { (r, l) };
                let i = slot(var).ok_or_else(|| unsupported(pos, "expected Option formal"))?;
                let equal = match &mut test.kind {
                    ExprKind::Var(n) if n == "None" && !params.iter().any(|p| p.name == *n) => {
                        Expr {
                            kind: ExprKind::Unary(UnOp::Not, Box::new(tag(i, false))),
                            pos,
                        }
                    }
                    ExprKind::Call(n, a) if n == "Some" && a.len() == 1 => {
                        // A literal comparison is pure even when the tag is absent.
                        let literal = matches!(a[0].kind, ExprKind::Int(_) | ExprKind::Bool(_))
                            || matches!(&a[0].kind,ExprKind::Unary(UnOp::Neg,x) if matches!(x.kind,ExprKind::Int(_)));
                        if !literal {
                            return Err(unsupported(
                                pos,
                                "Option comparison requires a scalar literal",
                            ));
                        }
                        let eq = Expr {
                            kind: ExprKind::Binary(BinOp::Eq, var.clone(), Box::new(a.remove(0))),
                            pos,
                        };
                        Expr {
                            kind: ExprKind::Binary(
                                BinOp::And,
                                Box::new(tag(i, false)),
                                Box::new(eq),
                            ),
                            pos,
                        }
                    }
                    _ => return Err(unsupported(pos, "expected Some(literal) or None")),
                };
                *e = if *op == BinOp::Eq {
                    equal
                } else {
                    Expr {
                        kind: ExprKind::Unary(UnOp::Not, Box::new(equal)),
                        pos,
                    }
                };
            }
            ExprKind::Unary(_, a) => self.expr(params, a)?,
            ExprKind::Binary(_, l, r) => {
                self.expr(params, l)?;
                self.expr(params, r)?;
            }
            ExprKind::Ternary(c, y, n) => {
                self.expr(params, c)?;
                self.expr(params, y)?;
                self.expr(params, n)?;
            }
            ExprKind::Var(n)
                if params
                    .iter()
                    .enumerate()
                    .any(|(i, p)| p.name == *n && self.options.contains_key(&i)) =>
            {
                return Err(unsupported(pos, "raw Option payload access"))
            }
            _ => {}
        }
        Ok(())
    }
}

impl Parser {
    pub(super) fn attached_type(&mut self, attached: bool) -> R<(Type, bool)> {
        if attached {
            let wrapped = self.is_word("Option") && *self.peek_at(1) == Tok::Lt;
            if wrapped {
                self.advance();
                self.advance();
            }
            if wrapped
                || (matches!(self.word_at(0), Some("int" | "bool"))
                    && *self.peek_at(1) == Tok::Question)
            {
                let ty = if self.eat_word("int") {
                    Type::Int
                } else {
                    self.expect_word("bool")?;
                    Type::Bool
                };
                if wrapped {
                    self.expect(Tok::Gt, "'>'")?;
                } else {
                    self.advance();
                }
                return Ok((ty, true));
            }
        }
        Ok((self.parse_type()?, false))
    }
    fn clause(&mut self, tokens: &[Tok]) -> bool {
        let p = self.pos();
        if !tokens.iter().enumerate().all(|(i, t)| {
            self.peek_at(i) == t
                && self
                    .toks
                    .get(self.i + i)
                    .is_some_and(|a| a.pos.line == p.line && a.pos.col == p.col + i as u32)
        }) {
            return false;
        }
        for _ in tokens {
            self.advance();
        }
        true
    }
    fn option_literal(&mut self, ty: Type) -> R<Option<Expr>> {
        if self.eat_word("None") {
            return Ok(None);
        }
        let wrapped = self.eat_word("Some");
        if wrapped {
            self.expect(Tok::LParen, "'('")?;
        }
        let pos = self.pos();
        let neg = self.eat(&Tok::Minus);
        let kind = match (ty, self.peek()) {
            (Type::Int, Tok::Int(n)) if neg => ExprKind::Unary(
                UnOp::Neg,
                Box::new(Expr {
                    kind: ExprKind::Int(*n),
                    pos,
                }),
            ),
            (Type::Int, Tok::Int(Some(n))) if *n <= i64::MAX as u64 => ExprKind::Int(Some(*n)),
            (Type::Bool, Tok::Ident(b)) if !neg && matches!(b.as_str(), "true" | "false") => {
                ExprKind::Bool(b == "true")
            }
            _ => {
                return Err(Diagnostic::new(
                    pos,
                    "E_TYPE",
                    "expected matching Option literal",
                ))
            }
        };
        self.advance();
        if wrapped {
            self.expect(Tok::RParen, "')'")?;
        }
        Ok(Some(Expr { kind, pos }))
    }
    pub(super) fn option_policy(
        &mut self,
        ty: Type,
        omittable: bool,
        slot: usize,
        d: &mut SlotDefaults,
    ) -> R<()> {
        let pos = self.pos();
        let none = self.clause(&[Tok::Question, Tok::Assign])
            || (*self.peek_at(2) != Tok::Assign && self.clause(&[Tok::Question, Tok::Question]));
        let on_none = if none { self.option_literal(ty)? } else { None };
        let absent = if omittable && self.clause(&[Tok::Question, Tok::Question, Tok::Assign]) {
            self.option_literal(ty)?
        } else {
            None
        };
        d.options.insert(
            slot,
            Policy {
                ty,
                on_none,
                absent_present: absent.is_some(),
            },
        );
        if omittable {
            d.values
                .insert(slot, absent.unwrap_or_else(|| inactive(ty, pos)));
        }
        Ok(())
    }
}

// Resolve against the source signatures even when the terminal constructor
// has already been expanded for code generation. Only literal or immutable
// scalar payloads are allowed. A raw Option formal is never a scalar source.
impl StructWithTarget {
    pub(crate) fn delegation_edge(
        &self,
        index: usize,
        args: &[Expr],
    ) -> R<(usize, Vec<(usize, Expr)>)> {
        let ctor = &self.constructors[index].1;
        let pos = ctor.pos;
        let invalid = || {
            Diagnostic::new(
                pos,
                "E_STRUCT_INIT",
                "invalid scalar constructor delegation",
            )
        };
        let bound = |name: &str| ctor.params.iter().position(|p| p.name == name);
        let (mut slots, values) = attached_arguments(
            args,
            self.constructors.iter().map(|(_, c)| c.params.as_slice()),
            pos,
            |name| bound(name).is_some(),
        )?;
        let mut types = Vec::new();
        let mut inputs = Vec::new();
        let mut payloads = Vec::new();
        for arg in values {
            let (input, payload) = match &arg.kind {
                ExprKind::Var(n) if n == "None" && bound(n).is_none() => {
                    inputs.push(Input::None);
                    types.push(Type::Bool);
                    payloads.push(boolean(false, arg.pos));
                    continue;
                }
                ExprKind::Call(n, items)
                    if n == "Some" && items.len() == 1 && bound(n).is_none() =>
                {
                    (Input::Some, &items[0])
                }
                _ => (Input::Plain, arg),
            };
            let ty = match &payload.kind {
                ExprKind::Int(_) => Type::Int,
                ExprKind::Bool(_) => Type::Bool,
                ExprKind::Var(n) => {
                    let slot = bound(n).ok_or_else(invalid)?;
                    if self.ctor_defaults[index].options.contains_key(&slot) {
                        return Err(invalid());
                    }
                    ctor.params[slot].ty
                }
                _ => return Err(invalid()),
            };
            inputs.push(input);
            types.push(ty);
            payloads.push(payload.clone());
        }
        let candidates = self
            .constructors
            .iter()
            .enumerate()
            .filter_map(|(j, (_, target))| {
                let count = target.params.len();
                let defaults = &self.ctor_defaults[j];
                if count < args.len() {
                    return None;
                }
                let missing = omitted_slots(&slots, count, defaults)?;
                slots
                    .iter()
                    .zip(&types)
                    .zip(&inputs)
                    .all(|((&slot, &ty), &input)| {
                        defaults.accepts(slot, target.params[slot].ty, ty, input)
                    })
                    .then_some(((j, missing), count == types.len()))
            });
        let (target, missing) =
            attached_overload(candidates, pos, "delegated constructor")?.ok_or_else(invalid)?;
        let defaults = &self.ctor_defaults[target];
        for i in missing {
            slots.push(i);
            payloads.push(defaults.values.get(&i).ok_or_else(invalid)?.clone());
        }
        let flags = defaults.materialize(&slots, &inputs, pos, |i, e| payloads[i] = e)?;
        slots.extend(payloads.len()..payloads.len() + flags.len());
        payloads.extend(flags);
        Ok((target, slots.into_iter().zip(payloads).collect()))
    }
}
