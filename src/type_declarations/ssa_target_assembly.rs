//! Restricted selected-edge assembly text, not a callable function.
//! Caller must establish a valid aligned stack frame and select the CFG edge.
use super::*;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CandidateAssemblyEdge {
    pub predecessor:usize,
    pub target:usize,
    pub lines:Vec<String>,
}
fn reject()->Diagnostic {Diagnostic::new(Pos::default(),"E_UNSUPPORTED","candidate target assembly rejected")}

fn register(t:CandidateTarget,r:CandidateRegister,view:CandidateRegView)->R<String>{
    use CandidateRegRoot::*;
    use CandidateRegView::*;
    if r.view!=view{return Err(reject());}
    let text=match (t,r.root,view){
        (CandidateTarget::X86_64SysV,Gpr(n),Whole64)=>{
            let names=["rax","rcx","rdx","rbx","rsp","rbp","rsi","rdi","r8","r9","r10","r11","r12","r13","r14","r15"];
            format!("%{}",names.get(n as usize).ok_or_else(reject)?)
        }
        (CandidateTarget::X86_64SysV,Gpr(n),Low8)=>{
            let names=["al","cl","dl","bl","spl","bpl","sil","dil","r8b","r9b","r10b","r11b","r12b","r13b","r14b","r15b"];
            format!("%{}",names.get(n as usize).ok_or_else(reject)?)
        }
        (CandidateTarget::X86_64SysV,Vector(n),Scalar64) if n<16=>format!("%xmm{n}"),
        (CandidateTarget::Aarch64,Gpr(n),Whole64) if n<31=>format!("x{n}"),
        (CandidateTarget::Aarch64,Gpr(n),Low32) if n<31=>format!("w{n}"),
        (CandidateTarget::Aarch64,Vector(n),Scalar64) if n<32=>format!("d{n}"),
        _=>return Err(reject()),
    };
    Ok(text)
}
fn reg(t:CandidateTarget,p:CandidateTargetPlace,v:CandidateRegView)->R<String>{
    match p {CandidateTargetPlace::Register(r)=>register(t,r,v),_=>Err(reject())}
}
fn address(t:CandidateTarget,p:CandidateTargetPlace,width:u32)->R<String>{
    let off=match p {CandidateTargetPlace::Frame(off)=>off,_=>return Err(reject())};
    if off%width!=0{return Err(reject());}
    match t {
        CandidateTarget::X86_64SysV if off<=i32::MAX as u32=>Ok(format!("{off}(%rsp)")),
        CandidateTarget::Aarch64 if off/width<=4095=>Ok(format!("[sp, #{off}]")),
        _=>Err(reject()),
    }
}
// Only checked target instructions reach this private emitter. Addresses are
// additionally checked for the selected instruction's immediate encoding.
fn emit(t:CandidateTarget,i:&CandidateTargetInst)->R<String>{
    use CandidateTargetTransfer::*;
    use CandidateRegView::*;
    let r=|p,v|reg(t,p,v);
    let m=|p,w|address(t,p,w);
    let s=i.source;let d=i.destination;
    let (op,src,dst)=match i.opcode {
        GprMove64=>("movq",r(s,Whole64)?,r(d,Whole64)?),
        FloatMove64=>("movsd",r(s,Scalar64)?,r(d,Scalar64)?),
        LoadBoolZeroExtend=>("movzbq",m(s,1)?,r(d,Whole64)?),
        LoadInt64=>("movq",m(s,8)?,r(d,Whole64)?),
        LoadFloat64=>("movsd",m(s,8)?,r(d,Scalar64)?),
        StoreBoolLow8=>("movb",r(s,if t==CandidateTarget::Aarch64{Low32}else{Low8})?,m(d,1)?),
        StoreInt64=>("movq",r(s,Whole64)?,m(d,8)?),
        StoreFloat64=>("movsd",r(s,Scalar64)?,m(d,8)?),
    };
    if t==CandidateTarget::X86_64SysV{return Ok(format!("{op} {src}, {dst}"));}
    // AArch64 stores also name the register first; loads and moves name dest first.
    let line=match i.opcode{
        GprMove64=>format!("mov {dst}, {src}"),
        FloatMove64=>format!("fmov {dst}, {src}"),
        LoadBoolZeroExtend=>{
            // LDRB writes Wn, architecturally zero-extending Xn.
            let w=dst.strip_prefix('x').ok_or_else(reject)?;
            format!("ldrb w{w}, {src}")
        }
        LoadInt64|LoadFloat64=>format!("ldr {dst}, {src}"),
        StoreBoolLow8=>format!("strb {src}, {dst}"),
        StoreInt64|StoreFloat64=>format!("str {src}, {dst}"),
    };
    Ok(line)
}
/// Render only selected-edge snippets derived from a verified original SSA
/// certificate chain. No labels, branches, stack adjustment, calls or RET.
pub fn candidate_assembly_edges(
    blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,integer_cap:usize,float_cap:usize,spill_cap:usize,
    a:&CandidateAllocation,scratch_allowed:bool,edges:&[CandidateAssignedEdge],
    frame_cap:u32,frame:&CandidateStackFrame,p:&CandidateRegisterProfile,
    transfers:&[CandidateTransferEdge],
)->R<Vec<CandidateAssemblyEdge>>{
    let checked=candidate_target_edges(blocks,ret,integer_cap,float_cap,spill_cap,a,scratch_allowed,edges,frame_cap,frame,p,transfers)?;
    checked.iter().map(|e|Ok(CandidateAssemblyEdge{predecessor:e.predecessor,target:e.target,
        lines:e.instructions.iter().map(|i|emit(p.target,i)).collect::<R<Vec<_>>>()?})).collect()
}

