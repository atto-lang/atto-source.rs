//! Replan phi copies after abstract cell assignment, not native emission.
//! Cell identity is disjoint; scratch is one separate abstract payload cell.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateAssignedCopy {
    Save { source: CandidateCell },
    Move { destination: CandidateCell, source: CandidateCell },
    Restore { destination: CandidateCell },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateAssignedEdge {
    pub predecessor: usize,
    pub target: usize,
    pub steps: Vec<CandidateAssignedCopy>,
}

fn reject(code: &'static str) -> Diagnostic {
    Diagnostic::new(Pos::default(), code, "assigned phi edge copy rejected")
}

fn key(c: CandidateCell) -> u16 {
    match c {
        CandidateCell::Integer(r) => r as u16,
        CandidateCell::Float(r) => 256 + r as u16,
        CandidateCell::Spill(r) => 512 + r as u16,
    }
}

fn cell(k: u16) -> CandidateCell {
    match k {
        0..=255 => CandidateCell::Integer(k as u8),
        256..=511 => CandidateCell::Float((k-256) as u8),
        _ => CandidateCell::Spill((k-512) as u8),
    }
}

// Each edge maps destination cells to incoming source cells (including identities).
// Only verified SSA and allocation may enter this helper.
fn edge_bundle(
    blocks: &[CandidateSsaBlock], a: &CandidateAllocation, pred: usize, target: usize,
) -> R<BTreeMap<u16,u16>> {
    let locate = |id| a.values.binary_search(&id).ok().map(|i| key(a.cells[i])).ok_or_else(||reject("E_UNSUPPORTED"));
    let mut bundle = BTreeMap::new();
    for phi in &blocks[target].phis {
        let source=phi.incoming.iter().find(|&&(p,_)|p==pred).ok_or_else(||reject("E_UNSUPPORTED"))?.1;
        if bundle.insert(locate(phi.result)?,locate(source)?).is_some() {
            return Err(reject("E_UNSUPPORTED"));
        }
    }
    Ok(bundle)
}

fn schedule(mut pending: BTreeMap<u16,u16>, scratch: bool) -> R<Vec<CandidateAssignedCopy>> {
    pending.retain(|d,s|*d!=*s);
    let mut out=Vec::with_capacity(pending.len()*2);
    while !pending.is_empty() {
        // A destination with no remaining source use can be overwritten.
        let sources=pending.values().copied().collect::<BTreeSet<_>>();
        if let Some(d)=pending.keys().find(|d|!sources.contains(*d)).copied() {
            let s=pending.remove(&d).ok_or_else(||reject("E_UNSUPPORTED"))?;
            out.push(CandidateAssignedCopy::Move{destination:cell(d),source:cell(s)});
            continue;
        }
        // Unique destinations and no sink imply a permutation on residual
        // cells: each remaining component is a cycle. Rotate using scratch.
        if !scratch {return Err(reject("E_SOURCE_LIMIT"));}
        let pivot=*pending.keys().next().ok_or_else(||reject("E_UNSUPPORTED"))?;
        out.push(CandidateAssignedCopy::Save{source:cell(pivot)});
        let mut d=pivot;
        loop {
            let s=pending.remove(&d).ok_or_else(||reject("E_UNSUPPORTED"))?;
            if s==pivot {
                out.push(CandidateAssignedCopy::Restore{destination:cell(d)});
                break;
            }
            out.push(CandidateAssignedCopy::Move{destination:cell(d),source:cell(s)});
            d=s;
        }
    }
    Ok(out)
}

// Independent token interpreter. Every initially live edge value has its own
// symbolic token. All destination tokens must equal the original snapshot;
// live-through cells cannot change. Tokens model opaque scalar payloads,
// not target widths, register aliases, or legal native move encodings.
fn check_edge(
    bundle: &BTreeMap<u16,u16>, initial: &BTreeMap<u16,u32>,
    through: &BTreeSet<u16>, steps: &[CandidateAssignedCopy], scratch_allowed: bool,
) -> R<()> {
    let bad=||reject("E_UNSUPPORTED");
    let writes=bundle.iter().filter(|(d,s)|d!=s).map(|(&d,_)|d).collect::<BTreeSet<_>>();
    if steps.len()>writes.len()*2 {return Err(bad());}
    if bundle.keys().any(|d|through.contains(d)) {return Err(bad());}
    let mut state=initial.clone();
    let mut scratch=None;
    let mut written=BTreeSet::new();
    for &step in steps {
        let (destination,token)=match step {
            CandidateAssignedCopy::Save{source}=>{
                if !scratch_allowed || scratch.is_some() {return Err(bad());}
                scratch=Some(*state.get(&key(source)).ok_or_else(bad)?);
                continue;
            }
            CandidateAssignedCopy::Move{destination,source}=>(destination,*state.get(&key(source)).ok_or_else(bad)?),
            CandidateAssignedCopy::Restore{destination}=>(destination,scratch.take().ok_or_else(bad)?),
        };
        let d=key(destination);
        if !writes.contains(&d) || !written.insert(d) {return Err(bad());}
        state.insert(d,token);
    }
    if scratch.is_some() || written!=writes {return Err(bad());}
    for (&d,&s) in bundle {
        if state.get(&d)!=Some(initial.get(&s).ok_or_else(bad)?) {return Err(bad());}
    }
    for k in through {
        if state.get(k)!=Some(initial.get(k).ok_or_else(bad)?) {return Err(bad());}
    }
    Ok(())
}

