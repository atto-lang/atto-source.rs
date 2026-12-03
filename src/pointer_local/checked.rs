//! Reconcile the source pointer proof with the actual production checker's
//! scalar projection. This is not a pointer MIR or a general codegen proof.
use crate::ast::{BinOp, Type};
use super::expression::Atom;
use crate::check::{Import, TE, TExpr, TProgram, TStmt};
use crate::diag::{Diagnostic, Pos};

#[derive(Debug)]
pub(super) struct Guard {
    pub(super) copy_index: usize,
    pub(super) op: BinOp,
    pub(super) limit: i64,
    pub(super) yes: Option<Box<Guard>>,
    pub(super) no: Option<Box<Guard>>,
    pub(super) next: Option<Box<Guard>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Assignment { Owner(usize), Copy(usize) }

#[derive(Debug)]
pub(crate) struct Receipt {
    pub(super) owner_literals: Vec<u64>,
    // For each projected read in source order, index of its owner declaration.
    pub(super) read_owners: Vec<usize>,
    // Exact projected declaration sequence; erased lifecycle events have no slots.
    pub(super) assignments: Vec<Assignment>,
    // One nonzero mask per print and final return, in copied declaration order.
    pub(super) tail_copy_masks: Vec<u8>,
    pub(super) tail_exprs: Vec<Vec<Atom>>,
    pub(super) prints: usize,
    pub(super) guard: Option<Guard>,
    pub(super) lifetime_proof: super::proof::Proof,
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
        let count = self.owner_literals.len();
        let mut top_guards=0usize;
        let mut g=self.guard.as_ref();
        while let Some(guard)=g {
            top_guards+=1;
            if top_guards>21 {return Err(self.deny("release branch count budget"));}
            g=guard.next.as_deref();
        }
        if count == 0 || count > 8 || self.read_owners.len() != count
            || self.assignments.len() != 2 * count
            || self.guard.as_ref().is_some_and(|g| g.copy_index >= count)
            || f.name != "main" || !f.params.is_empty() || f.ret != Type::Int
            || f.locals.len() != 2 * count || f.locals.iter().any(|t| *t != Type::Int)
            || self.prints > 8 || self.tail_copy_masks.len() != self.prints + 1
            || self.tail_exprs.len() != self.prints + 1
            || self.tail_copy_masks.iter().any(|&mask| mask == 0 || u16::from(mask) >= (1u16 << count))
            || f.body.len() != self.prints + 2 * count + 1 + top_guards {
            return Err(self.deny("pointer scalar projection function shape mismatch"));
        }
        let mut owners = Vec::with_capacity(count);
        let mut copies = Vec::with_capacity(count);
        let mut seen_slots = [false;16];
        let mut seen_owners = [false;8];
        for (stmt, assignment) in f.body[..2*count].iter().zip(&self.assignments) {
            let TStmt::Set(slot, value) = stmt else {
                return Err(self.deny("missing checked scalar declaration"));
            };
            let index = *slot as usize;
            if index >= 2 * count || seen_slots[index] || value.ty != Type::Int {
                return Err(self.deny("checked scalar slot mismatch"));
            }
            match *assignment {
                Assignment::Owner(i) => {
                    if i != owners.len() || i >= count
                        || !matches!(&value.e, TExpr::I64(v) if u64::try_from(*v).ok() == Some(self.owner_literals[i])) {
                        return Err(self.deny("checked owner initialization mismatch"));
                    }
                    owners.push(*slot);
                }
                Assignment::Copy(i) => {
                    if i != copies.len() || i >= count {
                        return Err(self.deny("checked copy declaration order mismatch"));
                    }
                    let owner_index = self.read_owners[i];
                    if owner_index >= owners.len() || seen_owners[owner_index]
                        || !matches!(&value.e, TExpr::Local(s) if *s == owners[owner_index]) {
                        return Err(self.deny("checked scalar binding provenance mismatch"));
                    }
                    seen_owners[owner_index] = true;
                    copies.push(*slot);
                }
            }
            seen_slots[index] = true;
        }
        if owners.len() != count || copies.len() != count {
            return Err(self.deny("incomplete checked declaration inventory"));
        }
        let mut tail = 2 * count;
        self.check_guards(&f.body[tail..tail+top_guards],self.guard.as_ref(),&copies,1)?;
        tail+=top_guards;
        for (i, (stmt, &mask)) in f.body[tail..tail+self.prints].iter().zip(&self.tail_copy_masks).enumerate() {
            let TStmt::Expr(TE { ty: Type::Void, e: TExpr::Print {value, newline: true} }) = stmt else {
                return Err(self.deny("post-release typed effect mismatch"));
            };
            self.check_scalar(value, &copies, mask, &self.tail_exprs[i])?;
        }
        let TStmt::Return(Some(value)) = &f.body[tail+self.prints] else {
            return Err(self.deny("missing checked scalar return"));
        };
        self.check_scalar(value, &copies, self.tail_copy_masks[self.prints], &self.tail_exprs[self.prints])?;
        self.lifetime_proof.bind(&owners, &copies, &self.read_owners, &self.assignments,
            self.guard.as_ref(), &self.tail_copy_masks, &f.locals)
            .map_err(|_| self.deny("retained lifetime graph disagrees with checked scalar slots or effects"))
    }

