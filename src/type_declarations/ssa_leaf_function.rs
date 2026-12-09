//! Restricted callable no-argument Bool/Int leaf, all-spill storage.
//! No back edges, calls, floating point, external inputs or production parser.
use super::*;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CandidateLeafFunction {
    pub assembly:String,
    pub frame_size:u32,
}
fn reject()->Diagnostic {Diagnostic::new(Pos::default(),"E_UNSUPPORTED","candidate scalar leaf rejected")}
/// A fixed symbol, one function per assembly object. All SSA values are
/// stored in distinct frame slots; one volatile GPR is reserved for copies.
pub fn candidate_leaf_function(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,false)
}

/// Opt-in verified spill reuse. The legacy unique-slot emitter remains available.
pub fn candidate_leaf_function_reusing_spills(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,true)
}

fn leaf(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget,reuse:bool)->R<CandidateLeafFunction>{
    use CandidateScalarKind::*;
    use CandidateSsaExit::*;
    use CandidateSsaExpr as E;
    if ret==Float{return Err(reject());}
    let l=candidate_ssa_liveness(blocks,ret)?;
    // Strictly forward CFG: v1 deliberately admits only terminating DAGs.
    for (i,b) in blocks.iter().enumerate(){
        if b.phis.iter().any(|p|p.kind==Float)||b.defs.iter().any(|d|matches!(d.expr,E::FloatBits(_)|E::Copy{kind:Float,..})){
            return Err(reject());
        }
        match b.exit {
            Goto(t) if t<=i=>return Err(reject()),
            Branch{yes,no,..} if yes<=i||no<=i=>return Err(reject()),
            _=>{}
        }
    }
    let n=l.values.len();
    let a=if reuse {candidate_allocate_ssa_reusing_spills(blocks,ret,0,0,n)?}
        else {CandidateAllocation{values:l.values,cells:(0..n).map(|i|CandidateCell::Spill(i as u8)).collect()}};
    let e=candidate_schedule_assigned_edges(blocks,ret,0,0,n,&a,reuse)?;
    let f=candidate_stack_frame(blocks,ret,0,0,n,&a,reuse,&e,1040)?;
    let t=candidate_lower_typed_edges(blocks,ret,0,0,n,&a,reuse,&e,1040,&f,true,false)?;
    let x=target==CandidateTarget::X86_64SysV;
    let p=CandidateRegisterProfile{target,integer:vec![],float:vec![],integer_temp:Some(if x{11}else{17}),float_temp:None};
    let edge_code=candidate_assembly_edges(blocks,ret,0,0,n,&a,reuse,&e,1040,&f,&p,&t)?;
    let slot=|id:u32|->R<CandidateSpillSlot>{
        let i=a.values.binary_search(&id).map_err(|_|reject())?;
        let id=match a.cells[i]{CandidateCell::Spill(id)=>id,_=>return Err(reject())};
        f.slots.iter().find(|s|s.id==id).copied().ok_or_else(reject)
    };
    let mut lines=vec![".text".to_owned(),".globl atto_candidate_leaf".to_owned(),"atto_candidate_leaf:".to_owned()];
    if f.size!=0{lines.push(if x{format!("subq ${}, %rsp",f.size)}else{format!("sub sp, sp, #{}",f.size)});}
    for (i,b) in blocks.iter().enumerate(){
        lines.push(format!(".Lblock{i}:"));
        for d in &b.defs{
            let dst=slot(d.result)?;let off=dst.offset;
            match d.expr{
                E::Bool(v)=>{
                    let v=u8::from(v);
                    if x{lines.push(format!("movb ${v}, {off}(%rsp)"));}
                    else{lines.push(format!("mov w17, #{v}"));lines.push(format!("strb w17, [sp, #{off}]"));}
                }
                E::Int(v)=>{
                    if x{lines.push(format!("movabsq ${v}, %r11"));lines.push(format!("movq %r11, {off}(%rsp)"));}
                    else{
                        let bits=v as u64;
                        lines.push(format!("movz x17, #{}",bits&65535));
                        for sh in [16,32,48]{lines.push(format!("movk x17, #{}, lsl #{sh}",(bits>>sh)&65535));}
                        lines.push(format!("str x17, [sp, #{off}]"));
                    }
                }
                E::Copy{source,kind}=>{
                    let src=slot(source)?.offset;
                    if x {
                        if kind==Bool{lines.push(format!("movzbq {src}(%rsp), %r11"));lines.push(format!("movb %r11b, {off}(%rsp)"));}
                        else{lines.push(format!("movq {src}(%rsp), %r11"));lines.push(format!("movq %r11, {off}(%rsp)"));}
                    }else if kind==Bool{lines.push(format!("ldrb w17, [sp, #{src}]"));lines.push(format!("strb w17, [sp, #{off}]"));}
                    else{lines.push(format!("ldr x17, [sp, #{src}]"));lines.push(format!("str x17, [sp, #{off}]"));}
                }
                E::FloatBits(_)=>return Err(reject()),
            }
        }
        match b.exit {
            Return(v)=>{
                let off=slot(v)?.offset;
                lines.push(if x{if ret==Bool{format!("movzbq {off}(%rsp), %rax")}else{format!("movq {off}(%rsp), %rax")}}
                    else if ret==Bool{format!("ldrb w0, [sp, #{off}]")}else{format!("ldr x0, [sp, #{off}]")});
                if f.size!=0{lines.push(if x{format!("addq ${}, %rsp",f.size)}else{format!("add sp, sp, #{}",f.size)});}
                lines.push("ret".to_owned());
            }
            Goto(j)=>lines.push(if x{format!("jmp .Ledge{i}_{j}")}else{format!("b .Ledge{i}_{j}")}),
            Branch{condition,yes,no}=>{
                let off=slot(condition)?.offset;
                if x{lines.push(format!("cmpb $0, {off}(%rsp)"));lines.push(format!("jne .Ledge{i}_{yes}"));lines.push(format!("jmp .Ledge{i}_{no}"));}
                else{lines.push(format!("ldrb w17, [sp, #{off}]"));lines.push(format!("cbnz w17, .Ledge{i}_{yes}"));lines.push(format!("b .Ledge{i}_{no}"));}
            }
        }
    }
    for edge in edge_code{
        lines.push(format!(".Ledge{}_{}:",edge.predecessor,edge.target));
        lines.extend(edge.lines);
        lines.push(if x{format!("jmp .Lblock{}",edge.target)}else{format!("b .Lblock{}",edge.target)});
    }
    if x{lines.push(".section .note.GNU-stack,\"\",@progbits".to_owned());}
    Ok(CandidateLeafFunction{assembly:lines.join("\n")+"\n",frame_size:f.size})
}

