//! Bounded typed spill and scratch frame-relative byte offsets.
//! Candidate scalar storage contract; no target ABI, prologue, or code emission.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CandidateSpillSlot {
    pub id: u8,
    pub kind: CandidateScalarKind,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateStackFrame {
    pub slots: Vec<CandidateSpillSlot>,
    pub scratch_offset: Option<u32>,
    pub size: u32,
}

const FRAME_ALIGN: u32 = 16;
const SCRATCH_WIDTH: u32 = 8;

fn reject(code: &'static str) -> Diagnostic {
    Diagnostic::new(Pos::default(), code, "candidate typed stack frame rejected")
}

fn width(kind: CandidateScalarKind) -> u32 {
    match kind {
        CandidateScalarKind::Bool => 1,
        CandidateScalarKind::Int | CandidateScalarKind::Float => 8,
    }
}

fn round_up(value: u32, align: u32) -> R<u32> {
    let rem=value%align;
    if rem==0 {Ok(value)} else {value.checked_add(align-rem).ok_or_else(||reject("E_SOURCE_LIMIT"))}
}

// Only called after validating SSA and the allocation certificate.
fn spill_kinds(blocks: &[CandidateSsaBlock], a: &CandidateAllocation) -> R<BTreeMap<u8,CandidateScalarKind>> {
    let mut kinds=BTreeMap::new();
    for b in blocks {
        for p in &b.phis {kinds.insert(p.result,p.kind);}
        for d in &b.defs {
            kinds.insert(d.result,match d.expr {
                CandidateSsaExpr::Bool(_) => CandidateScalarKind::Bool,
                CandidateSsaExpr::Int(_) => CandidateScalarKind::Int,
                CandidateSsaExpr::FloatBits(_) => CandidateScalarKind::Float,
                CandidateSsaExpr::Copy{kind,..} => kind,
            });
        }
    }
    let mut expected=BTreeMap::new();
    for (&id,&c) in a.values.iter().zip(&a.cells) {
        if let CandidateCell::Spill(s)=c {
            let k=*kinds.get(&id).ok_or_else(||reject("E_UNSUPPORTED"))?;
            if let Some(old)=expected.insert(s,k) {
                if old!=k {return Err(reject("E_UNSUPPORTED"));}
            }
        }
    }
    Ok(expected)
}

fn needs_scratch(edges: &[CandidateAssignedEdge]) -> bool {
    edges.iter().any(|e|e.steps.iter().any(|s|matches!(s,CandidateAssignedCopy::Save{..})))
}

// Separate checker uses checked ends and pairwise interval disjointness, not
// the packing algorithm. The entire certificate is validated at the API.
fn check_layout(expected: &BTreeMap<u8,CandidateScalarKind>, scratch: bool, cap: u32, frame: &CandidateStackFrame) -> R<()> {
    let bad=||reject("E_UNSUPPORTED");
    if frame.size>cap || frame.size%FRAME_ALIGN!=0 ||
       frame.slots.len()!=expected.len() || frame.scratch_offset.is_some()!=scratch {
        return Err(bad());
    }
    let mut ranges=Vec::with_capacity(frame.slots.len()+1);
    let mut last_id=None;
    for s in &frame.slots {
        if last_id.is_some_and(|last|last>=s.id) || expected.get(&s.id)!=Some(&s.kind) {
            return Err(bad());
        }
        last_id=Some(s.id);
        let w=width(s.kind);
        let end=s.offset.checked_add(w).ok_or_else(bad)?;
        if s.offset%w!=0 || end>frame.size {return Err(bad());}
        ranges.push((s.offset,end));
    }
    if let Some(offset)=frame.scratch_offset {
        let end=offset.checked_add(SCRATCH_WIDTH).ok_or_else(bad)?;
        if offset%SCRATCH_WIDTH!=0 || end>frame.size {return Err(bad());}
        ranges.push((offset,end));
    }
    for i in 0..ranges.len() {
        for j in 0..i {
            let (a,b)=ranges[i];
            let (c,d)=ranges[j];
            if a<d && c<b {return Err(bad());}
        }
    }
    let used=ranges.iter().map(|&(_,end)|end).max().unwrap_or(0);
    // No unaccounted trailing frame space beyond final alignment.
    let padding=frame.size.checked_sub(used).ok_or_else(bad)?;
    if padding>=FRAME_ALIGN {return Err(bad());}
    Ok(())
}

