//! Restricted whole-root register profiles for leaf scalar transfers.
//! Architectural register numbers, not machine encodings or a complete ABI.
//! All subviews of a root conflict. No independent vector lanes.
use super::*;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateTarget { X86_64SysV, Aarch64 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateRegRoot { Gpr(u8), Vector(u8) }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateRegView { Low8, Low16, Low32, Whole64, Scalar64, Whole128 }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CandidateRegister { pub root:CandidateRegRoot, pub view:CandidateRegView }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CandidateRegisterProfile {
    pub target:CandidateTarget,
    pub integer:Vec<u8>,
    pub float:Vec<u8>,
    pub integer_temp:Option<u8>,
    pub float_temp:Option<u8>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateTargetPlace { Register(CandidateRegister), Frame(u32) }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum CandidateTargetTransfer {
    /// Copy a canonical Boolean using whole GPRs, or a whole i64.
    GprMove64,
    /// Scalar bitwise f64 move; entire vector root is reserved.
    FloatMove64,
    /// Load byte and zero-extend to the whole GPR.
    LoadBoolZeroExtend,
    LoadInt64, LoadFloat64, StoreBoolLow8, StoreInt64, StoreFloat64,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CandidateTargetInst {
    pub opcode:CandidateTargetTransfer,
    pub source:CandidateTargetPlace,
    pub destination:CandidateTargetPlace,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CandidateTargetEdge {
    pub predecessor:usize,pub target:usize,pub instructions:Vec<CandidateTargetInst>,
}
fn reject()->Diagnostic {Diagnostic::new(Pos::default(),"E_UNSUPPORTED","candidate target register profile rejected")}

fn valid_view(target:CandidateTarget,r:CandidateRegister)->bool {
    use CandidateRegView::*;
    match r.root {
        CandidateRegRoot::Gpr(n)=>match target {
            CandidateTarget::X86_64SysV=>n<16&&matches!(r.view,Low8|Low16|Low32|Whole64),
            CandidateTarget::Aarch64=>n<31&&matches!(r.view,Low32|Whole64),
        },
        CandidateRegRoot::Vector(n)=> n<(if target==CandidateTarget::X86_64SysV {16}else{32})&&matches!(r.view,Scalar64|Whole128),
    }
}
/// Reject invalid views; any two views of one root conflict conservatively.
pub fn candidate_register_alias(target:CandidateTarget,a:CandidateRegister,b:CandidateRegister)->R<bool>{
    if !valid_view(target,a)||!valid_view(target,b){return Err(reject());}
    Ok(a.root==b.root)
}
fn banks(t:CandidateTarget)->(&'static [u8],&'static [u8]){
    // Restricted volatile subset; no SP, FP, LR, platform-reserved x18,
    // or callee-saved registers. No calls or ABI preservation claim.
    match t {
        CandidateTarget::X86_64SysV=>(&[0,1,2,6,7,8,9,10,11],&[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15]),
        CandidateTarget::Aarch64=>(&[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17],&[0,1,2,3,4,5,6,7,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31]),
    }
}
pub fn verify_candidate_register_profile(p:&CandidateRegisterProfile,integer_cap:usize,float_cap:usize)->R<()>{
    let (ints,floats)=banks(p.target);
    if p.integer.len()!=integer_cap||p.float.len()!=float_cap||integer_cap>ints.len()||float_cap>floats.len(){return Err(reject());}
    let valid=|bank:&[u8],assigned:&[u8],scratch:Option<u8>|{
        let mut seen=BTreeSet::new();
        assigned.iter().copied().chain(scratch).all(|r|bank.contains(&r)&&seen.insert(r))
    };
    if !valid(ints,&p.integer,p.integer_temp)||!valid(floats,&p.float,p.float_temp){return Err(reject());}
    Ok(())
}
fn target_inst(p:&CandidateRegisterProfile,i:&CandidateTransferInst)->R<CandidateTargetInst>{
    use CandidateTransferOpcode::*;
    use CandidateTargetTransfer::*;
    use CandidateTransferPlace::*;
    use CandidateRegView::*;
    let bool_kind=i.kind==CandidateScalarKind::Bool;
    let float_kind=i.kind==CandidateScalarKind::Float;
    if i.bytes!=(if bool_kind{1}else{8}){return Err(reject());}
    let opcode=match (i.opcode,bool_kind,float_kind){
        (Move,_,true)=>FloatMove64,(Move,_,false)=>GprMove64,
        (Load,true,false)=>LoadBoolZeroExtend,(Load,false,true)=>LoadFloat64,(Load,false,false)=>LoadInt64,
        (Store,true,false)=>StoreBoolLow8,(Store,false,true)=>StoreFloat64,(Store,false,false)=>StoreInt64,
        _=>return Err(reject()),
    };
    let locate=|s:CandidateTransferPlace,source:bool|->R<CandidateTargetPlace>{
        let root=match s {
            Integer(n) if !float_kind=>CandidateRegRoot::Gpr(*p.integer.get(n as usize).ok_or_else(reject)?),
            Float(n) if float_kind=>CandidateRegRoot::Vector(*p.float.get(n as usize).ok_or_else(reject)?),
            IntegerTemp if !float_kind=>CandidateRegRoot::Gpr(p.integer_temp.ok_or_else(reject)?),
            FloatTemp if float_kind=>CandidateRegRoot::Vector(p.float_temp.ok_or_else(reject)?),
            Frame(off)=>return Ok(CandidateTargetPlace::Frame(off)),
            _=>return Err(reject()),
        };
        let view=if float_kind {Scalar64} else if bool_kind&&source&&i.opcode==Store {
            // AArch64 STRB names a W register; x86 names a low byte.
            if p.target==CandidateTarget::Aarch64 {Low32}else{Low8}
        } else {Whole64};
        let r=CandidateRegister{root,view};
        if !valid_view(p.target,r){return Err(reject());}
        Ok(CandidateTargetPlace::Register(r))
    };
    Ok(CandidateTargetInst{opcode,source:locate(i.source,true)?,destination:locate(i.destination,false)?})
}
/// Checks all upstream certificates before mapping to reserved whole roots.
/// Boolean loads zero-extend; Boolean register moves copy canonical 0/1.
/// Actual encodings, upper vector-lane effects and ABI remain outside v1.
pub fn candidate_target_edges(
    blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,integer_cap:usize,float_cap:usize,spill_cap:usize,
    a:&CandidateAllocation,scratch_allowed:bool,edges:&[CandidateAssignedEdge],
    frame_cap:u32,frame:&CandidateStackFrame,p:&CandidateRegisterProfile,
    transfers:&[CandidateTransferEdge],
)->R<Vec<CandidateTargetEdge>>{
    verify_candidate_register_profile(p,integer_cap,float_cap)?;
    verify_candidate_typed_edges(blocks,ret,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges,frame_cap,frame,p.integer_temp.is_some(),p.float_temp.is_some(),transfers)?;
    transfers.iter().map(|e|Ok(CandidateTargetEdge{predecessor:e.predecessor,target:e.target,
        instructions:e.instructions.iter().map(|i|target_inst(p,i)).collect::<R<Vec<_>>>()?})).collect()
}

#[cfg(test)]
mod tests{
    use super::*;
    use CandidateRegRoot::*;
    use CandidateRegView::*;
    #[test]
    fn aliases_and_reserved_roots(){
        for target in [CandidateTarget::X86_64SysV,CandidateTarget::Aarch64]{
            let r=|root,view|CandidateRegister{root,view};
            assert!(candidate_register_alias(target,r(Gpr(0),Whole64),r(Gpr(0),Low32)).unwrap());
            assert!(!candidate_register_alias(target,r(Gpr(0),Whole64),r(Gpr(1),Whole64)).unwrap());
            assert!(candidate_register_alias(target,r(Vector(0),Scalar64),r(Vector(0),Whole128)).unwrap());
            let mut p=CandidateRegisterProfile{target,integer:vec![0,1],float:vec![0,1],integer_temp:Some(2),float_temp:Some(2)};
            assert!(verify_candidate_register_profile(&p,2,2).is_ok());
            p.integer_temp=Some(1);
            assert!(verify_candidate_register_profile(&p,2,2).is_err());
            p.integer_temp=Some(31);
            assert!(verify_candidate_register_profile(&p,2,2).is_err());
            p.integer_temp=None;p.integer=vec![0,0];
            assert!(verify_candidate_register_profile(&p,2,2).is_err());
        }
    }
    #[test]
    fn boolean_store_and_load_views(){
        use CandidateTransferPlace::*;
        let mut p=CandidateRegisterProfile{target:CandidateTarget::X86_64SysV,integer:vec![8],float:vec![],integer_temp:None,float_temp:None};
        let store=CandidateTransferInst{opcode:CandidateTransferOpcode::Store,kind:CandidateScalarKind::Bool,bytes:1,source:Integer(0),destination:Frame(0)};
        let load=CandidateTransferInst{opcode:CandidateTransferOpcode::Load,kind:CandidateScalarKind::Bool,bytes:1,source:Frame(0),destination:Integer(0)};
        assert_eq!(target_inst(&p,&store).unwrap().source,CandidateTargetPlace::Register(CandidateRegister{root:Gpr(8),view:Low8}));
        assert_eq!(target_inst(&p,&load).unwrap().opcode,CandidateTargetTransfer::LoadBoolZeroExtend);
        p.target=CandidateTarget::Aarch64;
        assert_eq!(target_inst(&p,&store).unwrap().source,CandidateTargetPlace::Register(CandidateRegister{root:Gpr(8),view:Low32}));
        assert_eq!(target_inst(&p,&load).unwrap().destination,CandidateTargetPlace::Register(CandidateRegister{root:Gpr(8),view:Whole64}));
    }
}
