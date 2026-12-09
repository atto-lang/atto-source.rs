//! Bounded, phi-aware scalar SSA liveness. Metadata only.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateSsaLiveness {
    /// Dense bit positions in every mask are indices into this sorted vector.
    pub values: Vec<u32>,
    /// Live before the block's phi definitions (not predecessor phi operands).
    pub live_in: Vec<u128>,
    /// Union of live-on-edge sets, excluding terminator-only uses.
    pub live_out: Vec<u128>,
    /// After phi definitions, before each ordinary definition and terminator.
    /// Length for block b is b.defs.len() + 1.
    pub before: Vec<Vec<u128>>,
    /// Each edge includes all incoming phi operands; even dead phi copies
    /// are still emitted by the current lowering.
    pub edges: BTreeMap<(usize, usize), u128>,
}

fn solve(
    successors: &[Vec<(usize, u128)>], uses: &[u128], defs: &[u128], value_count: usize,
) -> Option<(Vec<u128>, Vec<u128>)> {
    let n = successors.len();
    let mut incoming = vec![0u128; n];
    let mut outgoing = vec![0u128; n];
    // Starting at bottom, each nonstable sweep grows at least one in-bit.
    // Out sets are computed from in sets; a stable in sweep refreshes all out sets.
    let sweeps = n.checked_mul(value_count)?.checked_add(1)?;
    for _ in 0..sweeps {
        let mut changed = false;
        for b in (0..n).rev() {
            let out = successors[b].iter().fold(0u128, |acc, &(s, phi)| acc | incoming[s] | phi);
            let new = uses[b] | (out & !defs[b]);
            changed |= new != incoming[b];
            incoming[b] = new;
            outgoing[b] = out;
        }
        if !changed {
            return Some((incoming, outgoing));
        }
    }
    None
}