/// Checks an untrusted schedule against original SSA, allocation and selected
/// edge snapshots. Requires exactly one entry per original CFG edge, ordered
/// lexicographically. Does not trust caller-supplied liveness or bundles.
pub fn verify_candidate_assigned_edges(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
    a: &CandidateAllocation, scratch_allowed: bool, edges: &[CandidateAssignedEdge],
) -> R<()> {
    verify_candidate_allocation(blocks,return_kind,integer_cap,float_cap,spill_cap,a)?;
    let l=candidate_ssa_liveness(blocks,return_kind)?;
    if edges.len()!=l.edges.len() {return Err(reject("E_UNSUPPORTED"));}
    for ((&(pred,target),&mask),edge) in l.edges.iter().zip(edges) {
        if (pred,target)!=(edge.predecessor,edge.target) {return Err(reject("E_UNSUPPORTED"));}
        let initial=a.values.iter().enumerate().filter(|(i,_)|mask & (1u128<<*i)!=0)
            .map(|(i,&id)|(key(a.cells[i]),id)).collect::<BTreeMap<_,_>>();
        let through=a.values.iter().enumerate().filter(|(i,_)|l.live_in[target] & (1u128<<*i)!=0)
            .map(|(i,_)|key(a.cells[i])).collect::<BTreeSet<_>>();
        check_edge(&edge_bundle(blocks,a,pred,target)?,&initial,&through,&edge.steps,scratch_allowed)?;
    }
    Ok(())
}