#[cfg(test)]
mod tests{
    use super::*;
    use CandidateRegRoot::*;
    use CandidateRegView::*;
    use CandidateTargetPlace::*;
    use CandidateTargetTransfer::*;
    #[test]
    fn register_names_and_address_limits(){
        let x=CandidateTarget::X86_64SysV;let a=CandidateTarget::Aarch64;
        let r=|root,view|Register(CandidateRegister{root,view});
        let i=|opcode,source,destination|CandidateTargetInst{opcode,source,destination};
        assert_eq!(emit(x,&i(StoreBoolLow8,r(Gpr(11),Low8),Frame(24))).unwrap(),"movb %r11b, 24(%rsp)");
        assert_eq!(emit(a,&i(LoadBoolZeroExtend,Frame(4095),r(Gpr(17),Whole64))).unwrap(),"ldrb w17, [sp, #4095]");
        assert_eq!(emit(a,&i(StoreFloat64,r(Vector(31),Scalar64),Frame(32760))).unwrap(),"str d31, [sp, #32760]");
        assert!(emit(a,&i(LoadBoolZeroExtend,Frame(4096),r(Gpr(0),Whole64))).is_err());
        assert!(emit(a,&i(LoadInt64,Frame(32768),r(Gpr(0),Whole64))).is_err());
        assert!(emit(x,&i(LoadInt64,Frame(0x80000000),r(Gpr(0),Whole64))).is_err());
        assert!(emit(x,&i(LoadInt64,Frame(1),r(Gpr(0),Whole64))).is_err());
        assert_eq!(emit(x,&i(FloatMove64,r(Vector(15),Scalar64),r(Vector(8),Scalar64))).unwrap(),"movsd %xmm15, %xmm8");
        assert_eq!(emit(a,&i(FloatMove64,r(Vector(31),Scalar64),r(Vector(16),Scalar64))).unwrap(),"fmov d16, d31");
    }
    #[test]
    fn integrated_spill_edge(){
        use CandidateSsaExit::*;
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:CandidateSsaExpr::Int(7)}],exit:Goto(1)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:2,kind:k,incoming:vec![(0,1)]}],defs:vec![],exit:Return(2)},
        ];
        let a=CandidateAllocation{values:vec![1,2],cells:vec![CandidateCell::Spill(0),CandidateCell::Spill(1)]};
        let e=candidate_schedule_assigned_edges(&b,k,0,0,2,&a,false).unwrap();
        let f=candidate_stack_frame(&b,k,0,0,2,&a,false,&e,16).unwrap();
        let t=candidate_lower_typed_edges(&b,k,0,0,2,&a,false,&e,16,&f,true,false).unwrap();
        let p=CandidateRegisterProfile{target:CandidateTarget::X86_64SysV,integer:vec![],float:vec![],integer_temp:Some(11),float_temp:None};
        let out=candidate_assembly_edges(&b,k,0,0,2,&a,false,&e,16,&f,&p,&t).unwrap();
        assert_eq!(out[0].lines,vec!["movq 0(%rsp), %r11","movq %r11, 8(%rsp)"]);
    }
}
