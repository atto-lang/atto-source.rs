//! Bounded nonallocating Pointer<int> local-place specialization.
//!
//! This is a compiler lowering, not a raw-pointer interpreter or an allocation
//! ABI. The *production lexer* supplies tokens; the verifier recognizes only
//! one to eight independent source-local scalar places, each with one readonly
//! handle, one copy read and exactly one consuming release, then bounded
//! scalar expressions for printing and return. Bounded structured comparisons
//! may select release orders and exact intermediate joins. It erases nonescaping
//! handles and sends ordinary scalar source tokens through the
//! canonical production parser, type checker and real Wasm generator.
//!
//! Other Pointer<T> programs fail closed. In particular this does not borrow
//! the ownership-moving CheckedRef<Class> semantics, does not grant write or
//! close authority, and cannot extend local references across calls, actors,
//! exceptions, arbitrary branches, loops, threads, FFI, or suspension.
//!
//! Conformance: atto-spec#18 and atto-platform-conformance PRL-001/002.
//! This subset is *not* a general typed Pointer<T> HIR/MIR implementation.

mod lifetime;
mod checked;
mod multiple;
mod expression;
mod proof;
mod typed;
#[cfg(test)]
mod generation;
use checked::{Assignment, Guard, Receipt};
use crate::ast::BinOp;
use lifetime::{Block, CopySlot, Event, Exit, Handle, Place};
use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

type R<T> = Result<T, Diagnostic>;

fn is_word(t: &Tok, name: &str) -> bool {
    matches!(t, Tok::Ident(word) if word == name)
}

fn failure(pos: Pos, code: &'static str, message: &str) -> Diagnostic {
    Diagnostic::new(pos, code, message)
}

struct Cursor<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl Cursor<'_> {
    fn token(&self) -> &Token {
        // The lexer always appends Eof. The caller admits only lexed input.
        &self.tokens[self.at.min(self.tokens.len() - 1)]
    }

    fn eat(&mut self, wanted: Tok, code: &'static str) -> R<Token> {
        let token = self.token().clone();
        if token.tok != wanted {
            return Err(failure(token.pos, code, "unsupported Pointer<int> local-place expression or control-flow profile"));
        }
        self.at += 1;
        Ok(token)
    }

    fn word(&mut self, expected: &str, code: &'static str) -> R<Token> {
        let token = self.token().clone();
        if !is_word(&token.tok, expected) {
            return Err(failure(token.pos, code, "unsupported Pointer<int> local-place declaration, effect or lifetime"));
        }
        self.at += 1;
        Ok(token)
    }

    fn ident(&mut self) -> R<Token> {
        let t = self.token().clone();
        let Tok::Ident(ref name) = t.tok else {
            return Err(failure(t.pos, "E_POINTER_PROFILE", "expected a named local place or checked handle"));
        };
        let valid = name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !matches!(name.as_str(), "val" | "let" | "const" | "rt" |
                "ref" | "deref" | "unref" | "Pointer" | "int" |
                "pub" | "fnc" | "main" | "return" | "mut" |
                "drop" | "copy" | "share" | "stdio");
        if !valid || crate::parser::is_reserved(name) || matches!(name.as_str(), "null" | "to" | "empty" | "true" | "false") {
            return Err(failure(t.pos, "E_POINTER_PROFILE", "unsupported local identifier in bounded pointer profile"));
        }
        self.at += 1;
        Ok(t)
    }

    fn name_of(t: &Token) -> &str {
        if let Tok::Ident(ref name) = t.tok { name } else { unreachable!() }
    }

    // A grouping paren is never an allocation, pointer cast, or expression.
    fn place(&mut self) -> R<Token> {
        if self.token().tok == Tok::LParen {
            self.eat(Tok::LParen, "E_POINTER_PLACE")?;
            let result = self.ident()?;
            self.eat(Tok::RParen, "E_POINTER_PLACE")?;
            Ok(result)
        } else {
            self.ident()
        }
    }

    // A capability-free expression over the copied int and integer literals.
    // This is an iterative admission check only: original tokens are retained
    // and precedence, integer ranges and checked arithmetic remain the job
    // of the production parser/checker/emitter. No calls, names besides the
    // copied scalar, casts, assignment, dereference or pointer syntax survive.
    fn copied_scalar_expr(&mut self, result: &str, end: Tok, code: &'static str) -> R<Vec<expression::Atom>> {
        self.copied_scalars_expr(&[result], end, code).map(|(_, expr)| expr)
    }

    fn copied_scalars_expr(&mut self, results: &[&str], end: Tok, code: &'static str) -> R<(u8, Vec<expression::Atom>)> {
        let start = self.at;
        let mut depth = 0usize;
        let mut need_operand = true;
        let mut used = 0u8;
        for _ in 0..=128 {
            let token = self.token();
            if token.tok == end && depth == 0 {
                if !need_operand && used != 0 {
                    let expr = expression::source(&self.tokens[start..self.at], results)
                        .ok_or_else(|| failure(token.pos, "E_POINTER_TYPED_PROOF", "scalar expression receipt construction failed"))?;
                    return Ok((used, expr));
                }
                return Err(failure(token.pos, code, "expected expression using the copied integer"));
            }
            match &token.tok {
                Tok::Ident(name) if need_operand && results.contains(&name.as_str()) => {
                    let index = results.iter().position(|n| *n == name.as_str()).unwrap();
                    used |= 1 << index;
                    need_operand = false;
                }
                Tok::Int(Some(_)) if need_operand => need_operand = false,
                Tok::Minus if need_operand => {}
                Tok::LParen if need_operand && depth < 16 => depth += 1,
                Tok::RParen if !need_operand && depth > 0 => depth -= 1,
                Tok::Plus | Tok::Minus | Tok::Star | Tok::Slash if !need_operand => {
                    need_operand = true;
                }
                _ => return Err(failure(token.pos, code,
                    "only checked arithmetic over the copied integer is admitted after release")),
            }
            self.at += 1;
        }
        Err(failure(self.token().pos, "E_POINTER_PROFILE", "copied scalar expression token limit"))
    }

    fn release_local(&mut self, expected: &str) -> R<()> {
        self.operation("unref")?;
        let released = self.place()?;
        if Cursor::name_of(&released) != expected {
            return Err(failure(released.pos, "E_POINTER_AUTHORITY", "unref must consume the same live local handle"));
        }
        self.eat(Tok::Semi, "E_POINTER_LIFETIME")?;
        Ok(())
    }

    fn operation(&mut self, op: &str) -> R<Pos> {
        let first = self.token().clone();
        if is_word(&first.tok, "rt") {
            self.word("rt", "E_POINTER_SYNTAX")?;
            self.word(op, "E_POINTER_SYNTAX")?;
            return Ok(first.pos);
        }
        self.word(op, "E_POINTER_SYNTAX")?;
        let bang = self.eat(Tok::Bang, "E_POINTER_SYNTAX")?;
        if bang.pos.line != first.pos.line || bang.pos.col != first.pos.col + op.len() as u32 {
            return Err(failure(bang.pos, "E_POINTER_SYNTAX", "ownership bang must be adjacent to the operator"));
        }
        Ok(first.pos)
    }
}