/// Construct schedules in assigned-cell space. Caller must execute only the
/// selected edge, AFTER evaluating its terminator; no placement/emission claim.
pub fn candidate_schedule_assigned_edges(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
    a: &CandidateAllocation, scratch_allowed: bool,
) -> R<Vec<CandidateAssignedEdge>> {
    verify_candidate_allocation(blocks,return_kind,integer_cap,float_cap,spill_cap,a)?;
    let l=candidate_ssa_liveness(blocks,return_kind)?;
    let mut edges=Vec::with_capacity(l.edges.len());
    for &(pred,target) in l.edges.keys() {
        edges.push(CandidateAssignedEdge{predecessor:pred,target,steps:schedule(edge_bundle(blocks,a,pred,target)?,scratch_allowed)?});
    }
    verify_candidate_assigned_edges(blocks,return_kind,integer_cap,float_cap,spill_cap,a,scratch_allowed,&edges)?;
    Ok(edges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use CandidateSsaExit::*;
    use CandidateSsaExpr::*;
    use CandidateCell::Integer;

    #[test]
    fn assigned_loop_cycle_and_selected_branch() {
        let blocks=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![
                CandidateSsaDef{result:1,expr:Int(11)},CandidateSsaDef{result:2,expr:Int(22)},
                CandidateSsaDef{result:3,expr:Bool(true)},
            ],exit:Goto(1)},
            CandidateSsaBlock{phis:vec![
                CandidateSsaPhi{result:4,kind:CandidateScalarKind::Int,incoming:vec![(0,1),(1,5)]},
                CandidateSsaPhi{result:5,kind:CandidateScalarKind::Int,incoming:vec![(0,2),(1,4)]},
            ],defs:vec![],exit:Branch{condition:3,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Return(4)},
        ];
        let a=CandidateAllocation{values:vec![1,2,3,4,5],cells:vec![Integer(0),Integer(1),Integer(2),Integer(0),Integer(1)]};
        let edges=candidate_schedule_assigned_edges(&blocks,CandidateScalarKind::Int,3,0,0,&a,true).unwrap();
        assert_eq!(edges.len(),3);
        assert!(edges[0].steps.is_empty());
        assert_eq!(edges[1].steps,vec![CandidateAssignedCopy::Save{source:Integer(0)},CandidateAssignedCopy::Move{destination:Integer(0),source:Integer(1)},CandidateAssignedCopy::Restore{destination:Integer(1)}]);
        assert!(edges[2].steps.is_empty());
        assert!(candidate_schedule_assigned_edges(&blocks,CandidateScalarKind::Int,3,0,0,&a,false).is_err());
        let mut forged=edges.clone();
        forged[1].steps.remove(0);
        assert!(verify_candidate_assigned_edges(&blocks,CandidateScalarKind::Int,3,0,0,&a,true,&forged).is_err());
        let mut forged=edges.clone();
        forged[1].steps[1]=CandidateAssignedCopy::Move{destination:Integer(2),source:Integer(1)};
        assert!(verify_candidate_assigned_edges(&blocks,CandidateScalarKind::Int,3,0,0,&a,true,&forged).is_err());
        let mut forged=edges.clone();
        forged.swap(1,2);
        assert!(verify_candidate_assigned_edges(&blocks,CandidateScalarKind::Int,3,0,0,&a,true,&forged).is_err());
    }

    #[test]
    fn reused_spills_selected_phi_cycle_and_live_through() {
        use CandidateCell::Spill;
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![
                CandidateSsaDef{result:1,expr:Int(11)},
                CandidateSsaDef{result:2,expr:Int(22)},
                CandidateSsaDef{result:3,expr:Int(33)},
                CandidateSsaDef{result:4,expr:Bool(true)},
            ],exit:Branch{condition:4,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![
                CandidateSsaPhi{result:5,kind:k,incoming:vec![(1,1),(2,2)]},
                CandidateSsaPhi{result:6,kind:k,incoming:vec![(1,2),(2,1)]},
            ],defs:vec![],exit:Branch{condition:4,yes:4,no:5}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Return(5)},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Return(3)},
        ];
        let a=CandidateAllocation{values:vec![1,2,3,4,5,6],
            cells:vec![Spill(0),Spill(1),Spill(2),Spill(3),Spill(1),Spill(0)]};
        let edges=candidate_schedule_assigned_edges(&b,k,0,0,4,&a,true).unwrap();
        let cycle=edges.iter().find(|e|e.predecessor==1&&e.target==3).unwrap();
        assert_eq!(cycle.steps,vec![
            CandidateAssignedCopy::Save{source:Spill(0)},
            CandidateAssignedCopy::Move{destination:Spill(0),source:Spill(1)},
            CandidateAssignedCopy::Restore{destination:Spill(1)},
        ]);
        assert!(edges.iter().find(|e|e.predecessor==2&&e.target==3).unwrap().steps.is_empty());
        assert!(candidate_schedule_assigned_edges(&b,k,0,0,4,&a,false).is_err());
        let frame=candidate_stack_frame(&b,k,0,0,4,&a,true,&edges,48).unwrap();
        assert_eq!(frame.slots.len(),4);
        assert_eq!(frame.scratch_offset,Some(24));
        assert_eq!(frame.size,48);
        let typed=candidate_lower_typed_edges(&b,k,0,0,4,&a,true,&edges,48,&frame,true,false).unwrap();
        assert_eq!(typed.iter().find(|e|e.predecessor==1&&e.target==3).unwrap().instructions.len(),6);
        let mut forged=a.clone();forged.cells[4]=Spill(2);
        assert!(verify_candidate_allocation(&b,k,0,0,4,&forged).is_err());
        let mut forged=edges.clone();
        let cycle=forged.iter_mut().find(|e|e.predecessor==1&&e.target==3).unwrap();
        cycle.steps.clear();
        assert!(verify_candidate_assigned_edges(&b,k,0,0,4,&a,true,&forged).is_err());
    }

    #[test]
    fn fanout_identity_and_uninitialized_source() {
        let bundle=BTreeMap::from([(0,1),(1,1),(2,0)]);
        let initial=BTreeMap::from([(0,11),(1,22)]);
        let through=BTreeSet::new();
        let steps=schedule(bundle.clone(),false).unwrap();
        assert_eq!(steps.len(),2);
        check_edge(&bundle,&initial,&through,&steps,false).unwrap();
        let mut bad=steps.clone();
        bad[0]=CandidateAssignedCopy::Move{destination:Integer(2),source:Integer(2)};
        assert!(check_edge(&bundle,&initial,&through,&bad,false).is_err());
        let mut bad=steps.clone();
        bad.reverse();
        assert!(check_edge(&bundle,&initial,&through,&bad,false).is_err());
    }
}
