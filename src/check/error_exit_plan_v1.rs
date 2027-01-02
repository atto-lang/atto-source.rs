//! Diagnostic-only root plan over the actual checked straight-line main IR.
//! No catch snapshots, control-flow joins, implicit exceptional edges,
//! host calls, traps, or dynamic messages are admitted. The existing guest
//! bytes are unchanged; this is not a runtime ownership certificate.
use super::{TExpr, TFunc, TProgram, TStmt, TE};
use crate::ast::Type;
use crate::diag::{Diagnostic, Pos};
use std::collections::BTreeSet;

const MAX_SLOTS: usize = 256;
const MAX_STEPS: usize = 256;
const MAX_MESSAGE: usize = 4096;
fn deny(why: &str) -> Diagnostic {
    Diagnostic::new(Pos::default(), "E_ERROR_EXIT_PLAN", why)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootEvent {
    Allocate { slot: u32, offset: u32, len: u32 },
    Transfer { source: u32, dest: u32 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Exit {
    Return,
    ThrowRoot(u32),
    ThrowLiteral { offset: u32, len: u32 },
    RaiseLiteral { offset: u32, len: u32 },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub events: Vec<RootEvent>,
    pub exit: Exit,
    /// In actual release order, excluding the transferred outgoing root.
    pub release: Vec<u32>,
}
struct Builder<'a> {
    f: &'a TFunc,
    data: &'a [u8],
    claimed: BTreeSet<u32>,
    active: Vec<u32>,
    events: Vec<RootEvent>,
}
impl Builder<'_> {
    fn claim(&mut self, slot: u32, ty: Type) -> Result<(), Diagnostic> {
        if self.f.locals.get(slot as usize) != Some(&ty) || !self.claimed.insert(slot) {
            return Err(deny("invalid or reused local/scratch slot"));
        }
        Ok(())
    }
    fn live(&self, slot: u32) -> Result<(), Diagnostic> {
        if !self.active.contains(&slot) { return Err(deny("unknown or retired Error root")); }
        Ok(())
    }
    fn literal(&mut self, e: &TE) -> Result<(u32, u32), Diagnostic> {
        let TExpr::ErrorNew { message, message_tmp, handle_tmp } = &e.e else {
            return Err(deny("expected fresh Error constructor"));
        };
        if e.ty != Type::Error || message.ty != Type::Str {
            return Err(deny("invalid Error constructor type"));
        }
        let TExpr::StrConst(offset, len) = &message.e else {
            return Err(deny("dynamic message evaluation not qualified"));
        };
        let end = (*offset as usize).checked_add(*len as usize)
            .ok_or_else(|| deny("literal bounds"))?;
        let bytes = self.data.get(*offset as usize..end).ok_or_else(|| deny("literal bounds"))?;
        if bytes.len() > MAX_MESSAGE || std::str::from_utf8(bytes).is_err() {
            return Err(deny("literal message capacity or UTF-8"));
        }
        self.claim(*message_tmp, Type::Str)?;
        self.claim(handle_tmp.index(), Type::Error)?;
        Ok((*offset, *len))
    }
    fn bind(&mut self, dest: u32, e: &TE) -> Result<(), Diagnostic> {
        if e.ty != Type::Error { return Err(deny("only Error owner bindings admitted")); }
        self.claim(dest, Type::Error)?;
        match &e.e {
            TExpr::ErrorNew { .. } => {
                let (offset, len) = self.literal(e)?;
                self.events.push(RootEvent::Allocate { slot: dest, offset, len });
            }
            TExpr::ErrorHandle(source) => {
                let source = source.index();
                self.live(source)?;
                self.active.retain(|s| *s != source);
                self.events.push(RootEvent::Transfer { source, dest });
            }
            _ => return Err(deny("unknown Error provenance")),
        }
        self.active.push(dest);
        Ok(())
    }
    fn observe(&self, e: &TE) -> Result<(), Diagnostic> {
        match (&e.e, e.ty) {
            (TExpr::ErrorMessage(s), Type::Str) => self.live(s.index()),
            (TExpr::ErrorSameIdentity(a, b), Type::Bool) => {
                self.live(a.index())?;
                self.live(b.index())
            }
            _ => Err(deny("unmodelled expression or implicit exit")),
        }
    }
}
pub fn derive(program: &TProgram) -> Result<Plan, Diagnostic> {
    if program.funcs.len() != 1 || program.main != 0 || program.task_main
        || !program.tasks.is_empty() || !program.generators.is_empty()
        || !program.actors.is_empty() || !program.globals.is_empty()
        || !program.imports.is_empty() || program.catch_depth {
        return Err(deny("closed synchronous single-function profile required"));
    }
    let f = &program.funcs[0];
    if !f.params.is_empty() || f.locals.len() > MAX_SLOTS || f.body.len() > MAX_STEPS
        || !matches!(f.ret, Type::Void | Type::Int | Type::Bool) {
        return Err(deny("frame or result outside profile"));
    }
    let mut b = Builder { f, data: &program.data, claimed: BTreeSet::new(),
        active: Vec::new(), events: Vec::new() };
    let (last, prefix) = f.body.split_last().ok_or_else(|| deny("missing explicit exit"))?;
    for stmt in prefix {
        match stmt {
            TStmt::Set(dest, e) => b.bind(*dest, e)?,
            TStmt::Expr(e) => b.observe(e)?,
            _ => return Err(deny("unsupported control-flow edge")),
        }
    }
    let exit = match last {
        TStmt::Return(None) if f.ret == Type::Void => Exit::Return,
        TStmt::Return(Some(e)) if e.ty == f.ret => match (&e.e, e.ty) {
            (TExpr::I64(_), Type::Int) | (TExpr::Bool(_), Type::Bool) => Exit::Return,
            (TExpr::ErrorSameIdentity(_, _), Type::Bool) => { b.observe(e)?; Exit::Return }
            _ => return Err(deny("return evaluation may escape or fail")),
        },
        TStmt::Throw(operand) => {
            let e = operand.as_expr();
            if e.ty != Type::Error { return Err(deny("non-nominal outgoing operand")); }
            match &e.e {
                TExpr::ErrorHandle(s) => {
                    let slot = s.index();
                    b.live(slot)?;
                    b.active.retain(|s| *s != slot);
                    Exit::ThrowRoot(slot)
                }
                _ => { let (offset, len) = b.literal(e)?; Exit::ThrowLiteral { offset, len } }
            }
        }
        TStmt::Raise(operand) => {
            let (offset, len) = b.literal(operand.as_expr())?;
            Exit::RaiseLiteral { offset, len }
        }
        _ => return Err(deny("missing or unsupported terminal edge")),
    };
    if b.events.is_empty() && matches!(exit, Exit::Return) {
        return Err(deny("no Error ownership events"));
    }
    b.active.reverse();
    Ok(Plan { events: b.events, exit, release: b.active })
}
