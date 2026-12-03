//! Reconcile the source pointer proof with the actual production checker's
//! scalar projection. This is not a pointer MIR or a general codegen proof.
use crate::ast::{BinOp, Type};
use crate::check::{Import, TE, TExpr, TProgram, TStmt};
use crate::diag::{Diagnostic, Pos};

#[derive(Debug)]
pub(super) struct Guard {
    pub(super) op: BinOp,
    pub(super) limit: i64,
}

#[derive(Debug)]
pub(crate) struct Receipt {
    pub(super) owner_literal: u64,
    pub(super) prints: usize,
    pub(super) guard: Option<Guard>,
    pub(super) pos: Pos,
}

impl Receipt {
    fn deny(&self, message: &str) -> Diagnostic {
        Diagnostic::new(self.pos, "E_POINTER_TYPED_PROOF", message)
    }

    /// Resolve actual checker slot IDs from the initial typed assignments,
    /// not from lexical ordinals. Require every remaining use to resolve to
    /// the copied integer; no hidden allocation, calls or extra statements.
    pub(crate) fn reconcile(&self, p: &TProgram) -> Result<(), Diagnostic> {
        if p.funcs.len() != 1 || p.main != 0 || p.heap || p.strings || p.task_main
            || p.guest_eh || p.raise_tag || p.catch_depth || !p.data.is_empty()
            || !p.actors.is_empty() || !p.globals.is_empty()
            || !p.generators.is_empty() || !p.tasks.is_empty() {
            return Err(self.deny("pointer scalar projection acquired an unproved capability"));
        }
        let imports: &[Import] = if self.prints == 0 { &[] } else {
            &[Import::PrintI64, Import::PrintNewline]
        };
        if p.imports.as_slice() != imports {
            return Err(self.deny("pointer scalar projection import mismatch"));
        }
        let f = &p.funcs[0];
        if f.name != "main" || !f.params.is_empty() || f.ret != Type::Int
            || f.locals.as_slice() != [Type::Int, Type::Int]
            || self.prints > 8 || f.body.len() != self.prints + 3 + usize::from(self.guard.is_some()) {
            return Err(self.deny("pointer scalar projection function shape mismatch"));
        }
        let TStmt::Set(owner, init) = &f.body[0] else {
            return Err(self.deny("missing checked owner initialization"));
        };
        let TStmt::Set(copy, read) = &f.body[1] else {
            return Err(self.deny("missing checked copied binding"));
        };
        if owner == copy || *owner >= 2 || *copy >= 2 || init.ty != Type::Int
            || read.ty != Type::Int
            || !matches!(&init.e, TExpr::I64(v) if u64::try_from(*v).ok() == Some(self.owner_literal))
            || !matches!(&read.e, TExpr::Local(s) if s == owner) {
            return Err(self.deny("checked scalar binding provenance mismatch"));
        }
        let mut tail = 2;
        if let Some(guard) = &self.guard {
            let TStmt::If(arms, Some(other)) = &f.body[tail] else {
                return Err(self.deny("missing checked release diamond"));
            };
            if arms.len() != 1 || !other.is_empty() || !arms[0].1.is_empty() {
                return Err(self.deny("checked release diamond shape mismatch"));
            }
            let cond = &arms[0].0;
            let TExpr::Bin(op, lhs, rhs) = &cond.e else {
                return Err(self.deny("missing checked scalar comparison"));
            };
            if cond.ty != Type::Bool || lhs.ty != Type::Int || rhs.ty != Type::Int
                || *op != guard.op
                || !matches!(&lhs.e, TExpr::Local(slot) if slot == copy)
                || !matches!(&rhs.e, TExpr::I64(n) if *n == guard.limit) {
                return Err(self.deny("checked release guard provenance mismatch"));
            }
            tail += 1;
        }
        for stmt in &f.body[tail..tail+self.prints] {
            let TStmt::Expr(TE { ty: Type::Void, e: TExpr::Print {value, newline: true} }) = stmt else {
                return Err(self.deny("post-release typed effect mismatch"));
            };
            self.check_scalar(value, *copy)?;
        }
        let TStmt::Return(Some(value)) = &f.body[tail+self.prints] else {
            return Err(self.deny("missing checked scalar return"));
        };
        self.check_scalar(value, *copy)
    }