/// Verify typed SSA first. v1 admits at most 128 distinct values, independent
/// of their numeric IDs. No physical allocation, dead-code removal or
/// exceptional/suspending control flow claim.
pub fn candidate_ssa_liveness(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
) -> R<CandidateSsaLiveness> {
    let bad = || Diagnostic::new(Pos::default(), "E_SOURCE_LIMIT", "candidate SSA liveness resource limit");
    // Bound input size before the existing verifier allocates definition maps.
    let mut count = 0usize;
    for b in blocks.iter().take(129) {
        count = count.checked_add(b.defs.len()).and_then(|v| v.checked_add(b.phis.len())).ok_or_else(bad)?;
        if count > 128 { return Err(bad()); }
    }
    verify_candidate_ssa(blocks, return_kind)?;
    let mut values = blocks.iter().flat_map(|b| {
        b.phis.iter().map(|p| p.result).chain(b.defs.iter().map(|d| d.result))
    }).collect::<Vec<_>>();
    values.sort_unstable();
    let bit = |id: u32| -> u128 {
        // Verification established that every operand has exactly one definition.
        1u128 << values.binary_search(&id).expect("verified SSA value")
    };
    let n = blocks.len();
    let mut uses = vec![0u128; n];
    let mut defs = vec![0u128; n];
    let mut edge_phi = BTreeMap::<(usize,usize),u128>::new();
    let mut successors = vec![Vec::new(); n];
    let exit_uses = |exit: CandidateSsaExit| match exit {
        CandidateSsaExit::Return(v) => bit(v),
        CandidateSsaExit::Branch { condition, .. } => bit(condition),
        CandidateSsaExit::Goto(_) => 0,
    };
    for (i, b) in blocks.iter().enumerate() {
        for p in &b.phis {
            defs[i] |= bit(p.result);
            for &(pred, value) in &p.incoming {
                *edge_phi.entry((pred,i)).or_default() |= bit(value);
            }
        }
        for d in &b.defs {
            if let CandidateSsaExpr::Copy { source, .. } = d.expr {
                uses[i] |= bit(source) & !defs[i];
            }
            defs[i] |= bit(d.result);
        }
        uses[i] |= exit_uses(b.exit) & !defs[i];
    }
    for (i, b) in blocks.iter().enumerate() {
        let next = match b.exit {
            CandidateSsaExit::Return(_) => vec![],
            CandidateSsaExit::Goto(t) => vec![t],
            CandidateSsaExit::Branch { yes, no, .. } => vec![yes,no],
        };
        for t in next {
            successors[i].push((t, edge_phi.get(&(i,t)).copied().unwrap_or(0)));
        }
    }
    let (live_in, live_out) = solve(&successors, &uses, &defs, values.len()).ok_or_else(bad)?;
    let mut before = Vec::with_capacity(n);
    let mut edges = BTreeMap::new();
    for (i,b) in blocks.iter().enumerate() {
        for &(t,phi) in &successors[i] {
            edges.insert((i,t), live_in[t] | phi);
        }
        let mut points = vec![0u128; b.defs.len()+1];
        let mut live = live_out[i] | exit_uses(b.exit);
        points[b.defs.len()] = live;
        for (j,d) in b.defs.iter().enumerate().rev() {
            live &= !bit(d.result);
            if let CandidateSsaExpr::Copy { source, .. } = d.expr {
                live |= bit(source);
            }
            points[j] = live;
        }
        before.push(points);
    }
    Ok(CandidateSsaLiveness { values, live_in, live_out, before, edges })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Per-value graph reachability, independent of the bitset fixed point:
    // a use must be reachable before a definition, including edge uses.
    fn oracle(succ: &[Vec<(usize,u128)>], uses: &[u128], defs: &[u128], start: usize, bit: u128) -> bool {
        let mut todo = vec![start];
        let mut visited = vec![false; succ.len()];
        while let Some(b) = todo.pop() {
            if visited[b] { continue; }
            visited[b] = true;
            if uses[b] & bit != 0 { return true; }
            if defs[b] & bit != 0 { continue; }
            for &(t, phi) in &succ[b] {
                if phi & bit != 0 { return true; }
                todo.push(t);
            }
        }
        false
    }

    #[test]
    fn exhaustive_three_block_dataflow() {
        // All optional directed edges, including loops, each with absent,
        // empty or one phi operand. All block-use and kill combinations.
        for mut encoding in 0usize..3usize.pow(9) {
            let mut succ = vec![Vec::new();3];
            for b in 0..3 {
                for t in 0..3 {
                    let edge = encoding % 3;
                    encoding /= 3;
                    if edge != 0 { succ[b].push((t, if edge == 2 {1} else {0})); }
                }
            }
            for masks in 0usize..64 {
                let uses = (0..3).map(|i| ((masks>>i)&1) as u128).collect::<Vec<_>>();
                let defs = (0..3).map(|i| ((masks>>(i+3))&1) as u128).collect::<Vec<_>>();
                let (ins, outs) = solve(&succ,&uses,&defs,1).unwrap();
                for b in 0..3 {
                    assert_eq!(ins[b]!=0,oracle(&succ,&uses,&defs,b,1));
                    let expected = succ[b].iter().any(|&(t,p)| p!=0 || oracle(&succ,&uses,&defs,t,1));
                    assert_eq!(outs[b]!=0,expected);
                }
            }
        }
    }

    #[test]
    fn diamond_edges_are_not_conflated() {
        use CandidateSsaExit::*;
        use CandidateSsaExpr::*;
        let blocks = vec![
            CandidateSsaBlock { phis:vec![],defs:vec![
                CandidateSsaDef {result:10,expr:Bool(true)},
                CandidateSsaDef {result:20,expr:Int(1)},
                CandidateSsaDef {result:30,expr:Int(2)},
            ],exit:Branch{condition:10,yes:1,no:2}},
            CandidateSsaBlock {phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock {phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock {phis:vec![CandidateSsaPhi{result:40,kind:CandidateScalarKind::Int,incoming:vec![(1,20),(2,30)]}],defs:vec![],exit:Return(40)},
        ];
        let plan = candidate_ssa_liveness(&blocks,CandidateScalarKind::Int).unwrap();
        assert_eq!(plan.values,vec![10,20,30,40]);
        assert_eq!(plan.edges[&(0,1)],2);
        assert_eq!(plan.edges[&(0,2)],4);
        assert_eq!(plan.live_out[0],6);
        assert_eq!(plan.before[0][3],7);
        assert_eq!(plan.live_in[3],0);
        assert_eq!(plan.before[3][0],8);
        let mut malformed=blocks.clone();
        malformed[3].phis[0].incoming.pop();
        assert!(candidate_ssa_liveness(&malformed,CandidateScalarKind::Int).is_err());
    }

    #[test]
    fn loop_phi_copies_and_terminator_liveness() {
        use CandidateSsaExit::*;
        use CandidateSsaExpr::*;
        let blocks=vec![
            CandidateSsaBlock {phis:vec![],defs:vec![
                CandidateSsaDef{result:10,expr:Bool(true)},
                CandidateSsaDef{result:20,expr:Int(1)},
                CandidateSsaDef{result:30,expr:Int(2)},
            ],exit:Goto(1)},
            CandidateSsaBlock {phis:vec![
                CandidateSsaPhi{result:40,kind:CandidateScalarKind::Bool,incoming:vec![(0,10),(1,50)]},
                CandidateSsaPhi{result:60,kind:CandidateScalarKind::Int,incoming:vec![(0,20),(1,70)]},
                CandidateSsaPhi{result:70,kind:CandidateScalarKind::Int,incoming:vec![(0,30),(1,60)]},
            ],defs:vec![CandidateSsaDef{result:50,expr:Bool(false)}],exit:Branch{condition:40,yes:1,no:2}},
            CandidateSsaBlock {phis:vec![],defs:vec![],exit:Return(60)},
        ];
        let plan=candidate_ssa_liveness(&blocks,CandidateScalarKind::Int).unwrap();
        assert_eq!(plan.values,vec![10,20,30,40,50,60,70]);
        assert_eq!(plan.live_in,vec![0,0,32]);
        assert_eq!(plan.live_out,vec![7,112,0]);
        assert_eq!(plan.before,vec![vec![0,1,3,7],vec![104,120],vec![32]]);
        assert_eq!(plan.edges[&(0,1)],7);
        assert_eq!(plan.edges[&(1,1)],112);
        assert_eq!(plan.edges[&(1,2)],32);
    }

    #[test]
    fn dead_phi_sources_remain_live_until_copy_elimination() {
        use CandidateSsaExit::*;
        use CandidateSsaExpr::*;
        let blocks=vec![
            CandidateSsaBlock {phis:vec![],defs:vec![
                CandidateSsaDef{result:1,expr:Bool(false)},
                CandidateSsaDef{result:2,expr:Int(17)},
                CandidateSsaDef{result:3,expr:Int(23)},
                CandidateSsaDef{result:4,expr:Int(99)},
            ],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:5,kind:CandidateScalarKind::Int,incoming:vec![(1,2),(2,3)]}],defs:vec![],exit:Return(4)},
        ];
        let plan=candidate_ssa_liveness(&blocks,CandidateScalarKind::Int).unwrap();
        assert_eq!(plan.live_in,vec![0,10,12,8]);
        assert_eq!(plan.live_out,vec![14,10,12,0]);
        assert_eq!(plan.before,vec![vec![0,1,3,7,15],vec![10],vec![12],vec![8]]);
        assert_eq!(plan.edges[&(0,1)],10);
        assert_eq!(plan.edges[&(0,2)],12);
        assert_eq!(plan.edges[&(1,3)],10);
        assert_eq!(plan.edges[&(2,3)],12);
    }

    #[test]
    fn sparse_ids_capacity_and_copy_use() {
        let mut defs=(0..127u32).map(|i| CandidateSsaDef{result:i*1000,expr:CandidateSsaExpr::Int(i as i64)}).collect::<Vec<_>>();
        defs.push(CandidateSsaDef{result:u32::MAX,expr:CandidateSsaExpr::Copy{source:0,kind:CandidateScalarKind::Int}});
        let mut blocks=vec![CandidateSsaBlock{phis:vec![],defs,exit:CandidateSsaExit::Return(u32::MAX)}];
        let p=candidate_ssa_liveness(&blocks,CandidateScalarKind::Int).unwrap();
        assert_eq!(p.values.len(),128);
        assert_eq!(p.values[127],u32::MAX);
        assert_eq!(p.before[0][127],1);
        assert_eq!(p.before[0][128],1u128<<127);
        blocks[0].defs.push(CandidateSsaDef{result:1,expr:CandidateSsaExpr::Int(0)});
        assert!(candidate_ssa_liveness(&blocks,CandidateScalarKind::Int).is_err());
    }
}
