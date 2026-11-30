//! Report-only adapter for the exact scalar CFG projection emitted by the compiler.
//! No result grants permission to erase checks, admit a strict profile or
//! certify source/target correspondence. Loops, joins and calls are unsupported.
#[allow(dead_code)]
#[path = "gradual_interval_reference.rs"]
mod reference;

use reference::{Outcome, scalar_path::{Arithmetic, Compare, PathFacts, ValueId}};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Copy)]
pub(crate) enum Op {
    IntArgument,
    Int(i64),
    Bool,
    Arithmetic(Arithmetic, u32, u32),
    Compare(Compare, u32, u32),
    Call,
}
#[derive(Clone, Copy)]
pub(crate) enum Term {
    Return,
    Branch(u32, usize, usize),
    Jump,
}
#[derive(Default)]
pub(crate) struct Block {
    pub(crate) ops: Vec<(u32, Op)>,
    pub(crate) term: Option<Term>,
    pub(crate) has_params: bool,
}

pub(crate) use reference::scalar_path::{Arithmetic as Arith, Compare as Cmp};

#[derive(Debug)]
struct Candidate {
    block: usize,
    id: u32,
    left: u32,
    right: u32,
    kind: &'static str,
    result: Outcome,
}

fn analyze(blocks: &[Block]) -> Result<Vec<Candidate>, &'static str> {
    if blocks.is_empty() || blocks.len() > 128 { return Err("block_budget"); }
    // Never infer loop/phi or interprocedural guarantees from a partial walk.
    if blocks.iter().any(|b| b.has_params || matches!(b.term, None | Some(Term::Jump))) {
        return Err("loop_or_phi_or_missing_terminator");
    }
    if blocks.iter().any(|b| b.ops.iter().any(|(_, op)| matches!(op, Op::Call))) {
        return Err("opaque_call");
    }
    let mut pending = vec![(0usize, PathFacts::default(), BTreeMap::<u32, (Compare,u32,u32)>::new())];
    let mut visited = BTreeSet::new();
    let mut definitions = BTreeSet::new();
    let mut rows = Vec::new();
    while let Some((index, mut facts, mut comparisons)) = pending.pop() {
        let block = blocks.get(index).ok_or("invalid_edge")?;
        if !visited.insert(index) { return Err("join_or_cycle"); }
        for &(id, op) in &block.ops {
            if !definitions.insert(id) { return Err("duplicate_definition"); }
            let value = ValueId(id);
            match op {
                Op::IntArgument => facts.parameter(value).map_err(|_| "invalid_parameter")?,
                Op::Int(n) => facts.constant(value,n).map_err(|_| "invalid_constant")?,
                Op::Bool => {},
                Op::Call => return Err("opaque_call"),
                Op::Compare(c,a,b) => {
                    facts.interval(ValueId(a)).map_err(|_| "invalid_compare_operand")?;
                    facts.interval(ValueId(b)).map_err(|_| "invalid_compare_operand")?;
                    comparisons.insert(id,(c,a,b));
                },
                Op::Arithmetic(op,a,b) => {
                    let result = facts.checked_result(value,op,ValueId(a),ValueId(b))
                        .map_err(|_| "invalid_arithmetic_operand")?;
                    let kind = match op {
                        Arithmetic::Add => "CheckedAdd",
                        Arithmetic::Subtract => "CheckedSubtract",
                        Arithmetic::Multiply => "CheckedMultiply",
                        Arithmetic::Divide => "CheckedDivide",
                    };
                    if rows.len() >= 4096 { return Err("obligation_budget"); }
                    rows.push(Candidate { block:index,id,left:a,right:b,kind,result });
                },
            }
        }
        match block.term.ok_or("missing_terminator")? {
            Term::Return => {},
            Term::Jump => return Err("loop_or_phi_or_missing_terminator"),
            Term::Branch(cond,yes,no) => {
                if yes == no { return Err("duplicate_edge"); }
                for (taken,target) in [(false,no),(true,yes)] {
                    let refined = match comparisons.get(&cond) {
                        Some(&(cmp,a,b)) => facts.branch(ValueId(a),cmp,ValueId(b),taken)
                            // Contradictory model paths are not reachability certificates.
                            .map_err(|_| "unvalidated_contradiction")?,
                        None => facts.clone(),
                    };
                    pending.push((target,refined,comparisons.clone()));
                }
            },
        }
    }
    if visited.len()!=blocks.len() { return Err("incomplete_traversal"); }
    rows.sort_by_key(|r|(r.block,r.id));
    Ok(rows)
}

pub(crate) fn render(blocks: &[Block]) -> String {
    match analyze(blocks) {
        Err(reason) => format!(r#"{{"coverage":"unsupported","reason":"{reason}","obligations":[]}}"#),
        Ok(rows) => {
            let mut out=String::from(r#"{"coverage":"scalar_arithmetic_model_only","obligations":["#);
            for (i,r) in rows.iter().enumerate() {
                if i!=0 { out.push(','); }
                let status=match r.result {
                    Outcome::ModelSafe => "model_safe",
                    Outcome::Unknown => "unknown",
                    Outcome::Unsupported => "unsupported",
                };
                write!(out,r#"{{"block":"b{}","value":{},"op":"{}","left":{},"right":{},"result":"{}","disposition":"no_change_requested"}}"#,
                    r.block,r.id,r.kind,r.left,r.right,status).unwrap();
            }
            out.push_str("]}");
            out
        }
    }
}