    fn check_scalar(&self, root: &TE, copy: u32) -> Result<(), Diagnostic> {
        let mut pending = vec![root];
        let mut fuel = 128usize;
        let mut seen_copy = false;
        while let Some(v) = pending.pop() {
            fuel = fuel.checked_sub(1).ok_or_else(|| self.deny("typed scalar expression budget"))?;
            if v.ty != Type::Int {
                return Err(self.deny("noninteger checked scalar expression"));
            }
            match &v.e {
                TExpr::I64(_) => {},
                TExpr::Local(s) if *s == copy => seen_copy = true,
                TExpr::Neg(a) => pending.push(a.as_ref()),
                TExpr::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, a, b) => {
                    pending.push(b.as_ref());
                    pending.push(a.as_ref());
                },
                _ => return Err(self.deny("unproved typed scalar operation or binding")),
            }
        }
        if !seen_copy { return Err(self.deny("typed expression lost copied binding provenance")); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Receipt, TProgram) {
        let src = "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = ref! value; val answer = deref! ptr; unref! ptr; stdio.println(answer + 1); return answer; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        (proof.unwrap(), crate::check::check(&parsed).unwrap())
    }

    #[test]
    fn checked_projection_accepts_actual_compiler_slots() {
        let (proof, typed) = fixture();
        proof.reconcile(&typed).unwrap();
    }

    #[test]
    fn release_diamond_rejects_mutated_guard_and_arm() {
        let src = "pub fnc main(): int { let value: int = 42; val Pointer<int> ptr = ref! value; val answer = deref! ptr; if answer > 0 { unref! ptr; } else { rt unref ptr; } return answer; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof = proof.unwrap();
        let typed = crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        for mutation in 0..4 {
            let mut p = typed.clone();
            let TStmt::If(arms, other) = &mut p.funcs[0].body[2] else { panic!("missing checked diamond") };
            match mutation {
                0 => if let TExpr::Bin(op, _, _) = &mut arms[0].0.e { *op = BinOp::Lt; },
                1 => if let TExpr::Bin(_, lhs, _) = &mut arms[0].0.e { lhs.e = TExpr::Local(0); },
                2 => if let TExpr::Bin(_, _, rhs) = &mut arms[0].0.e { rhs.e = TExpr::I64(1); },
                3 => *other = None,
                _ => unreachable!(),
            }
            assert_eq!(proof.reconcile(&p).unwrap_err().code, "E_POINTER_TYPED_PROOF", "mutation {mutation}");
        }
    }

    #[test]
    fn checked_projection_rejects_mutated_typed_ir() {
        for mutation in 0..12 {
            let (proof, mut p) = fixture();
            match mutation {
                0 => p.heap = true,
                1 => p.main = 1,
                2 => p.imports.push(Import::ActorSpawn),
                3 => p.funcs[0].locals.push(Type::Int),
                4 => p.funcs[0].body.swap(0,1),
                5 => if let TStmt::Set(_,v) = &mut p.funcs[0].body[0] { v.e = TExpr::I64(99); },
                6 => if let TStmt::Set(slot,v) = &mut p.funcs[0].body[1] { v.e = TExpr::Local(*slot); },
                7 => if let TStmt::Expr(TE {e:TExpr::Print{newline,..},..}) = &mut p.funcs[0].body[2] { *newline = false; },
                8 => if let TStmt::Return(Some(v)) = &mut p.funcs[0].body[3] { v.e = TExpr::Local(0); },
                9 => if let TStmt::Return(Some(v)) = &mut p.funcs[0].body[3] { v.e = TExpr::I64(42); },
                10 => { p.funcs[0].body.pop(); },
                11 => p.guest_eh = true,
                _ => unreachable!(),
            }
            assert_eq!(proof.reconcile(&p).unwrap_err().code, "E_POINTER_TYPED_PROOF", "mutation {mutation}");
        }
    }
}