    fn check_guards(&self, body:&[TStmt], mut guard:Option<&Guard>, copies:&[u32], depth:usize)->Result<(),Diagnostic> {
        for stmt in body {
            let g=guard.ok_or_else(||self.deny("unexpected checked release statement"))?;
            self.check_guard(stmt,g,copies,depth)?;
            guard=g.next.as_deref();
        }
        if guard.is_some(){return Err(self.deny("missing checked release statement"));}
        Ok(())
    }
    fn check_guard(&self, stmt: &TStmt, guard: &Guard, copies: &[u32], depth: usize) -> Result<(), Diagnostic> {
        if depth>4 { return Err(self.deny("release branch nesting budget")); }
        let TStmt::If(arms, Some(other)) = stmt else {
            return Err(self.deny("missing checked release branch"));
        };
        if arms.len()!=1 { return Err(self.deny("checked release branch shape mismatch")); }
        let cond=&arms[0].0;
        let TExpr::Bin(op,lhs,rhs)=&cond.e else {
            return Err(self.deny("missing checked scalar comparison"));
        };
        if cond.ty!=Type::Bool || lhs.ty!=Type::Int || rhs.ty!=Type::Int ||
            *op!=guard.op || !matches!(&lhs.e,TExpr::Local(slot) if Some(slot)==copies.get(guard.copy_index)) ||
            !matches!(&rhs.e,TExpr::I64(n) if *n==guard.limit) {
            return Err(self.deny("checked release guard provenance mismatch"));
        }
        for (body,child) in [(&arms[0].1,&guard.yes),(other,&guard.no)] {
            self.check_guards(body,child.as_deref(),copies,depth+1)?;
        }
        Ok(())
    }