fn pack(expected: &BTreeMap<u8,CandidateScalarKind>, scratch: bool, cap: u32) -> R<CandidateStackFrame> {
    let mut slots=Vec::with_capacity(expected.len());
    let mut cursor=0u32;
    // Pack eight-byte values and scratch first, then byte values.
    // Each slot keeps a unique interval; this is NOT lifetime-based reuse.
    // Return entries in ID order, as required by the certificate checker.
    for (&id,&kind) in expected.iter().filter(|(_,k)|width(**k)==8) {
        let offset=round_up(cursor,8)?;
        cursor=offset.checked_add(8).ok_or_else(||reject("E_SOURCE_LIMIT"))?;
        slots.push(CandidateSpillSlot{id,kind,offset});
    }
    let scratch_offset=if scratch {
        let offset=round_up(cursor,SCRATCH_WIDTH)?;
        cursor=offset.checked_add(SCRATCH_WIDTH).ok_or_else(||reject("E_SOURCE_LIMIT"))?;
        Some(offset)
    } else {None};
    for (&id,&kind) in expected.iter().filter(|(_,k)|width(**k)==1) {
        let offset=cursor;
        cursor=cursor.checked_add(1).ok_or_else(||reject("E_SOURCE_LIMIT"))?;
        slots.push(CandidateSpillSlot{id,kind,offset});
    }
    slots.sort_by_key(|s|s.id);
    let size=round_up(cursor,FRAME_ALIGN)?;
    if size>cap {return Err(reject("E_SOURCE_LIMIT"));}
    let frame=CandidateStackFrame{slots,scratch_offset,size};
    check_layout(expected,scratch,cap,&frame)?;
    Ok(frame)
}

pub fn candidate_stack_frame(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
    a: &CandidateAllocation, scratch_allowed: bool, edges: &[CandidateAssignedEdge], frame_cap: u32,
) -> R<CandidateStackFrame> {
    verify_candidate_assigned_edges(blocks,return_kind,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges)?;
    pack(&spill_kinds(blocks,a)?,needs_scratch(edges),frame_cap)
}

