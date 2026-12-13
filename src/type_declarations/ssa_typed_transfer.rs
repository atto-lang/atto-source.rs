//! Typed abstract transfer instructions. Disjoint register namespaces;
//! reserved temporaries are not allocatable. No machine encoding or ABI.
use super::*;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateTransferPlace {
    Integer(u8), Float(u8), Frame(u32), IntegerTemp, FloatTemp,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateTransferOpcode { Move, Load, Store }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CandidateTransferInst {
    pub opcode: CandidateTransferOpcode,
    pub kind: CandidateScalarKind,
    pub bytes: u8,
    pub source: CandidateTransferPlace,
    pub destination: CandidateTransferPlace,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CandidateTransferEdge {
    pub predecessor: usize,
    pub target: usize,
    pub instructions: Vec<CandidateTransferInst>,
}
type Place=CandidateTransferPlace;
type Kind=CandidateScalarKind;

fn reject(code:&'static str)->Diagnostic {
    Diagnostic::new(Pos::default(),code,"candidate typed transfer rejected")
}
fn width(k:Kind)->u8 { if k==Kind::Bool {1} else {8} }
fn memory(p:Place)->bool { matches!(p,Place::Frame(_)) }
fn temporary(p:Place)->bool { matches!(p,Place::IntegerTemp|Place::FloatTemp) }
fn temp(k:Kind)->Place { if k==Kind::Float {Place::FloatTemp} else {Place::IntegerTemp} }
fn valid_bank(k:Kind,p:Place)->bool {
    match p {
        Place::Integer(_) | Place::IntegerTemp => k!=Kind::Float,
        Place::Float(_) | Place::FloatTemp => k==Kind::Float,
        Place::Frame(_) => true,
    }
}
fn inst(k:Kind,s:Place,d:Place)->R<CandidateTransferInst> {
    if s==d || !valid_bank(k,s) || !valid_bank(k,d) || (memory(s)&&memory(d)) {
        return Err(reject("E_UNSUPPORTED"));
    }
    let opcode=if memory(s) {CandidateTransferOpcode::Load}
        else if memory(d) {CandidateTransferOpcode::Store} else {CandidateTransferOpcode::Move};
    Ok(CandidateTransferInst{opcode,kind:k,bytes:width(k),source:s,destination:d})
}
fn lower(k:Kind,s:Place,d:Place,allow_int:bool,allow_float:bool)->R<Vec<CandidateTransferInst>> {
    if temporary(s)||temporary(d)||!valid_bank(k,s)||!valid_bank(k,d) {return Err(reject("E_UNSUPPORTED"));}
    if s==d {return Ok(vec![]);}
    if memory(s)&&memory(d) {
        if !(if k==Kind::Float {allow_float} else {allow_int}) {return Err(reject("E_SOURCE_LIMIT"));}
        let t=temp(k);
        Ok(vec![inst(k,s,t)?,inst(k,t,d)?])
    } else {Ok(vec![inst(k,s,d)?])}
}
fn check_inst(k:Kind,i:&CandidateTransferInst)->bool {
    i.source!=i.destination && i.kind==k && i.bytes==width(k) &&
    valid_bank(k,i.source)&&valid_bank(k,i.destination) &&
    match i.opcode {
        CandidateTransferOpcode::Move=>!memory(i.source)&&!memory(i.destination),
        CandidateTransferOpcode::Load=>memory(i.source)&&!memory(i.destination),
        CandidateTransferOpcode::Store=>!memory(i.source)&&memory(i.destination),
    }
}
// Independent direct shape checker for a single semantic transfer, including
// exact endpoints and exclusive temporary use. The outer verifier derives
// each semantic transfer from the original verified SSA and edge schedule.
fn check_transfer(k:Kind,s:Place,d:Place,allow_int:bool,allow_float:bool,ops:&[CandidateTransferInst])->R<()> {
    let bad=||reject("E_UNSUPPORTED");
    if temporary(s)||temporary(d)||!valid_bank(k,s)||!valid_bank(k,d) {return Err(bad());}
    let ok=if s==d {ops.is_empty()}
    else if memory(s)&&memory(d) {
        let allowed=if k==Kind::Float {allow_float} else {allow_int};
        let t=temp(k);
        allowed && ops.len()==2 && ops.iter().all(|i|check_inst(k,i)) &&
        ops[0].source==s && ops[0].destination==t &&
        ops[1].source==t && ops[1].destination==d
    } else {ops.len()==1 && check_inst(k,&ops[0]) && ops[0].source==s && ops[0].destination==d};
    if ok {Ok(())} else {Err(bad())}
}
fn key(c:CandidateCell)->u16 {
    match c {CandidateCell::Integer(r)=>r as u16,CandidateCell::Float(r)=>256+r as u16,CandidateCell::Spill(r)=>512+r as u16}
}
fn place(c:CandidateCell,k:Kind,frame:&CandidateStackFrame)->R<Place> {
    match c {
        CandidateCell::Integer(r) if k!=Kind::Float=>Ok(Place::Integer(r)),
        CandidateCell::Float(r) if k==Kind::Float=>Ok(Place::Float(r)),
        CandidateCell::Spill(r)=>frame.slots.iter().find(|s|s.id==r&&s.kind==k).map(|s|Place::Frame(s.offset)).ok_or_else(||reject("E_UNSUPPORTED")),
        _=>Err(reject("E_UNSUPPORTED")),
    }
}
type Logical=(Kind,Place,Place);
fn logical_edges(blocks:&[CandidateSsaBlock],ret:Kind,a:&CandidateAllocation,edges:&[CandidateAssignedEdge],frame:&CandidateStackFrame)->R<Vec<Vec<Logical>>> {
    let l=candidate_ssa_liveness(blocks,ret)?;
    let mut kinds=BTreeMap::new();
    for b in blocks {
        for p in &b.phis {kinds.insert(p.result,p.kind);}
        for d in &b.defs {
            let k=match d.expr {CandidateSsaExpr::Bool(_)=>Kind::Bool,CandidateSsaExpr::Int(_)=>Kind::Int,CandidateSsaExpr::FloatBits(_)=>Kind::Float,CandidateSsaExpr::Copy{kind,..}=>kind};
            kinds.insert(d.result,k);
        }
    }
    let mut result=Vec::with_capacity(edges.len());
    for e in edges {
        let mask=*l.edges.get(&(e.predecessor,e.target)).ok_or_else(||reject("E_UNSUPPORTED"))?;
        let mut state=BTreeMap::new();
        for (i,id) in a.values.iter().enumerate() {
            if mask&(1u128<<i)!=0 {state.insert(key(a.cells[i]),kinds[id]);}
        }
        let mut scratch=None;
        let mut transfers=Vec::with_capacity(e.steps.len());
        let bad=||reject("E_UNSUPPORTED");
        for &step in &e.steps {
            match step {
                CandidateAssignedCopy::Save{source}=>{
                    if scratch.is_some(){return Err(bad());}
                    let k=*state.get(&key(source)).ok_or_else(bad)?;
                    let d=Place::Frame(frame.scratch_offset.ok_or_else(bad)?);
                    transfers.push((k,place(source,k,frame)?,d));
                    scratch=Some(k);
                }
                CandidateAssignedCopy::Move{destination,source}=>{
                    let k=*state.get(&key(source)).ok_or_else(bad)?;
                    transfers.push((k,place(source,k,frame)?,place(destination,k,frame)?));
                    state.insert(key(destination),k);
                }
                CandidateAssignedCopy::Restore{destination}=>{
                    let k=scratch.take().ok_or_else(bad)?;
                    let s=Place::Frame(frame.scratch_offset.ok_or_else(bad)?);
                    transfers.push((k,s,place(destination,k,frame)?));
                    state.insert(key(destination),k);
                }
            }
        }
        if scratch.is_some(){return Err(bad());}
        result.push(transfers);
    }
    Ok(result)
}

pub fn candidate_lower_typed_edges(
    blocks:&[CandidateSsaBlock],ret:Kind,integer_cap:usize,float_cap:usize,spill_cap:usize,
    a:&CandidateAllocation,scratch_allowed:bool,edges:&[CandidateAssignedEdge],
    frame_cap:u32,frame:&CandidateStackFrame,allow_int_temp:bool,allow_float_temp:bool,
)->R<Vec<CandidateTransferEdge>> {
    verify_candidate_stack_frame(blocks,ret,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges,frame_cap,frame)?;
    let logical=logical_edges(blocks,ret,a,edges,frame)?;
    let mut result=Vec::with_capacity(edges.len());
    for (e,transfers) in edges.iter().zip(logical) {
        let mut instructions=Vec::new();
        for (k,s,d) in transfers {instructions.extend(lower(k,s,d,allow_int_temp,allow_float_temp)?);}
        result.push(CandidateTransferEdge{predecessor:e.predecessor,target:e.target,instructions});
    }
    verify_candidate_typed_edges(blocks,ret,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges,frame_cap,frame,allow_int_temp,allow_float_temp,&result)?;
    Ok(result)
}

pub fn verify_candidate_typed_edges(
    blocks:&[CandidateSsaBlock],ret:Kind,integer_cap:usize,float_cap:usize,spill_cap:usize,
    a:&CandidateAllocation,scratch_allowed:bool,edges:&[CandidateAssignedEdge],
    frame_cap:u32,frame:&CandidateStackFrame,allow_int_temp:bool,allow_float_temp:bool,
    output:&[CandidateTransferEdge],
)->R<()> {
    verify_candidate_stack_frame(blocks,ret,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges,frame_cap,frame)?;
    if output.len()!=edges.len(){return Err(reject("E_UNSUPPORTED"));}
    for ((e,transfers),o) in edges.iter().zip(logical_edges(blocks,ret,a,edges,frame)?).zip(output) {
        if (e.predecessor,e.target)!=(o.predecessor,o.target)||o.instructions.len()>2*transfers.len(){return Err(reject("E_UNSUPPORTED"));}
        let mut cursor=0;
        for (k,s,d) in transfers {
            let count=if s==d {0} else if memory(s)&&memory(d) {2} else {1};
            let next=cursor+count;
            let ops=o.instructions.get(cursor..next).ok_or_else(||reject("E_UNSUPPORTED"))?;
            check_transfer(k,s,d,allow_int_temp,allow_float_temp,ops)?;
            cursor=next;
        }
        if cursor!=o.instructions.len(){return Err(reject("E_UNSUPPORTED"));}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_stack_to_stack_and_wrong_width() {
        for k in [Kind::Bool,Kind::Int,Kind::Float] {
            let s=Place::Frame(0);let d=Place::Frame(8);
            let ops=lower(k,s,d,true,true).unwrap();
            assert_eq!(ops.len(),2);
            assert_eq!(ops[0].opcode,CandidateTransferOpcode::Load);
            assert_eq!(ops[1].opcode,CandidateTransferOpcode::Store);
            assert!(check_transfer(k,s,d,true,true,&ops).is_ok());
            assert!(lower(k,s,d,false,false).is_err());
            let mut forged=ops.clone();forged[0].bytes=if k==Kind::Bool {8}else{1};
            assert!(check_transfer(k,s,d,true,true,&forged).is_err());
            let mut forged=ops.clone();forged[1].destination=Place::Frame(16);
            assert!(check_transfer(k,s,d,true,true,&forged).is_err());
        }
    }
    #[test]
    fn verified_spill_to_spill_phi_edge() {
        use CandidateSsaExit::*;
        let blocks=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:CandidateSsaExpr::Int(7)}],exit:Goto(1)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:2,kind:Kind::Int,incoming:vec![(0,1)]}],defs:vec![],exit:Return(2)},
        ];
        let a=CandidateAllocation{values:vec![1,2],cells:vec![CandidateCell::Spill(0),CandidateCell::Spill(1)]};
        let edges=candidate_schedule_assigned_edges(&blocks,Kind::Int,0,0,2,&a,false).unwrap();
        let frame=candidate_stack_frame(&blocks,Kind::Int,0,0,2,&a,false,&edges,16).unwrap();
        let output=candidate_lower_typed_edges(&blocks,Kind::Int,0,0,2,&a,false,&edges,16,&frame,true,false).unwrap();
        assert_eq!(output[0].instructions.len(),2);
        assert!(candidate_lower_typed_edges(&blocks,Kind::Int,0,0,2,&a,false,&edges,16,&frame,false,true).is_err());
        let mut forged=output.clone();forged[0].instructions.pop();
        assert!(verify_candidate_typed_edges(&blocks,Kind::Int,0,0,2,&a,false,&edges,16,&frame,true,false,&forged).is_err());
    }
}