    fn check_scalar(&self, root: &TE, copies: &[u32], expected_mask: u8, expected: &[Atom]) -> Result<(), Diagnostic> {
        enum Work<'a> { Visit(&'a TE), Emit(Atom) }
        let mut pending = vec![Work::Visit(root)];
        let mut actual = Vec::new();
        let mut fuel = 128usize;
        let mut seen_mask = 0u8;
        while let Some(work) = pending.pop() {
            let v = match work {
                Work::Emit(atom) => { actual.push(atom); continue; }
                Work::Visit(v) => v,
            };
            fuel = fuel.checked_sub(1).ok_or_else(|| self.deny("typed scalar expression budget"))?;
            if v.ty != Type::Int { return Err(self.deny("noninteger checked scalar expression")); }
            match &v.e {
                TExpr::I64(n) => actual.push(Atom::Literal(*n)),
                TExpr::Local(s) => {
                    let index = copies.iter().position(|copy| copy == s)
                        .ok_or_else(|| self.deny("unproved typed scalar binding"))?;
                    seen_mask |= 1u8 << index;
                    actual.push(Atom::Copy(index as u8));
                }
                TExpr::Neg(a) => { pending.push(Work::Emit(Atom::Neg)); pending.push(Work::Visit(a)); }
                TExpr::Bin(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div), a, b) => {
                    pending.push(Work::Emit(Atom::Binary(*op)));
                    pending.push(Work::Visit(b));
                    pending.push(Work::Visit(a));
                }
                _ => return Err(self.deny("unproved typed scalar operation or binding")),
            }
        }
        if seen_mask != expected_mask || actual.as_slice() != expected {
            return Err(self.deny("typed expression changed copied binding or arithmetic provenance"));
        }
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
    fn interleaved_declarations_require_exact_source_order() {
        let src = "pub fnc main(): int { let x: int = 20; val Pointer<int> px = ref! x; val a = deref! px; unref! px; let y: int = 22; val Pointer<int> py = rt ref y; val b = deref! py; unref! py; return a + b; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof = proof.unwrap();
        assert_eq!(proof.assignments, vec![Assignment::Owner(0),Assignment::Copy(0),Assignment::Owner(1),Assignment::Copy(1)]);
        let typed = crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        let mut p=typed.clone();
        p.funcs[0].body.swap(1,2);
        assert_eq!(proof.reconcile(&p).unwrap_err().code,"E_POINTER_TYPED_PROOF");
    }

    #[test]
    fn multi_lane_guard_uses_actual_copy_slot_in_read_order() {
        let src = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val b = deref! py; val a = deref! px; if a < 21 { unref! py; unref! px; } else { unref! px; unref! py; } return a + b; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof = proof.unwrap();
        assert_eq!(proof.guard.as_ref().unwrap().copy_index, 1);
        let typed = crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        let mut p = typed.clone();
        let b = match &p.funcs[0].body[2] { TStmt::Set(s, _) => *s, _ => panic!("copy") };
        let TStmt::If(arms, _) = &mut p.funcs[0].body[4] else { panic!("guard") };
        let TExpr::Bin(_, lhs, _) = &mut arms[0].0.e else { panic!("comparison") };
        lhs.e = TExpr::Local(b);
        assert_eq!(proof.reconcile(&p).unwrap_err().code, "E_POINTER_TYPED_PROOF");
    }

    #[test]
    fn multi_lane_receipt_rejects_cross_owner_and_duplicate_slots() {
        let src = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val b = deref! py; val a = deref! px; unref! py; unref! px; return a + b; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof = proof.unwrap();
        let typed = crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        for mutation in 0..6 {
            let mut p = typed.clone();
            let body = &mut p.funcs[0].body;
            let owner0 = match &body[0] { TStmt::Set(s, _) => *s, _ => panic!("owner") };
            let copy0 = match &body[2] { TStmt::Set(s, _) => *s, _ => panic!("copy") };
            match mutation {
                0 => if let TStmt::Set(_, value) = &mut body[2] { value.e = TExpr::Local(owner0); },
                1 => if let TStmt::Set(slot, _) = &mut body[3] { *slot = copy0; },
                2 => if let TStmt::Set(slot, _) = &mut body[3] { *slot = owner0; },
                3 => body.swap(2,3),
                4 => if let TStmt::Return(Some(v)) = &mut body[4] { v.e = TExpr::Local(owner0); },
                5 => if let TStmt::Set(_, v) = &mut body[1] { v.e = TExpr::I64(99); },
                _ => unreachable!(),
            }
            assert_eq!(proof.reconcile(&p).unwrap_err().code, "E_POINTER_TYPED_PROOF", "mutation {mutation}");
        }
    }

    #[test]
    fn tail_masks_reject_valid_copy_substitution_and_missing_copy() {
        let src = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = rt ref y; val a = deref! px; val b = deref! py; unref! py; unref! px; stdio.println(a); return a + b; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof = proof.unwrap();
        let typed = crate::check::check(&parsed).unwrap();
        assert_eq!(proof.tail_copy_masks, vec![1, 3]);
        proof.reconcile(&typed).unwrap();
        for mutation in 0..3 {
            let mut p = typed.clone();
            let body = &mut p.funcs[0].body;
            let a = match &body[2] { TStmt::Set(s, _) => *s, _ => panic!("copy") };
            let b = match &body[3] { TStmt::Set(s, _) => *s, _ => panic!("copy") };
            match mutation {
                0 => if let TStmt::Expr(TE { e: TExpr::Print { value, .. }, .. }) = &mut body[4] { value.e = TExpr::Local(b); },
                1 => if let TStmt::Return(Some(value)) = &mut body[5] { value.e = TExpr::Local(a); },
                2 => if let TStmt::Return(Some(value)) = &mut body[5] { value.e = TExpr::Local(b); },
                _ => unreachable!(),
            }
            assert_eq!(proof.reconcile(&p).unwrap_err().code, "E_POINTER_TYPED_PROOF");
        }
    }

    #[test]
    fn expression_receipt_rejects_same_mask_arithmetic_mutations() {
        let src = "pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = ref! y; val a = deref! px; val b = deref! py; unref! px; unref! py; stdio.println(a + -2); return (a - b) + a; }";
        let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof = proof.unwrap();
        let typed = crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        for mutation in 0..4 {
            let mut p=typed.clone();
            let body=&mut p.funcs[0].body;
            if mutation==0 {
                let TStmt::Expr(TE{e:TExpr::Print{value,..},..})=&mut body[4] else {panic!("print")};
                let TExpr::Bin(_,_,rhs)=&mut value.e else {panic!("literal")};
                rhs.e=TExpr::I64(-3);
            } else {
                let TStmt::Return(Some(value))=&mut body[5] else {panic!("return")};
                let TExpr::Bin(op,left,right)=&mut value.e else {panic!("binary")};
                match mutation {
                    1=>*op=BinOp::Sub,
                    2=>std::mem::swap(left,right),
                    3=>{value.e=left.e.clone();},
                    _=>unreachable!(),
                }
            }
            assert_eq!(proof.reconcile(&p).unwrap_err().code,"E_POINTER_TYPED_PROOF","mutation {mutation}");
        }
    }

    #[test]
    fn intermediate_join_receipt_rejects_missing_second_branch() {
        let src="pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = ref! y; val a = deref! px; val b = deref! py; if a < 21 { unref! px; } else { rt unref px; } if b > 21 { unref! py; } else { rt unref py; } return a+b; }";
        let (tokens,proof)=super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed=crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof=proof.unwrap();
        let mut typed=crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        typed.funcs[0].body.swap(4,5);
        assert_eq!(proof.reconcile(&typed).unwrap_err().code,"E_POINTER_TYPED_PROOF");
    }

    #[test]
    fn nested_guard_receipt_rejects_changed_inner_comparison() {
        let src="pub fnc main(): int { let x: int = 20; let y: int = 22; val Pointer<int> px = ref! x; val Pointer<int> py = ref! y; val a = deref! px; val b = deref! py; if a < 21 { if b > 21 { unref! px; unref! py; } else { unref! py; unref! px; } } else { unref! px; unref! py; } return a+b; }";
        let (tokens,proof)=super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
        let parsed=crate::parser::Parser::new(tokens).parse_program().unwrap();
        let proof=proof.unwrap();
        let mut typed=crate::check::check(&parsed).unwrap();
        proof.reconcile(&typed).unwrap();
        let TStmt::If(arms,_)=&mut typed.funcs[0].body[4] else {panic!("outer")};
        let TStmt::If(inner,_)=&mut arms[0].1[0] else {panic!("inner")};
        let TExpr::Bin(op,_,_)=&mut inner[0].0.e else {panic!("comparison")};
        *op=BinOp::Lt;
        assert_eq!(proof.reconcile(&typed).unwrap_err().code,"E_POINTER_TYPED_PROOF");
    }

    #[test]
    fn retained_graph_rejects_mutations_even_with_unchanged_checked_ir() {
        let src = "pub fnc main(): int { let x: int = 20; val Pointer<int> px = ref! x; val a = deref! px; let y: int = 22; val Pointer<int> py = ref! y; unref! px; val b = deref! py; if b > 0 { unref! py; } else { rt unref py; } stdio.println(a); return a + b; }";
        for mutation in 0..2 {
            let (tokens, proof) = super::super::lower_with_receipt(crate::lexer::lex(src).unwrap()).unwrap();
            let parsed = crate::parser::Parser::new(tokens).parse_program().unwrap();
            let mut proof = proof.unwrap();
            let typed = crate::check::check(&parsed).unwrap();
            proof.reconcile(&typed).unwrap();
            if mutation==0 { proof.lifetime_proof.drop_first_release(); }
            else { proof.lifetime_proof.change_first_use(); }
            assert_eq!(proof.reconcile(&typed).unwrap_err().code,"E_POINTER_TYPED_PROOF");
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
