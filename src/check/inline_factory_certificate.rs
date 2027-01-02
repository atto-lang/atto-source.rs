//! Independent post-lowering audit of the existing bounded inline-factory pilot.
//! Derives conservative scalar-local lifetime facts from the *checked* IR.
//! Not a general borrow, ownership, physical stack placement or equivalence proof.
use super::{TExpr, TProgram, TStmt, TE};
use crate::ast::{BinOp, Type};

const MAX_LOCALS: usize = 128;
const MAX_PARAMS: usize = 17;
const MAX_DEPTH: usize = 128;
const MAX_VISITS: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScalarCapture {
    pub slot: u32,
    /// Normal-flow definition statement, after successful initializer evaluation.
    pub defined_at: usize,
    /// Syntactic may-read count in the terminal expression, including branches.
    pub may_reads: usize,
    /// Conservative end: the scalar activation returns (or traps).
    /// No earlier release or physical stack reuse is authorized.
    pub live_through_statement: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScalarFactoryCertificate {
    pub main: u32,
    pub helper: u32,
    pub captures: Vec<ScalarCapture>,
    pub may_call_sites: usize,
}

enum Mode<'a> {
    Closed,
    Helper(usize),
    Terminal { helper: u32, params: usize, captures: &'a mut [ScalarCapture], calls: &'a mut usize },
}

fn walk(e: &TE, mode: &mut Mode<'_>, depth: usize, fuel: &mut usize) -> Option<()> {
    if depth >= MAX_DEPTH || !matches!(e.ty, Type::Int | Type::Bool) { return None; }
    *fuel = fuel.checked_sub(1)?;
    match &e.e {
        TExpr::I64(_) if e.ty == Type::Int => Some(()),
        TExpr::Bool(_) if e.ty == Type::Bool => Some(()),
        TExpr::Local(slot) => match mode {
            Mode::Helper(params) if (*slot as usize) < *params && e.ty == Type::Int => Some(()),
            _ => None,
        },
        TExpr::Neg(x) if e.ty == Type::Int && x.ty == Type::Int => walk(x, mode, depth + 1, fuel),
        TExpr::Not(x) if e.ty == Type::Bool && x.ty == Type::Bool => walk(x, mode, depth + 1, fuel),
        TExpr::Bin(op, l, r) => {
            let valid = match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div |
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor |
                BinOp::Shl | BinOp::LShr | BinOp::AShr =>
                    l.ty == Type::Int && r.ty == Type::Int && e.ty == Type::Int,
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge =>
                    l.ty == Type::Int && r.ty == Type::Int && e.ty == Type::Bool,
                BinOp::Eq | BinOp::Ne => l.ty == r.ty && e.ty == Type::Bool,
                BinOp::And | BinOp::Or | BinOp::Xor =>
                    l.ty == Type::Bool && r.ty == Type::Bool && e.ty == Type::Bool,
            };
            if !valid { return None; }
            walk(l, mode, depth + 1, fuel)?;
            walk(r, mode, depth + 1, fuel)
        }
        TExpr::Ternary(c, y, n) => {
            if c.ty != Type::Bool || y.ty != e.ty || n.ty != e.ty { return None; }
            walk(c, mode, depth + 1, fuel)?;
            walk(y, mode, depth + 1, fuel)?;
            walk(n, mode, depth + 1, fuel)
        }
        TExpr::Call(target, args) => {
            // Calls may occur only in the main terminal expression, target the
            // private scalar helper and pass captured locals as i64 values.
            // The last actual expression may itself contain nested calls.
            {
                let Mode::Terminal { helper, params, captures, calls } = mode else { return None; };
                if target != helper || args.len() != *params || e.ty != Type::Int { return None; }
                *fuel = fuel.checked_sub(args.len().checked_sub(1)?)?;
                **calls = calls.checked_add(1)?;
                for a in &args[..args.len()-1] {
                    if a.ty != Type::Int { return None; }
                    let TExpr::Local(slot) = &a.e else { return None; };
                    let capture = captures.get_mut(*slot as usize)?;
                    capture.may_reads = capture.may_reads.checked_add(1)?;
                }
            }
            let actual = args.last()?;
            if actual.ty != Type::Int { return None; }
            walk(actual, mode, depth + 1, fuel)
        }
        _ => None, // Any memory, identity, import, builtin or unmodelled effect.
    }
}

/// Derive a certificate from the exact candidate TProgram, never source hints.
/// Unknown typed forms fail closed; the caller may fall back to ordinary checking.
pub fn derive(p: &TProgram) -> Option<ScalarFactoryCertificate> {
    if p.funcs.len() != 2 || p.heap || p.strings || p.task_main ||
        p.guest_eh || p.raise_tag || p.catch_depth ||
        !p.imports.is_empty() || !p.globals.is_empty() || !p.actors.is_empty() ||
        !p.generators.is_empty() || !p.tasks.is_empty() || !p.data.is_empty() {
        return None;
    }
    let main_index = p.main as usize;
    let main = p.funcs.get(main_index)?;
    let helper_index = 1usize.checked_sub(main_index)?;
    let helper = p.funcs.get(helper_index)?;
    if main.name != "main" || helper.name != "$atto_inline_return_call" ||
        main.ret != Type::Int || helper.ret != Type::Int || !main.params.is_empty() ||
        main.locals.is_empty() || main.locals.len() > MAX_LOCALS ||
        main.locals.iter().any(|t| *t != Type::Int) ||
        helper.params.len() < 2 || helper.params.len() > MAX_PARAMS ||
        helper.params.iter().any(|t| *t != Type::Int) || !helper.locals.is_empty() {
        return None;
    }
    let mut fuel = MAX_VISITS;
    let [TStmt::Return(Some(helper_result))] = helper.body.as_slice() else { return None; };
    if helper_result.ty != Type::Int { return None; }
    walk(helper_result, &mut Mode::Helper(helper.params.len()), 0, &mut fuel)?;

    let (last, sets) = main.body.split_last()?;
    if sets.len() != main.locals.len() { return None; }
    let mut captures: Vec<Option<ScalarCapture>> = vec![None; main.locals.len()];
    for (point, stmt) in sets.iter().enumerate() {
        let TStmt::Set(slot, value) = stmt else { return None; };
        if value.ty != Type::Int { return None; }
        walk(value, &mut Mode::Closed, 0, &mut fuel)?;
        let place = captures.get_mut(*slot as usize)?;
        if place.is_some() { return None; }
        *place = Some(ScalarCapture { slot:*slot, defined_at:point, may_reads:0,
            live_through_statement:sets.len() });
    }
    let mut captures: Vec<ScalarCapture> = captures.into_iter().collect::<Option<_>>()?;
    let TStmt::Return(Some(result)) = last else { return None; };
    if result.ty != Type::Int { return None; }
    let mut calls = 0usize;
    walk(result, &mut Mode::Terminal { helper:helper_index as u32,
        params:helper.params.len(), captures:&mut captures, calls:&mut calls }, 0, &mut fuel)?;
    Some(ScalarFactoryCertificate { main:p.main, helper:helper_index as u32,
        captures, may_call_sites:calls })
}

/// Recompute all facts from the supplied checked IR; no external claim is trusted.
pub fn verify(p: &TProgram, claimed: &ScalarFactoryCertificate) -> bool {
    derive(p).as_ref() == Some(claimed)
}