#[cfg(test)]
mod tests{
    use super::*;
    use CandidateSsaExit::*;
    use CandidateSsaExpr as E;
    #[test]
    fn leaf_diamond_and_return(){
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(false)}],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:2,expr:E::Int(-17)}],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:3,expr:E::Int(i64::MIN)}],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:4,kind:k,incoming:vec![(1,2),(2,3)]}],defs:vec![],exit:Return(4)},
        ];
        let x=candidate_leaf_function(&b,k,CandidateTarget::X86_64SysV).unwrap();
        assert_eq!(x.frame_size,32);
        assert!(x.assembly.contains("subq $32, %rsp"));
        assert!(x.assembly.contains("jne .Ledge0_1"));
        assert!(x.assembly.contains("movabsq $-9223372036854775808, %r11"));
        assert!(x.assembly.contains(".Ledge2_3:"));
        assert!(x.assembly.contains("addq $32, %rsp\nret"));
        let arm=candidate_leaf_function(&b,k,CandidateTarget::Aarch64).unwrap();
        assert!(arm.assembly.contains("movk x17, #32768, lsl #48"));
        assert!(arm.assembly.contains("cbnz w17, .Ledge0_1"));
    }
    #[test]
    fn reused_leaf_frame_and_copy_chain(){
        let k=CandidateScalarKind::Int;
        let b=vec![CandidateSsaBlock{phis:vec![],defs:(0..128u32).map(|i|
            CandidateSsaDef{result:i,expr:if i==0{E::Int(42)}else{E::Copy{source:i-1,kind:k}}}
        ).collect(),exit:Return(127)}];
        for target in [CandidateTarget::X86_64SysV,CandidateTarget::Aarch64]{
            assert_eq!(candidate_leaf_function(&b,k,target).unwrap().frame_size,1024);
            assert_eq!(candidate_leaf_function_reusing_spills(&b,k,target).unwrap().frame_size,16);
        }
    }
    #[test]
    fn reject_back_edge_and_float(){
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(false)},CandidateSsaDef{result:2,expr:E::Int(7)}],exit:Goto(1)},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![],exit:Return(2)},
        ];
        assert!(candidate_leaf_function(&b,k,CandidateTarget::X86_64SysV).is_err());
        let b=vec![CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::FloatBits(0)}],exit:Return(1)}];
        assert!(candidate_leaf_function(&b,CandidateScalarKind::Float,CandidateTarget::Aarch64).is_err());
    }
}
