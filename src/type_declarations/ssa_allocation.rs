//! Conservative scalar SSA interference and abstract register assignment.
//! This is a certificate for disjoint abstract cells, NOT native registers,
//! stack layout, or a scheduled physical parallel-copy program.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateCell {
    Integer(u8),
    Float(u8),
    Spill(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateInterference {
    pub values: Vec<u32>,
    /// Symmetric adjacency masks indexed by sorted values, no self bits.
    pub neighbors: Vec<u128>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateAllocation {
    pub values: Vec<u32>,
    pub cells: Vec<CandidateCell>,
}

fn reject(code: &'static str) -> Diagnostic {
    Diagnostic::new(Pos::default(), code, "candidate scalar allocation rejected")
}

fn bit(values: &[u32], id: u32) -> u128 {
    1u128 << values.binary_search(&id).expect("verified SSA definition")
}

fn indices(mut mask: u128) -> impl Iterator<Item=usize> {
    std::iter::from_fn(move || {
        if mask == 0 { return None; }
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(i)
    })
}

fn kinds(blocks: &[CandidateSsaBlock], values: &[u32]) -> Vec<CandidateScalarKind> {
    let mut out = vec![CandidateScalarKind::Int; values.len()];
    for b in blocks {
        for p in &b.phis {
            out[values.binary_search(&p.result).expect("verified phi")] = p.kind;
        }
        for d in &b.defs {
            out[values.binary_search(&d.result).expect("verified def")] = match d.expr {
                CandidateSsaExpr::Bool(_) => CandidateScalarKind::Bool,
                CandidateSsaExpr::Int(_) => CandidateScalarKind::Int,
                CandidateSsaExpr::FloatBits(_) => CandidateScalarKind::Float,
                CandidateSsaExpr::Copy{kind,..} => kind,
            };
        }
    }
    out
}

pub fn candidate_ssa_interference(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
) -> R<CandidateInterference> {
    let l = candidate_ssa_liveness(blocks, return_kind)?;
    let mut neighbors = vec![0u128; l.values.len()];
    let mut clique = |mask: u128| {
        for i in indices(mask) { neighbors[i] |= mask & !(1u128 << i); }
    };
    for (i,b) in blocks.iter().enumerate() {
        clique(l.live_in[i]);
        clique(l.live_out[i]);
        for &point in &l.before[i] { clique(point); }
        // Phi destinations are simultaneous writes even when dead. Include
        // all of them and all surviving values after the phi bundle.
        let phi_writes = b.phis.iter().fold(0u128, |m,p| m | bit(&l.values,p.result));
        clique(l.before[i][0] | phi_writes);
        // A dead ordinary result still clobbers its assigned cell.
        for (j,d) in b.defs.iter().enumerate() {
            clique(l.before[i][j+1] | bit(&l.values,d.result));
        }
    }
    for &mask in l.edges.values() { clique(mask); }
    Ok(CandidateInterference { values:l.values, neighbors })
}

/// Recompute liveness from the original admitted SSA. Check point sets and
/// writes directly, without trusting an interference graph or allocator.
/// Register banks are disjoint. A shared spill must have one scalar kind,
/// and the independently recomputed live/write sets must never overlap.
pub fn verify_candidate_allocation(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
    a: &CandidateAllocation,
) -> R<()> {
    if integer_cap > 128 || float_cap > 128 || spill_cap > 128 {
        return Err(reject("E_SOURCE_LIMIT"));
    }
    let l = candidate_ssa_liveness(blocks, return_kind)?;
    if a.values != l.values || a.cells.len() != l.values.len() {
        return Err(reject("E_UNSUPPORTED"));
    }
    let mut spills = BTreeMap::new();
    for (&c,k) in a.cells.iter().zip(kinds(blocks,&l.values)) {
        match c {
            CandidateCell::Integer(r) if k != CandidateScalarKind::Float && (r as usize) < integer_cap => {},
            CandidateCell::Float(r) if k == CandidateScalarKind::Float && (r as usize) < float_cap => {},
            CandidateCell::Spill(s) if (s as usize) < spill_cap => {
                if let Some(old)=spills.insert(s,k) {
                    if old!=k {return Err(reject("E_UNSUPPORTED"));}
                }
            },
            _ => return Err(reject("E_UNSUPPORTED")),
        }
    }
    let unique = |mask: u128| -> R<()> {
        let mut ints=0u128;
        let mut floats=0u128;
        let mut slots=0u128;
        for i in indices(mask) {
            let (bank,r) = match a.cells[i] {
                CandidateCell::Integer(r) => (&mut ints,r),
                CandidateCell::Float(r) => (&mut floats,r),
                CandidateCell::Spill(r) => (&mut slots,r),
            };
            let m=1u128<<r;
            if *bank & m != 0 { return Err(reject("E_UNSUPPORTED")); }
            *bank |= m;
        }
        Ok(())
    };
    for (i,b) in blocks.iter().enumerate() {
        unique(l.live_in[i])?;
        unique(l.live_out[i])?;
        for &point in &l.before[i] { unique(point)?; }
        let mut simultaneous=l.before[i][0];
        for p in &b.phis { simultaneous |= bit(&l.values,p.result); }
        unique(simultaneous)?;
        for (j,d) in b.defs.iter().enumerate() {
            unique(l.before[i][j+1] | bit(&l.values,d.result))?;
        }
    }
    for &m in l.edges.values() { unique(m)?; }
    Ok(())
}

/// Deterministic degree-ordered greedy coloring; no coalescing or splitting.
/// Unique abstract spills avoid any unverified stack-slot reuse.
pub fn candidate_allocate_ssa(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
) -> R<CandidateAllocation> {
    allocate_ssa(blocks,return_kind,integer_cap,float_cap,spill_cap,false)
}

/// Opt-in same-kind spill reuse. No cross-kind aliasing or lifetime splitting.
pub fn candidate_allocate_ssa_reusing_spills(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
) -> R<CandidateAllocation> {
    allocate_ssa(blocks,return_kind,integer_cap,float_cap,spill_cap,true)
}

fn allocate_ssa(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize, reuse:bool,
) -> R<CandidateAllocation> {
    if integer_cap > 128 || float_cap > 128 || spill_cap > 128 {
        return Err(reject("E_SOURCE_LIMIT"));
    }
    let g = candidate_ssa_interference(blocks, return_kind)?;
    let ks = kinds(blocks,&g.values);
    let mut order=(0..g.values.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| (std::cmp::Reverse(g.neighbors[i].count_ones()),i));
    let mut assigned=vec![None;g.values.len()];
    let mut spills:Vec<CandidateScalarKind>=Vec::new();
    for i in order {
        let float=ks[i]==CandidateScalarKind::Float;
        let cap=if float {float_cap} else {integer_cap};
        let free=(0..cap).map(|r| if float {CandidateCell::Float(r as u8)} else {CandidateCell::Integer(r as u8)})
            .find(|&c| indices(g.neighbors[i]).all(|j| assigned[j]!=Some(c)));
        let cell=match free {
            Some(c)=>c,
            None=>{
                let reused=if reuse {
                    (0..spills.len()).find(|&s|spills[s]==ks[i] &&
                        indices(g.neighbors[i]).all(|j|assigned[j]!=Some(CandidateCell::Spill(s as u8))))
                } else {None};
                if let Some(s)=reused {CandidateCell::Spill(s as u8)}
                else {
                    if spills.len()>=spill_cap {return Err(reject("E_SOURCE_LIMIT"));}
                    let c=CandidateCell::Spill(spills.len() as u8);
                    spills.push(ks[i]);
                    c
                }
            }
        };
        assigned[i]=Some(cell);
    }
    let cells=assigned.into_iter().collect::<Option<Vec<_>>>().ok_or_else(||reject("E_UNSUPPORTED"))?;
    let result=CandidateAllocation{values:g.values,cells};
    verify_candidate_allocation(blocks,return_kind,integer_cap,float_cap,spill_cap,&result)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use CandidateSsaExit::*;
    use CandidateSsaExpr::*;

    fn dead_phi() -> Vec<CandidateSsaBlock> {
        vec![
            CandidateSsaBlock{phis:vec![],defs:vec![
                CandidateSsaDef{result:1,expr:Bool(false)},
                CandidateSsaDef{result:2,expr:Int(17)},
                CandidateSsaDef{result:3,expr:Int(23)},
                CandidateSsaDef{result:4,expr:Int(99)},
            ],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:5,kind:CandidateScalarKind::Int,incoming:vec![(1,2),(2,3)]}],defs:vec![],exit:Return(4)},
        ]
    }

    #[test]
    fn dead_phi_and_branch_condition_interfere() {
        let b=dead_phi();
        let g=candidate_ssa_interference(&b,CandidateScalarKind::Int).unwrap();
        assert_eq!(g.values,vec![1,2,3,4,5]);
        assert_ne!(g.neighbors[4] & (1<<3),0);
        assert_ne!(g.neighbors[0] & (1<<1),0);
        for i in 0..g.values.len() {
            assert_eq!(g.neighbors[i] & (1<<i),0);
            for j in 0..g.values.len() {
                assert_eq!((g.neighbors[i]>>j)&1,(g.neighbors[j]>>i)&1);
            }
        }
        let mut a=candidate_allocate_ssa(&b,CandidateScalarKind::Int,5,0,0).unwrap();
        a.cells[4]=a.cells[3];
        assert!(verify_candidate_allocation(&b,CandidateScalarKind::Int,5,0,0,&a).is_err());
    }

    #[test]
    fn same_kind_spill_reuse_and_live_conflicts() {
        let k=CandidateScalarKind::Int;
        let blocks=vec![CandidateSsaBlock{phis:vec![],defs:vec![
            CandidateSsaDef{result:1,expr:Int(17)},
            CandidateSsaDef{result:2,expr:Copy{source:1,kind:k}},
            CandidateSsaDef{result:3,expr:Copy{source:2,kind:k}},
        ],exit:Return(3)}];
        assert!(candidate_allocate_ssa(&blocks,k,0,0,1).is_err());
        let a=candidate_allocate_ssa_reusing_spills(&blocks,k,0,0,1).unwrap();
        assert_eq!(a.cells,vec![CandidateCell::Spill(0);3]);
        let mut bad=blocks.clone();
        bad[0].exit=Return(1);
        assert!(verify_candidate_allocation(&bad,k,0,0,1,&a).is_err());
        let mut mixed=blocks.clone();
        mixed[0].defs[2].expr=Bool(true);
        mixed[0].exit=Return(2);
        assert!(verify_candidate_allocation(&mixed,k,0,0,1,&a).is_err());
        let b=dead_phi();
        let mut a=candidate_allocate_ssa_reusing_spills(&b,k,0,0,5).unwrap();
        a.cells[4]=a.cells[3];
        assert!(verify_candidate_allocation(&b,k,0,0,5,&a).is_err());
    }

    #[test]
    fn dead_definition_spill_and_type_constraints() {
        let b=vec![CandidateSsaBlock{phis:vec![],defs:vec![
            CandidateSsaDef{result:1,expr:Int(42)},
            CandidateSsaDef{result:2,expr:Int(99)},
            CandidateSsaDef{result:3,expr:FloatBits(0)},
        ],exit:Return(1)}];
        let g=candidate_ssa_interference(&b,CandidateScalarKind::Int).unwrap();
        assert_eq!(g.neighbors[0]&6,6);
        let a=candidate_allocate_ssa(&b,CandidateScalarKind::Int,1,1,1).unwrap();
        assert_eq!(a.cells.iter().filter(|x|matches!(x,CandidateCell::Spill(_))).count(),1);
        assert!(candidate_allocate_ssa(&b,CandidateScalarKind::Int,1,1,0).is_err());
        let mut bad=a.clone();
        bad.cells[2]=CandidateCell::Integer(0);
        assert!(verify_candidate_allocation(&b,CandidateScalarKind::Int,1,1,1,&bad).is_err());
        bad=a.clone();
        bad.values.reverse();
        assert!(verify_candidate_allocation(&b,CandidateScalarKind::Int,1,1,1,&bad).is_err());
    }
}