pub fn verify_candidate_stack_frame(
    blocks: &[CandidateSsaBlock], return_kind: CandidateScalarKind,
    integer_cap: usize, float_cap: usize, spill_cap: usize,
    a: &CandidateAllocation, scratch_allowed: bool, edges: &[CandidateAssignedEdge], frame_cap: u32,
    frame: &CandidateStackFrame,
) -> R<()> {
    verify_candidate_assigned_edges(blocks,return_kind,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges)?;
    check_layout(&spill_kinds(blocks,a)?,needs_scratch(edges),frame_cap,frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use CandidateScalarKind::{Bool,Int,Float};

    #[test]
    fn mixed_width_scratch_and_mutations() {
        let kinds=BTreeMap::from([(0,Bool),(2,Int),(7,Float),(9,Bool)]);
        assert!(pack(&kinds,true,31).is_err());
        let f=pack(&kinds,true,32).unwrap();
        assert_eq!(f.slots.iter().map(|s|s.offset).collect::<Vec<_>>(),vec![24,0,8,25]);
        assert_eq!(f.scratch_offset,Some(16));
        assert_eq!(f.size,32);
        let mut bad=f.clone();
        bad.slots[2].offset=0;
        assert!(check_layout(&kinds,true,48,&bad).is_err());
        let mut bad=f.clone();
        bad.slots[1].offset=1;
        assert!(check_layout(&kinds,true,48,&bad).is_err());
        let mut bad=f.clone();
        bad.scratch_offset=Some(8);
        assert!(check_layout(&kinds,true,48,&bad).is_err());
        let mut bad=f.clone();
        bad.slots[1].offset=u32::MAX;
        assert!(check_layout(&kinds,true,u32::MAX,&bad).is_err());
        let mut bad=f.clone();
        bad.slots[0].kind=Int;
        assert!(check_layout(&kinds,true,48,&bad).is_err());
        let mut bad=f.clone();
        bad.size=48;
        assert!(check_layout(&kinds,true,48,&bad).is_err());
    }

    #[test]
    fn integrated_spill_layout_and_cycle_scratch() {
        use CandidateSsaExit::*;
        use CandidateSsaExpr;
        use CandidateCell::{Integer,Spill};
        let blocks=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![
                CandidateSsaDef{result:1,expr:CandidateSsaExpr::Int(11)},
                CandidateSsaDef{result:2,expr:CandidateSsaExpr::Int(22)},
                CandidateSsaDef{result:3,expr:CandidateSsaExpr::Bool(true)},
            ],exit:Goto(1)},
            CandidateSsaBlock{phis:vec![
                CandidateSsaPhi{result:4,kind:Int,incoming:vec![(0,1),(1,5)]},
                CandidateSsaPhi{result:5,kind:Int,incoming:vec![(0,2),(1,4)]},
            ],defs:vec![],exit:Branch{condition:3,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Return(4)},
        ];
        let a=CandidateAllocation{values:vec![1,2,3,4,5],cells:vec![Integer(0),Integer(1),Spill(0),Integer(0),Integer(1)]};
        let edges=candidate_schedule_assigned_edges(&blocks,Int,2,0,1,&a,true).unwrap();
        let f=candidate_stack_frame(&blocks,Int,2,0,1,&a,true,&edges,16).unwrap();
        assert_eq!(f.slots,vec![CandidateSpillSlot{id:0,kind:Bool,offset:8}]);
        assert_eq!(f.scratch_offset,Some(0));
        assert_eq!(f.size,16);
        assert!(candidate_stack_frame(&blocks,Int,2,0,1,&a,true,&edges,15).is_err());
        assert!(verify_candidate_stack_frame(&blocks,Int,2,0,1,&a,true,&edges,16,&f).is_ok());
    }

    #[test]
    fn compact_exhaustive_widths_and_frame_cap() {
        for count in 0..=12usize {
            for mask in 0..(1usize<<count) {
                let kinds=(0..count).map(|i|(
                    i as u8, if mask & (1usize<<i)==0 { Bool } else { Int }
                )).collect::<BTreeMap<_,_>>();
                for scratch in [false,true] {
                    let payload=kinds.values().map(|&k|width(k)).sum::<u32>()
                        + if scratch {8} else {0};
                    let minimal=(payload+15)/16*16;
                    let f=pack(&kinds,scratch,minimal).unwrap();
                    assert_eq!(f.size,minimal);
                    check_layout(&kinds,scratch,minimal,&f).unwrap();
                    if minimal>0 {
                        assert!(pack(&kinds,scratch,minimal-1).is_err());
                    }
                }
            }
        }
        let kinds=(0..128u8).map(|i|(i,if i%2==0 {Bool} else {Float})).collect::<BTreeMap<_,_>>();
        let f=pack(&kinds,true,592).unwrap();
        assert_eq!(f.size,592);
        assert_eq!(f.scratch_offset,Some(512));
        assert!(pack(&kinds,true,591).is_err());
    }

    #[test]
    fn empty_and_limit() {
        assert_eq!(pack(&BTreeMap::new(),false,0).unwrap().size,0);
        assert_eq!(pack(&BTreeMap::new(),true,16).unwrap().scratch_offset,Some(0));
        let kinds=(0..128u8).map(|i|(i,Int)).collect::<BTreeMap<_,_>>();
        assert_eq!(pack(&kinds,true,1040).unwrap().size,1040);
        assert!(pack(&kinds,true,1039).is_err());
        assert!(round_up(u32::MAX,16).is_err());
    }
}