/// The presence of a val Pointer<...> declaration requests this *explicitly
/// bounded* compiler profile. All nonmatching programs take the existing
/// production pipeline, including its fail-closed generic pointer gate.
/// No source-text substring search can accidentally admit code in comments.
pub fn lower(tokens: Vec<Token>) -> R<Vec<Token>> {
    lower_with_receipt(tokens).map(|(tokens, _)| tokens)
}

pub(crate) fn lower_with_receipt(tokens: Vec<Token>) -> R<(Vec<Token>, Option<Receipt>)> {
    if tokens.len() < 2 {
        return Ok((tokens, None));
    }
    let requests = tokens.windows(3).filter(|w| {
        is_word(&w[0].tok, "val") && is_word(&w[1].tok, "Pointer") && w[2].tok == Tok::Lt
    }).count();
    if requests == 0 {
        return Ok((tokens, None));
    }

    if requests > 1 {
        return multiple::lower(&tokens, requests);
    }
    let mut c = Cursor { tokens: &tokens, at: 0 };
    // No imports, source-local functions, callbacks, actors, live-handle effects, or
    // alternate entry points: the backend can prove *every* exit is release.
    c.word("pub", "E_POINTER_PROFILE")?;
    c.word("fnc", "E_POINTER_PROFILE")?;
    c.word("main", "E_POINTER_PROFILE")?;
    c.eat(Tok::LParen, "E_POINTER_PROFILE")?;
    c.eat(Tok::RParen, "E_POINTER_PROFILE")?;
    c.eat(Tok::Colon, "E_POINTER_PROFILE")?;
    c.word("int", "E_POINTER_TYPE")?;
    c.eat(Tok::LBrace, "E_POINTER_PROFILE")?;
    let head_end = c.at;

    // The referent must be a stable, initialized, addressable int local.
    let owner_start = c.at;
    c.word("let", "E_POINTER_PLACE")?;
    let place = c.ident()?;
    c.eat(Tok::Colon, "E_POINTER_PLACE")?;
    c.word("int", "E_POINTER_TYPE")?;
    c.eat(Tok::Assign, "E_POINTER_PLACE")?;
    let owner_literal = if let Tok::Int(Some(v)) = &c.token().tok {
        *v
    } else {
        return Err(failure(c.token().pos, "E_POINTER_UNINITIALIZED",
            "local place must have a statically valid initialized int"));
    };
    c.at += 1;
    c.eat(Tok::Semi, "E_POINTER_PLACE")?;
    let owner_end = c.at;
    // Distinct source declaration ordinals, not machine addresses or final MIR slots.
    let owner_id = Place(0);
    let handle_id = Handle(1);
    let copy_id = CopySlot(2);
    let mut proof = vec![Event::Init(owner_id)];

    c.word("val", "E_POINTER_PROFILE")?;
    c.word("Pointer", "E_POINTER_TYPE")?;
    c.eat(Tok::Lt, "E_POINTER_TYPE")?;
    c.word("int", "E_POINTER_TYPE")?;
    c.eat(Tok::Gt, "E_POINTER_TYPE")?;
    let handle = c.ident()?;
    if Cursor::name_of(&handle) == Cursor::name_of(&place) {
        return Err(failure(handle.pos, "E_POINTER_ALIAS", "checked handle cannot shadow its referent"));
    }
    c.eat(Tok::Assign, "E_POINTER_PROFILE")?;
    c.operation("ref")?;
    let source = c.place()?;
    if Cursor::name_of(&source) != Cursor::name_of(&place) {
        return Err(failure(source.pos, "E_POINTER_PLACE", "reference must target the initialized local place"));
    }
    c.eat(Tok::Semi, "E_POINTER_PROFILE")?;

    proof.push(Event::Acquire(owner_id, handle_id));
    let answer_start = c.at;
    c.word("val", "E_POINTER_PROFILE")?;
    let result = c.ident()?;
    if Cursor::name_of(&result) == Cursor::name_of(&place)
        || Cursor::name_of(&result) == Cursor::name_of(&handle) {
        return Err(failure(result.pos, "E_POINTER_ALIAS", "result must not shadow live owner or handle"));
    }
    c.eat(Tok::Assign, "E_POINTER_PROFILE")?;
    let rhs_pos = c.token().pos;
    c.operation("deref")?;
    let read_handle = c.place()?;
    if Cursor::name_of(&read_handle) != Cursor::name_of(&handle) {
        return Err(failure(read_handle.pos, "E_POINTER_AUTHORITY", "deref requires the authenticated local handle"));
    }
    c.eat(Tok::Semi, "E_POINTER_PROFILE")?;
    let answer_end = c.at;
    proof.push(Event::Read(handle_id, copy_id));

    // Only a total comparison of the already-copied int is allowed to
    // branch while the handle is live. Preserve the exact guard and braces
    // in the scalar projection; each arm contains exactly one release.
    let mut branch_tokens = Vec::new();
    let guard = if is_word(&c.token().tok, "if") {
        let start = c.at;
        c.word("if", "E_POINTER_LIFETIME")?;
        let tested = c.ident()?;
        if Cursor::name_of(&tested) != Cursor::name_of(&result) {
            return Err(failure(tested.pos, "E_POINTER_AUTHORITY", "guard must read the copied integer"));
        }
        let op = match &c.token().tok {
            Tok::Lt => BinOp::Lt,
            Tok::Le => BinOp::Le,
            Tok::Gt => BinOp::Gt,
            Tok::Ge => BinOp::Ge,
            _ => return Err(failure(c.token().pos, "E_POINTER_PROFILE", "guard requires a total integer comparison")),
        };
        c.at += 1;
        let limit = match &c.token().tok {
            Tok::Int(Some(n)) if *n <= i64::MAX as u64 => *n as i64,
            _ => return Err(failure(c.token().pos, "E_POINTER_PROFILE", "guard requires a nonnegative signed int literal")),
        };
        c.at += 1;
        c.eat(Tok::LBrace, "E_POINTER_LIFETIME")?;
        branch_tokens.extend_from_slice(&tokens[start..c.at]);
        for arm in 0..2 {
            c.release_local(Cursor::name_of(&handle))?;
            branch_tokens.push(c.eat(Tok::RBrace, "E_POINTER_LIFETIME")?);
            if arm == 0 {
                branch_tokens.push(c.word("else", "E_POINTER_LIFETIME")?);
                branch_tokens.push(c.eat(Tok::LBrace, "E_POINTER_LIFETIME")?);
            }
        }
        proof.push(Event::GuardCopy(copy_id));
        Some(Guard { copy_index: 0, op, limit, yes: None, no: None, next: None })
    } else {
        c.release_local(Cursor::name_of(&handle))?;
        proof.push(Event::Release(handle_id));
        None
    };
    let mut tail_proof = Vec::new();

    // Release is proven before the scalar tail is admitted. No pointer
    // operation or name lookup can be introduced by this bounded grammar.
    let tail_start = c.at;
    let mut prints = 0;
    let mut tail_exprs = Vec::new();
    while is_word(&c.token().tok, "stdio") {
        if prints == 8 {
            return Err(failure(c.token().pos, "E_POINTER_PROFILE", "post-release print limit"));
        }
        prints += 1;
        c.word("stdio", "E_POINTER_PROFILE")?;
        c.eat(Tok::Dot, "E_POINTER_PROFILE")?;
        c.word("println", "E_POINTER_PROFILE")?;
        c.eat(Tok::LParen, "E_POINTER_PROFILE")?;
        tail_exprs.push(c.copied_scalar_expr(Cursor::name_of(&result), Tok::RParen, "E_POINTER_AUTHORITY")?);
        c.eat(Tok::RParen, "E_POINTER_PROFILE")?;
        c.eat(Tok::Semi, "E_POINTER_PROFILE")?;
        tail_proof.push(Event::UseCopy(copy_id));
        tail_proof.push(Event::Effect);
    }

    // The only exit follows release; only the copied integer may contribute
    // to the scalar expression, never the original place or erased handle.
    c.word("return", "E_POINTER_LIFETIME")?;
    tail_exprs.push(c.copied_scalar_expr(Cursor::name_of(&result), Tok::Semi, "E_POINTER_ESCAPE")?);
    c.eat(Tok::Semi, "E_POINTER_LIFETIME")?;
    c.eat(Tok::RBrace, "E_POINTER_LIFETIME")?;
    c.eat(Tok::Eof, "E_POINTER_LIFETIME")?;
    if c.at != tokens.len() {
        return Err(failure(c.token().pos, "E_POINTER_ESCAPE",
            "pointer-local profile cannot contain additional source declarations"));
    }

    tail_proof.push(Event::UseCopy(copy_id));
    let lanes = [lifetime::Lane { place: owner_id, handle: handle_id, copy: copy_id }];
    let verification = if guard.is_some() {
        let release = [Event::Release(handle_id)];
        proof::Proof::new(&lanes, &[
            Block { events: &proof, exit: Exit::Branch(1, 2) },
            Block { events: &release, exit: Exit::Jump(3) },
            Block { events: &release, exit: Exit::Jump(3) },
            Block { events: &tail_proof, exit: Exit::Return },
        ])
    } else {
        proof.extend(tail_proof);
        proof::Proof::new(&lanes, &[Block { events: &proof, exit: Exit::Return }])
    };
    let lifetime_proof = verification.map_err(|_| failure(handle.pos, "E_POINTER_LIFETIME", "local pointer proof IR failed before erasure"))?;

    // Nonallocating proven stack promotion: the pointer exists only as a
    // statically verified lexical access path and never as guest bytes.
    // Feed the scalar borrow-copy operation through the normal compiler.
    let mut lowered = Vec::with_capacity(head_end + owner_end - owner_start + 9);
    lowered.extend_from_slice(&tokens[..head_end]);
    lowered.extend_from_slice(&tokens[owner_start..owner_end]);
    lowered.extend_from_slice(&tokens[answer_start..answer_start + 3]); // val result =
    lowered.push(Token { tok: Tok::Ident(Cursor::name_of(&place).to_string()), pos: rhs_pos });
    lowered.push(tokens[answer_end - 1].clone()); // ;
    lowered.extend(branch_tokens);
    lowered.extend_from_slice(&tokens[tail_start..]);
    Ok((lowered, Some(Receipt { owner_literals: vec![owner_literal], read_owners: vec![0], assignments: vec![Assignment::Owner(0), Assignment::Copy(0)], tail_copy_masks: vec![1; prints + 1], tail_exprs, prints, guard, lifetime_proof, pos: handle.pos })))
}
