//! Logical settlement instructions for the restricted unary protocol CFG.
//! This is not executable production MIR. Neither cancellation classification
//! nor owner abort authorizes physical resource release or actor retirement.
use crate::protocol_unary_cfg_v1::{self, Block, Cfg};
use crate::protocol_unary_plan_v1::{Failure, Obligation, Plan};
use std::collections::{BTreeMap, BTreeSet};

const MAX_INSTRUCTIONS: usize = 65_536;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Instruction {
    AbortOwner { site: usize, binding: String },
    // The runtime must retain the actual cancellation classification;
    // it must not synthesize NotAdmitted from the source failure kind.
    CancelPending { site: usize, binding: String },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    pub block: usize,
    pub source: usize,
    pub outcome: Failure,
    pub instructions: Vec<Instruction>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub exits: Vec<Exit>,
}

/// Lower every verified terminal failure exit to logical settlement
/// instructions. The order is deterministic but not a physical drop order.
pub fn lower(plan: &Plan, cfg: &Cfg) -> Result<Program, &'static str> {
    protocol_unary_cfg_v1::verify(plan, cfg)?;
    let mut exits = Vec::new();
    let mut total = 0usize;
    for (block, b) in cfg.blocks.iter().enumerate() {
        if let Block::Failure { source, outcome, obligations } = b {
            total = total.checked_add(obligations.len()).ok_or("instruction budget")?;
            if total > MAX_INSTRUCTIONS { return Err("instruction budget"); }
            let instructions = obligations.iter().map(|o| match o {
                Obligation::Owner { site, binding } =>
                    Instruction::AbortOwner { site: *site, binding: binding.clone() },
                Obligation::Pending { site, binding } =>
                    Instruction::CancelPending { site: *site, binding: binding.clone() },
            }).collect();
            exits.push(Exit { block, source: *source, outcome: *outcome, instructions });
        }
    }
    let program = Program { exits };
    verify(plan, cfg, &program)?;
    Ok(program)
}

/// Independently consume an authority map, not a regenerated instruction
/// sequence. All verified failure blocks must be covered exactly once.
/// Independent logical settlement instructions may be reordered.
pub fn verify(plan: &Plan, cfg: &Cfg, program: &Program) -> Result<(), &'static str> {
    protocol_unary_cfg_v1::verify(plan, cfg)?;
    let expected = cfg.blocks.iter().filter(|b| matches!(b, Block::Failure { .. })).count();
    if program.exits.len() != expected { return Err("failure coverage"); }
    let mut visited = BTreeSet::new();
    let mut total = 0usize;
    for exit in &program.exits {
        if !visited.insert(exit.block) { return Err("duplicate exit"); }
        let Some(Block::Failure { source, outcome, obligations }) = cfg.blocks.get(exit.block)
            else { return Err("not a failure exit"); };
        if exit.source != *source || exit.outcome != *outcome { return Err("exit provenance"); }
        total = total.checked_add(exit.instructions.len()).ok_or("instruction budget")?;
        if total > MAX_INSTRUCTIONS || exit.instructions.len() != obligations.len() {
            return Err("instruction coverage or budget");
        }
        let mut remaining = BTreeMap::new();
        for o in obligations {
            let site = match o {
                Obligation::Owner { site, .. } | Obligation::Pending { site, .. } => *site,
            };
            if remaining.insert(site, o).is_some() { return Err("duplicate source authority"); }
        }
        for instruction in &exit.instructions {
            let (site, binding, pending) = match instruction {
                Instruction::AbortOwner { site, binding } => (*site, binding, false),
                Instruction::CancelPending { site, binding } => (*site, binding, true),
            };
            match remaining.remove(&site) {
                Some(Obligation::Owner { binding: expected, .. }) if !pending && binding == expected => {}
                Some(Obligation::Pending { binding: expected, .. }) if pending && binding == expected => {}
                _ => return Err("wrong or already consumed authority"),
            }
        }
        if !remaining.is_empty() { return Err("unsettled authority"); }
    }
    Ok(())
}
