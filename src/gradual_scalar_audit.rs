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
    let mut pending = vec![(0usize, PathFacts::default(), BTreeMap::<u32, (Compare,u32,u32)>::new(), BTreeSet::<u32>::new())];
    let mut visited = BTreeSet::new();
    let mut definitions = BTreeSet::new();
    let mut rows = Vec::new();
    while let Some((index, mut facts, mut comparisons, mut booleans)) = pending.pop() {
        let block = blocks.get(index).ok_or("invalid_edge")?;
        if !visited.insert(index) { return Err("join_or_cycle"); }
        for &(id, op) in &block.ops {
            if !definitions.insert(id) { return Err("duplicate_definition"); }
            let value = ValueId(id);
            match op {
                Op::IntArgument => facts.parameter(value).map_err(|_| "invalid_parameter")?,
                Op::Int(n) => facts.constant(value,n).map_err(|_| "invalid_constant")?,
                Op::Bool => { booleans.insert(id); },
                Op::Call => return Err("opaque_call"),
                Op::Compare(c,a,b) => {
                    facts.interval(ValueId(a)).map_err(|_| "invalid_compare_operand")?;
                    facts.interval(ValueId(b)).map_err(|_| "invalid_compare_operand")?;
                    comparisons.insert(id,(c,a,b));
                    booleans.insert(id);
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
                if !booleans.contains(&cond) { return Err("undefined_boolean_condition"); }
                for (taken,target) in [(false,no),(true,yes)] {
                    let refined = match comparisons.get(&cond) {
                        Some(&(cmp,a,b)) => {
                            // Symmetric singleton refinement: 0 < b and b > 0
                            // must give identical facts. Keep the same reference
                            // and conservatively reject contradictory paths.
                            let swapped = match cmp {
                                Compare::Lt => Compare::Gt,
                                Compare::Le => Compare::Ge,
                                Compare::Gt => Compare::Lt,
                                Compare::Ge => Compare::Le,
                                Compare::Eq => Compare::Eq,
                                Compare::Ne => Compare::Ne,
                            };
                            facts.relational_branch(ValueId(a), cmp, ValueId(b), taken)
                                .and_then(|f| f.branch(ValueId(b), swapped, ValueId(a), taken))
                                .map_err(|error| match error {
                                    reference::scalar_path::FactError::Budget => "relational_fact_budget",
                                    _ => "unvalidated_contradiction",
                                })?
                        },
                        None => facts.clone(),
                    };
                    pending.push((target,refined,comparisons.clone(),booleans.clone()));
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

#[cfg(test)]
mod tests {
    use super::*;
    fn block(ops:Vec<(u32,Op)>,term:Term)->Block {
        Block { ops, term:Some(term), has_params:false }
    }

    #[test]
    fn undefined_branch_condition_and_missing_operand_are_not_evidence() {
        let bad=vec![block(vec![],Term::Branch(1,1,2)),block(vec![],Term::Return),block(vec![],Term::Return)];
        assert_eq!(analyze(&bad).unwrap_err(),"undefined_boolean_condition");
        let bad=vec![block(vec![(0,Op::Arithmetic(Arith::Divide,1,2))],Term::Return)];
        assert_eq!(analyze(&bad).unwrap_err(),"invalid_arithmetic_operand");
    }

    #[test]
    fn reject_join_loop_and_duplicate_ssa_definition() {
        let bad=vec![block(vec![],Term::Jump)];
        assert_eq!(analyze(&bad).unwrap_err(),"loop_or_phi_or_missing_terminator");
        let bad=vec![block(vec![(0,Op::Bool),(0,Op::Int(1))],Term::Return)];
        assert_eq!(analyze(&bad).unwrap_err(),"duplicate_definition");
        let bad=vec![block(vec![(0,Op::Bool)],Term::Branch(0,1,2)),
            block(vec![],Term::Branch(0,2,3)),block(vec![],Term::Return),block(vec![],Term::Return)];
        assert_eq!(analyze(&bad).unwrap_err(),"join_or_cycle");
    }

    #[test]
    fn contradiction_is_not_a_vacuous_proof() {
        let bad=vec![block(vec![(0,Op::IntArgument),(1,Op::Int(i64::MIN)),
            (2,Op::Compare(Cmp::Lt,0,1))],Term::Branch(2,1,2)),
            block(vec![],Term::Return),block(vec![],Term::Return)];
        assert_eq!(analyze(&bad).unwrap_err(),"unvalidated_contradiction");
        assert!(render(&bad).contains(r#""obligations":[]"#));
    }

    #[test]
    fn profiling_guard_division_is_local_but_product_requires_relational_evidence() {
        // Synthetic typed CFG adapter fixture, not a compiled Atto guest.
        // x >= 0, d >= 1 and d <= 65536 dominate only block 5.
        // The quotient is safe; interval-only propagation cannot prove q*d.
        let blocks = vec![
            block(vec![(0,Op::IntArgument),(1,Op::IntArgument),
                (2,Op::Int(0)),(3,Op::Int(1)),(4,Op::Int(65536)),
                (5,Op::Compare(Cmp::Ge,0,2))],Term::Branch(5,1,2)),
            block(vec![(6,Op::Compare(Cmp::Ge,1,3))],Term::Branch(6,3,4)),
            block(vec![(7,Op::Arithmetic(Arith::Divide,0,1))],Term::Return),
            block(vec![(8,Op::Compare(Cmp::Le,1,4))],Term::Branch(8,5,6)),
            block(vec![(9,Op::Arithmetic(Arith::Divide,0,1))],Term::Return),
            block(vec![(10,Op::Arithmetic(Arith::Divide,0,1)),
                (11,Op::Arithmetic(Arith::Multiply,10,1))],Term::Return),
            block(vec![],Term::Return),
        ];
        let rows=analyze(&blocks).unwrap();
        assert_eq!(rows.len(),4);
        assert_eq!((rows[0].block, rows[0].result),(2,Outcome::Unknown));
        assert_eq!((rows[1].block, rows[1].result),(4,Outcome::Unknown));
        assert_eq!((rows[2].block, rows[2].result),(5,Outcome::ModelSafe));
        assert_eq!((rows[3].block, rows[3].result),(5,Outcome::Unknown));
        assert_eq!(render(&blocks).matches(r#""disposition":"no_change_requested""#).count(),4);
    }

    #[test]
    fn reversed_constant_guard_preserves_division_candidate() {
        // The dynamic divide is a synthetic model operation; the ordinary
        // guest compiler still rejects unsupported dynamic division.
        for (cmp,left,right) in [(Cmp::Gt,1,2),(Cmp::Lt,2,1)] {
            let blocks=vec![
                block(vec![(0,Op::IntArgument),(1,Op::IntArgument),(2,Op::Int(0)),
                    (3,Op::Compare(cmp,left,right))],Term::Branch(3,1,2)),
                block(vec![(4,Op::Arithmetic(Arith::Divide,0,1))],Term::Return),
                block(vec![(5,Op::Arithmetic(Arith::Divide,0,1))],Term::Return),
            ];
            let rows=analyze(&blocks).unwrap();
            assert_eq!(rows.len(),2);
            assert_eq!(rows[0].result,Outcome::ModelSafe);
            assert_eq!(rows[1].result,Outcome::Unknown);
        }
    }

    #[test]
    fn profiling_guard_cannot_authorize_a_different_ssa_divisor() {
        let blocks=vec![
            block(vec![(0,Op::IntArgument),(1,Op::IntArgument),(2,Op::Int(0)),
                (3,Op::Compare(Cmp::Gt,1,2))],Term::Branch(3,1,2)),
            block(vec![(4,Op::Int(0)),(5,Op::Arithmetic(Arith::Divide,0,4)),
                (6,Op::Arithmetic(Arith::Divide,0,1))],Term::Return),
            block(vec![],Term::Return),
        ];
        let rows=analyze(&blocks).unwrap();
        assert_eq!(rows.len(),2);
        assert_eq!(rows[0].result,Outcome::Unknown);
        assert_eq!(rows[1].result,Outcome::ModelSafe);
    }
}

