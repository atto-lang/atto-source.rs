//! Restricted callable no-argument Bool/Int leaf, spill or mixed storage.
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
    leaf(blocks,ret,target,false,0,false,false,false)
}

/// Opt-in verified spill reuse. The legacy unique-slot emitter remains available.
pub fn candidate_leaf_function_reusing_spills(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,true,0,false,false,false)
}

/// Opt-in two volatile GPRs plus verified same-kind spill reuse.
/// No calls; R8/R9 or X8/X9 are disjoint from the transfer temporary and return register.
pub fn candidate_leaf_function_mixed(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,true,2,false,false,false)
}

/// Opt-in direct scalar copies using the verified mixed allocation.
/// Preserve the staged mixed mode for differential comparison.
pub fn candidate_leaf_function_mixed_direct(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,true,2,true,false,false)
}

/// Opt-in direct literal writes and same-block spill-copy rematerialization.
/// No constant facts are inferred through phis or across block boundaries.
pub fn candidate_leaf_function_mixed_constants(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,true,2,true,true,false)
}

/// Opt-in unanimous phi facts on the verified forward CFG. No edge pruning
/// in the certificates: retain all original blocks and all edge-copy bundles.
pub fn candidate_leaf_function_mixed_phi_constants(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    leaf(blocks,ret,target,true,2,true,true,true)
}

/// Prune proven-untaken edges in a verified forward Bool/Int CFG.
/// Keep original SSA value IDs; renumber block IDs and filter phi inputs by
/// surviving *edges*, not just live predecessor blocks. No dead-definition
/// removal or cyclic CFG support. Validate input even if a block will be dead.
pub fn candidate_prune_scalar_cfg(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind)->R<Vec<CandidateSsaBlock>>{
    use CandidateScalarKind::*;
    use CandidateSsaExit::*;
    use CandidateSsaExpr as E;
    candidate_ssa_liveness(blocks,ret)?;
    if ret==Float{return Err(reject());}
    for (i,b) in blocks.iter().enumerate(){
        if b.phis.iter().any(|p|p.kind==Float)||b.defs.iter().any(|d|matches!(d.expr,E::FloatBits(_)|E::Copy{kind:Float,..})){return Err(reject());}
        match b.exit{
            Goto(t) if t<=i=>return Err(reject()),
            Branch{yes,no,..} if yes<=i||no<=i=>return Err(reject()),
            _=>{}
        }
    }
    let n=blocks.len();
    let mut reachable=vec![false;n];reachable[0]=true;
    let mut edges=BTreeSet::<(usize,usize)>::new();
    let mut known=BTreeMap::<u32,i64>::new();
    let mut exits=vec![None;n];
    for (i,b) in blocks.iter().enumerate(){
        if !reachable[i]{continue;}
        for phi in &b.phis{
            let incoming=phi.incoming.iter().filter(|&&(pred,_)|edges.contains(&(pred,i))).collect::<Vec<_>>();
            let &(_,first)=incoming.first().copied().ok_or_else(reject)?;
            if let Some(v)=known.get(&first).copied(){
                if incoming.iter().all(|&&(_,id)|known.get(&id)==Some(&v)){
                    known.insert(phi.result,v);
                }
            }
        }
        for d in &b.defs{
            let value=match d.expr{
                E::Bool(v)=>Some(if v{1}else{0}),
                E::Int(v)=>Some(v),
                E::Copy{source,..}=>known.get(&source).copied(),
                E::FloatBits(_)=>return Err(reject()),
            };
            if let Some(v)=value{known.insert(d.result,v);}
        }
        let exit=match b.exit{
            Branch{condition,yes,no}=>match known.get(&condition).copied(){
                Some(0)=>Goto(no),Some(1)=>Goto(yes),Some(_)=>return Err(reject()),None=>b.exit,
            },
            _=>b.exit,
        };
        exits[i]=Some(exit);
        let successors=match exit{Return(_)=>vec![],Goto(t)=>vec![t],Branch{yes,no,..}=>vec![yes,no]};
        for t in successors{edges.insert((i,t));reachable[t]=true;}
    }
    let mut remap=vec![None;n];let mut count=0usize;
    for i in 0..n{if reachable[i]{remap[i]=Some(count);count+=1;}}
    let mapped=|i:usize|remap.get(i).copied().flatten().ok_or_else(reject);
    let mut out=Vec::with_capacity(count);
    for (i,b) in blocks.iter().enumerate(){
        if !reachable[i]{continue;}
        let mut phis=Vec::with_capacity(b.phis.len());
        for p in &b.phis{
            let mut incoming=Vec::new();
            for &(pred,id) in &p.incoming{
                if edges.contains(&(pred,i)){incoming.push((mapped(pred)?,id));}
            }
            if incoming.is_empty(){return Err(reject());}
            phis.push(CandidateSsaPhi{result:p.result,kind:p.kind,incoming});
        }
        let exit=match exits[i].ok_or_else(reject)?{
            Return(v)=>Return(v),Goto(t)=>Goto(mapped(t)?),
            Branch{condition,yes,no}=>Branch{condition,yes:mapped(yes)?,no:mapped(no)?},
        };
        out.push(CandidateSsaBlock{phis,defs:b.defs.clone(),exit});
    }
    // Recompute all liveness and verify the compacted CFG before returning.
    candidate_ssa_liveness(&out,ret)?;
    Ok(out)
}

/// Seventh opt-in mode: rebuild allocation and every certificate from pruned SSA.
pub fn candidate_leaf_function_mixed_pruned(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    let pruned=candidate_prune_scalar_cfg(blocks,ret)?;
    leaf(&pruned,ret,target,true,2,true,true,true)
}

/// Remove only pure, unused scalar definitions from an already verified
/// forward Bool/Int CFG. Every return and branch condition is a root.
/// Phi dependencies include ALL surviving predecessor operands.
/// Reject unsupported operations even when their results are unused.
pub fn candidate_eliminate_dead_scalar_defs(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind)->R<Vec<CandidateSsaBlock>>{
    use CandidateScalarKind::*;
    use CandidateSsaExit::*;
    use CandidateSsaExpr as E;
    candidate_ssa_liveness(blocks,ret)?;
    if ret==Float{return Err(reject());}
    let mut deps=BTreeMap::<u32,Vec<u32>>::new();
    let mut work=Vec::<u32>::new();
    for (i,b) in blocks.iter().enumerate(){
        match b.exit{
            Goto(t) if t<=i=>return Err(reject()),
            Branch{yes,no,..} if yes<=i||no<=i=>return Err(reject()),
            Return(v)=>work.push(v),
            Branch{condition,..}=>work.push(condition),
            _=>{}
        }
        for phi in &b.phis{
            if phi.kind==Float{return Err(reject());}
            deps.insert(phi.result,phi.incoming.iter().map(|&(_,id)|id).collect());
        }
        for d in &b.defs{
            let inputs=match d.expr{
                E::Bool(_)|E::Int(_)=>vec![],
                E::Copy{source,kind} if kind!=Float=>vec![source],
                _=>return Err(reject()),
            };
            deps.insert(d.result,inputs);
        }
    }
    let mut live=BTreeSet::<u32>::new();
    while let Some(id)=work.pop(){
        if live.insert(id){
            work.extend(deps.get(&id).ok_or_else(reject)?.iter().copied());
        }
    }
    let out=blocks.iter().map(|b|CandidateSsaBlock{
        phis:b.phis.iter().filter(|p|live.contains(&p.result)).cloned().collect(),
        defs:b.defs.iter().filter(|d|live.contains(&d.result)).cloned().collect(),
        exit:b.exit,
    }).collect::<Vec<_>>();
    candidate_ssa_liveness(&out,ret)?;
    Ok(out)
}

/// Eighth opt-in mode: prune unreachable edges, remove unused pure values,
/// and rebuild liveness, allocation, frame and edge-transfer certificates.
pub fn candidate_leaf_function_mixed_dead_defs(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    let pruned=candidate_prune_scalar_cfg(blocks,ret)?;
    let reduced=candidate_eliminate_dead_scalar_defs(&pruned,ret)?;
    leaf(&reduced,ret,target,true,2,true,true,true)
}

/// Resolve ordinary copies and phis whose incoming representatives are
/// identical (including single-predecessor phis). Only verified forward
/// pure Bool/Int SSA is admitted. Preserve the CFG and original value IDs
/// for remaining definitions; revalidate dominance and types after rewrite.
pub fn candidate_propagate_scalar_copies(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind)->R<Vec<CandidateSsaBlock>>{
    use CandidateSsaExit::*;
    use CandidateSsaExpr as E;
    // Also rejects unsupported operations even if they would be dead.
    let input=candidate_eliminate_dead_scalar_defs(blocks,ret)?;
    let mut reps=BTreeMap::<u32,u32>::new();
    let mut out=Vec::with_capacity(input.len());
    for b in &input{
        let mut phis=Vec::new();
        for p in &b.phis{
            let incoming=p.incoming.iter().map(|&(pred,id)|
                reps.get(&id).copied().map(|r|(pred,r)).ok_or_else(reject)
            ).collect::<R<Vec<_>>>()?;
            let first=incoming.first().ok_or_else(reject)?.1;
            if incoming.iter().all(|&(_,id)|id==first){
                reps.insert(p.result,first);
            }else{
                reps.insert(p.result,p.result);
                phis.push(CandidateSsaPhi{result:p.result,kind:p.kind,incoming});
            }
        }
        let mut defs=Vec::new();
        for d in &b.defs{
            match d.expr{
                E::Copy{source,..}=>{
                    let r=*reps.get(&source).ok_or_else(reject)?;
                    reps.insert(d.result,r);
                }
                E::Bool(_)|E::Int(_)=>{
                    reps.insert(d.result,d.result);
                    defs.push(d.clone());
                }
                _=>return Err(reject()),
            }
        }
        let representative=|id:u32|reps.get(&id).copied().ok_or_else(reject);
        let exit=match b.exit{
            Return(v)=>Return(representative(v)?),
            Branch{condition,yes,no}=>Branch{condition:representative(condition)?,yes,no},
            Goto(t)=>Goto(t),
        };
        out.push(CandidateSsaBlock{phis,defs,exit});
    }
    candidate_ssa_liveness(&out,ret)?;
    candidate_eliminate_dead_scalar_defs(&out,ret)
}

/// Ninth opt-in mode: prune, propagate transitive copies and redundant
/// phis, remove unused definitions and rebuild every physical certificate.
pub fn candidate_leaf_function_mixed_copy_propagation(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    let pruned=candidate_prune_scalar_cfg(blocks,ret)?;
    let reduced=candidate_propagate_scalar_copies(&pruned,ret)?;
    leaf(&reduced,ret,target,true,2,true,true,true)
}

// Internal pass: input has already undergone pure forward SSA validation.
// Fuse only an unconditional edge into a uniquely entered, phi-free block.
// Chains may be noncontiguous in block order; surviving phi predecessors are
// remapped to the fused block, and the resulting SSA is verified again.
fn fuse_linear_scalar_blocks(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind)->R<Vec<CandidateSsaBlock>>{
    use CandidateSsaExit::*;
    candidate_ssa_liveness(blocks,ret)?;
    let n=blocks.len();
    let mut predecessors=vec![0usize;n];
    for (i,b) in blocks.iter().enumerate(){
        let targets=match b.exit{
            Goto(t) if t>i=>vec![t],
            Branch{yes,no,..} if yes>i&&no>i=>vec![yes,no],
            Return(_)=>vec![],
            _=>return Err(reject()),
        };
        for t in targets{predecessors[t]+=1;}
    }
    let mut owner=(0..n).collect::<Vec<_>>();
    for (i,b) in blocks.iter().enumerate(){
        if let Goto(t)=b.exit{
            if predecessors[t]==1&&blocks[t].phis.is_empty(){owner[t]=owner[i];}
        }
    }
    let mut remap=vec![0usize;n];
    let mut out=Vec::<CandidateSsaBlock>::new();
    for (i,b) in blocks.iter().enumerate(){
        if owner[i]==i{
            remap[i]=out.len();out.push(b.clone());
        }else{
            remap[i]=remap[owner[i]];
            let group=&mut out[remap[i]];
            group.defs.extend(b.defs.iter().copied());
            group.exit=b.exit;
        }
    }
    for b in &mut out{
        for p in &mut b.phis{
            for (pred,_) in &mut p.incoming{*pred=remap[*pred];}
        }
        b.exit=match b.exit{
            Return(v)=>Return(v),Goto(t)=>Goto(remap[t]),
            Branch{condition,yes,no}=>Branch{condition,yes:remap[yes],no:remap[no]},
        };
    }
    candidate_ssa_liveness(&out,ret)?;
    Ok(out)
}

// No pass may increase or merely rearrange the bounded structural measure.
// Each actual rewrite removes a branch, block or definition.
fn scalar_optimization_measure(blocks:&[CandidateSsaBlock])->usize{
    blocks.len()+blocks.iter().map(|b|b.phis.len()+b.defs.len()
        +(if matches!(b.exit,CandidateSsaExit::Branch{..}){1}else{0})).sum::<usize>()
}

/// Compose verified forward pure scalar transformations to structural equality.
/// The initial measure is <=384 (128 blocks, 128 values, 128 branches).
/// No cyclic CFG, effects, floating point, or speculative rewrites are admitted.
pub fn candidate_optimize_scalar_fixed_point(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind)->R<Vec<CandidateSsaBlock>>{
    candidate_ssa_liveness(blocks,ret)?;
    let mut current=blocks.to_vec();
    let budget=scalar_optimization_measure(&current);
    for _ in 0..=budget{
        let pruned=candidate_prune_scalar_cfg(&current,ret)?;
        let propagated=candidate_propagate_scalar_copies(&pruned,ret)?;
        let next=fuse_linear_scalar_blocks(&propagated,ret)?;
        if next==current{return Ok(next);}
        if scalar_optimization_measure(&next)>=scalar_optimization_measure(&current){return Err(reject());}
        current=next;
    }
    Err(reject())
}

/// Tenth opt-in mode: compose shrinking rewrites to a verified fixed point.
pub fn candidate_leaf_function_mixed_fixed_point(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget)->R<CandidateLeafFunction>{
    let reduced=candidate_optimize_scalar_fixed_point(blocks,ret)?;
    leaf(&reduced,ret,target,true,2,true,true,true)
}

fn leaf(blocks:&[CandidateSsaBlock],ret:CandidateScalarKind,target:CandidateTarget,reuse:bool,integer_cap:usize,direct:bool,constants:bool,phi_constants:bool)->R<CandidateLeafFunction>{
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
    let a=if reuse {candidate_allocate_ssa_reusing_spills(blocks,ret,integer_cap,0,n)?}
        else {CandidateAllocation{values:l.values,cells:(0..n).map(|i|CandidateCell::Spill(i as u8)).collect()}};
    let e=candidate_schedule_assigned_edges(blocks,ret,integer_cap,0,n,&a,reuse)?;
    let f=candidate_stack_frame(blocks,ret,integer_cap,0,n,&a,reuse,&e,1040)?;
    let t=candidate_lower_typed_edges(blocks,ret,integer_cap,0,n,&a,reuse,&e,1040,&f,true,false)?;
    let x=target==CandidateTarget::X86_64SysV;
    let p=CandidateRegisterProfile{target,integer:if integer_cap==2{vec![8,9]}else{vec![]},float:vec![],integer_temp:Some(if x{11}else{17}),float_temp:None};
    let edge_code=candidate_assembly_edges(blocks,ret,integer_cap,0,n,&a,reuse,&e,1040,&f,&p,&t)?;
    let cell=|id:u32|->R<CandidateCell>{
        let i=a.values.binary_search(&id).map_err(|_|reject())?;
        Ok(a.cells[i])
    };
    let offset=|id:u8,kind:CandidateScalarKind|->R<u32>{
        f.slots.iter().find(|s|s.id==id&&s.kind==kind).map(|s|s.offset).ok_or_else(reject)
    };
    // All ordinary transfers use one reserved whole-GPR temporary.
    // Register Bool values are canonical 0/1; memory Bool occupies one byte.
    let load=|id:u32,kind:CandidateScalarKind|->R<String>{
        match cell(id)? {
            CandidateCell::Integer(r)=>{
                let root=p.integer.get(r as usize).ok_or_else(reject)?;
                Ok(if x{format!("movq %r{root}, %r11")}else{format!("mov x17, x{root}")})
            }
            CandidateCell::Spill(s)=>{
                let off=offset(s,kind)?;
                Ok(if x{if kind==Bool{format!("movzbq {off}(%rsp), %r11")}else{format!("movq {off}(%rsp), %r11")}}
                    else if kind==Bool{format!("ldrb w17, [sp, #{off}]")}else{format!("ldr x17, [sp, #{off}]")})
            }
            _=>Err(reject()),
        }
    };
    let store=|id:u32,kind:CandidateScalarKind|->R<String>{
        match cell(id)? {
            CandidateCell::Integer(r)=>{
                let root=p.integer.get(r as usize).ok_or_else(reject)?;
                Ok(if x{format!("movq %r11, %r{root}")}else{format!("mov x{root}, x17")})
            }
            CandidateCell::Spill(s)=>{
                let off=offset(s,kind)?;
                Ok(if x{if kind==Bool{format!("movb %r11b, {off}(%rsp)")}else{format!("movq %r11, {off}(%rsp)")}}
                    else if kind==Bool{format!("strb w17, [sp, #{off}]")}else{format!("str x17, [sp, #{off}]")})
            }
            _=>Err(reject()),
        }
    };
    // Return None when a direct literal write cannot be encoded without staging.
    let literal=|id:u32,kind:CandidateScalarKind,v:i64|->R<Option<Vec<String>>>{
        if kind==Bool && v!=0 && v!=1 {return Err(reject());}
        match cell(id)? {
            CandidateCell::Integer(r)=>{
                let root=p.integer.get(r as usize).ok_or_else(reject)?;
                if x {return Ok(Some(vec![format!("movabsq ${v}, %r{root}")]));}
                if kind==Bool {return Ok(Some(vec![format!("mov w{root}, #{v}")]));}
                let bits=v as u64;
                let mut out=vec![format!("movz x{root}, #{}",bits&65535)];
                for sh in [16,32,48]{out.push(format!("movk x{root}, #{}, lsl #{sh}",(bits>>sh)&65535));}
                Ok(Some(out))
            }
            CandidateCell::Spill(s)=>{
                let off=offset(s,kind)?;
                if x&&kind==Bool {return Ok(Some(vec![format!("movb ${v}, {off}(%rsp)")]));}
                // x86-64 MOV r/m64, imm32 sign-extends, so never truncate i64.
                if x&&v>=i32::MIN as i64&&v<=i32::MAX as i64 {
                    return Ok(Some(vec![format!("movq ${v}, {off}(%rsp)")]));
                }
                Ok(None)
            }
            _=>Err(reject()),
        }
    };
    let mut lines=vec![".text".to_owned(),".globl atto_candidate_leaf".to_owned(),"atto_candidate_leaf:".to_owned()];
    if f.size!=0{lines.push(if x{format!("subq ${}, %rsp",f.size)}else{format!("sub sp, sp, #{}",f.size)});}
    // Facts are keyed by unique verified SSA IDs. Forward block order and
    // the SSA verifier ensure all incoming definitions have been visited.
    let mut known=BTreeMap::<u32,i64>::new();
    for (i,b) in blocks.iter().enumerate(){
        lines.push(format!(".Lblock{i}:"));
        if !phi_constants {known.clear();}
        else {
            for phi in &b.phis {
                if let Some(v)=phi.incoming.first().and_then(|&(_,id)|known.get(&id)).copied(){
                    // Unknown or disagreeing incoming facts fail closed, including
                    // predecessors made unreachable by a proven constant condition.
                    if phi.incoming.iter().all(|&(_,id)|known.get(&id)==Some(&v)){
                        known.insert(phi.result,v);
                    }
                }
            }
        }
        for d in &b.defs{
            let fact=match d.expr {
                E::Bool(v)=>Some(if v{1}else{0}),
                E::Int(v)=>Some(v),
                E::Copy{source,..}=>known.get(&source).copied(),
                E::FloatBits(_)=>None,
            };
            if constants {
                if let Some(v)=fact {
                    known.insert(d.result,v);
                    let kind=match d.expr {
                        E::Bool(_)=>Some(Bool),
                        E::Int(_)=>Some(Int),
                        E::Copy{source,kind}=>{
                            // Only replace a distinct spill-to-spill copy; same-cell
                            // and direct register copies are already at most one instruction.
                            let s=cell(source)?;let t=cell(d.result)?;
                            if s!=t&&matches!(s,CandidateCell::Spill(_))&&matches!(t,CandidateCell::Spill(_)){Some(kind)}else{None}
                        }
                        E::FloatBits(_)=>None,
                    };
                    if let Some(kind)=kind {
                        if let Some(ops)=literal(d.result,kind,v)? {lines.extend(ops);continue;}
                    }
                }
            }
            match d.expr{
                E::Bool(v)=>{
                    let v=u8::from(v);
                    lines.push(if x{format!("movq ${v}, %r11")}else{format!("mov w17, #{v}")});
                    lines.push(store(d.result,Bool)?);
                }
                E::Int(v)=>{
                    if x{lines.push(format!("movabsq ${v}, %r11"));}
                    else{
                        let bits=v as u64;
                        lines.push(format!("movz x17, #{}",bits&65535));
                        for sh in [16,32,48]{lines.push(format!("movk x17, #{}, lsl #{sh}",(bits>>sh)&65535));}
                    }
                    lines.push(store(d.result,Int)?);
                }
                E::Copy{source,kind}=>{
                    // This is an ordinary SSA copy, not a parallel phi bundle.
                    // The allocation certificate has already checked all live/write
                    // sets. Same-cell copies preserve a canonical Bool or i64.
                    if direct {
                        let s=cell(source)?;
                        let dst=cell(d.result)?;
                        if s==dst {continue;}
                        let root=|r:u8|p.integer.get(r as usize).copied().ok_or_else(reject);
                        let instruction=match (s,dst) {
                            (CandidateCell::Integer(r),CandidateCell::Integer(q))=>{
                                let (r,q)=(root(r)?,root(q)?);
                                Some(if x{format!("movq %r{r}, %r{q}")}else{format!("mov x{q}, x{r}")})
                            }
                            (CandidateCell::Integer(r),CandidateCell::Spill(q))=>{
                                let r=root(r)?;let off=offset(q,kind)?;
                                Some(if x{if kind==Bool{format!("movb %r{r}b, {off}(%rsp)")}else{format!("movq %r{r}, {off}(%rsp)")}}
                                    else if kind==Bool{format!("strb w{r}, [sp, #{off}]")}else{format!("str x{r}, [sp, #{off}]")})
                            }
                            (CandidateCell::Spill(r),CandidateCell::Integer(q))=>{
                                let off=offset(r,kind)?;let q=root(q)?;
                                Some(if x{if kind==Bool{format!("movzbq {off}(%rsp), %r{q}")}else{format!("movq {off}(%rsp), %r{q}")}}
                                    else if kind==Bool{format!("ldrb w{q}, [sp, #{off}]")}else{format!("ldr x{q}, [sp, #{off}]")})
                            }
                            (CandidateCell::Spill(_),CandidateCell::Spill(_))=>None,
                            _=>return Err(reject()),
                        };
                        if let Some(instruction)=instruction {
                            lines.push(instruction);
                            continue;
                        }
                    }
                    lines.push(load(source,kind)?);
                    lines.push(store(d.result,kind)?);
                }
                E::FloatBits(_)=>return Err(reject()),
            }
        }
        match b.exit {
            Return(v)=>{
                lines.push(load(v,ret)?);
                lines.push(if x{"movq %r11, %rax".to_owned()}else{"mov x0, x17".to_owned()});
                if f.size!=0{lines.push(if x{format!("addq ${}, %rsp",f.size)}else{format!("add sp, sp, #{}",f.size)});}
                lines.push("ret".to_owned());
            }
            Goto(j)=>lines.push(if x{format!("jmp .Ledge{i}_{j}")}else{format!("b .Ledge{i}_{j}")}),
            Branch{condition,yes,no}=>{
                if phi_constants {
                    if let Some(&v)=known.get(&condition){
                        let target=match v {0=>no,1=>yes,_=>return Err(reject())};
                        lines.push(if x{format!("jmp .Ledge{i}_{target}")}else{format!("b .Ledge{i}_{target}")});
                        continue;
                    }
                }
                lines.push(load(condition,Bool)?);
                if x{lines.push("testq %r11, %r11".to_owned());lines.push(format!("jne .Ledge{i}_{yes}"));lines.push(format!("jmp .Ledge{i}_{no}"));}
                else{lines.push(format!("cbnz w17, .Ledge{i}_{yes}"));lines.push(format!("b .Ledge{i}_{no}"));}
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
            let mixed=candidate_leaf_function_mixed(&b,k,target).unwrap();
            let direct=candidate_leaf_function_mixed_direct(&b,k,target).unwrap();
            assert_eq!(mixed.frame_size,0);
            assert_eq!(direct.frame_size,0);
            assert_eq!(mixed.assembly.lines().count()-direct.assembly.lines().count(),254);
            let constants=candidate_leaf_function_mixed_constants(&b,k,target).unwrap();
            assert_eq!(constants.frame_size,0);
            assert_eq!(direct.assembly.lines().count()-constants.assembly.lines().count(),1);
        }
    }
    #[test]
    fn unanimous_phi_fact_and_disagreement(){
        let k=CandidateScalarKind::Int;
        for a in [false,true]{for b in [false,true]{
            let blocks=vec![
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(false)}],exit:Branch{condition:1,yes:1,no:2}},
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:2,expr:E::Bool(a)}],exit:Goto(3)},
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:3,expr:E::Bool(b)}],exit:Goto(3)},
                CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:4,kind:CandidateScalarKind::Bool,incoming:vec![(1,2),(2,3)]}],defs:vec![CandidateSsaDef{result:5,expr:E::Copy{source:4,kind:CandidateScalarKind::Bool}}],exit:Branch{condition:5,yes:4,no:5}},
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:6,expr:E::Int(11)}],exit:Return(6)},
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:7,expr:E::Int(-17)}],exit:Return(7)},
            ];
            let old=candidate_leaf_function_mixed_constants(&blocks,k,CandidateTarget::X86_64SysV).unwrap();
            let new=candidate_leaf_function_mixed_phi_constants(&blocks,k,CandidateTarget::X86_64SysV).unwrap();
            assert_eq!(old.frame_size,new.frame_size);
            assert!(old.assembly.contains("jne .Ledge3_4"));
            assert_eq!(new.assembly.contains("jne .Ledge3_4"),a!=b);
            if a==b {assert!(new.assembly.contains(if a{"jmp .Ledge3_4"}else{"jmp .Ledge3_5"}));}
            assert!(new.assembly.contains(".Ledge3_4:")&&new.assembly.contains(".Ledge3_5:"));
        }}
    }
    #[test]
    fn prune_edge_even_when_predecessor_survives(){
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(true)}],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:2,expr:E::Bool(false)},CandidateSsaDef{result:3,expr:E::Int(99)}],exit:Branch{condition:2,yes:3,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:4,expr:E::Int(17)}],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:5,kind:k,incoming:vec![(1,3),(2,4)]}],defs:vec![],exit:Return(5)},
        ];
        let p=candidate_prune_scalar_cfg(&b,k).unwrap();
        assert_eq!(p.len(),4);
        assert!(matches!(p[0].exit,Goto(1))&&matches!(p[1].exit,Goto(2)));
        assert_eq!(p[3].phis[0].incoming,vec![(2,4)]);
        let mut bad=b.clone();bad[3].phis[0].incoming.pop();
        assert!(candidate_prune_scalar_cfg(&bad,k).is_err());
        for target in [CandidateTarget::X86_64SysV,CandidateTarget::Aarch64]{
            let f=candidate_leaf_function_mixed_pruned(&b,k,target).unwrap();
            assert!(!f.assembly.contains(".Ledge1_3:"));
        }
    }
    #[test]
    fn dead_phi_chain_and_live_branch_dependencies(){
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(true)}],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:2,expr:E::Int(17)},CandidateSsaDef{result:3,expr:E::Int(99)}],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:4,expr:E::Int(-19)},CandidateSsaDef{result:5,expr:E::Int(88)}],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![
                CandidateSsaPhi{result:6,kind:k,incoming:vec![(1,2),(2,4)]},
                CandidateSsaPhi{result:7,kind:k,incoming:vec![(1,3),(2,5)]},
            ],defs:vec![CandidateSsaDef{result:8,expr:E::Copy{source:7,kind:k}},CandidateSsaDef{result:9,expr:E::Copy{source:6,kind:k}}],exit:Return(9)},
        ];
        let reduced=candidate_eliminate_dead_scalar_defs(&b,k).unwrap();
        let l=candidate_ssa_liveness(&reduced,k).unwrap();
        assert_eq!(l.values,vec![1,2,4,6,9]);
        assert_eq!(reduced[3].phis.len(),1);
        assert_eq!(reduced[3].phis[0].incoming,vec![(1,2),(2,4)]);
        assert_eq!(candidate_ssa_liveness(&candidate_eliminate_dead_scalar_defs(&reduced,k).unwrap(),k).unwrap().values,l.values);
        let mut invalid=b.clone();
        invalid[3].defs[0].expr=E::Copy{source:999,kind:k};
        assert!(candidate_eliminate_dead_scalar_defs(&invalid,k).is_err());
        let mut unsupported=b.clone();
        unsupported[3].defs.push(CandidateSsaDef{result:10,expr:E::FloatBits(0)});
        assert!(candidate_eliminate_dead_scalar_defs(&unsupported,k).is_err());
        for target in [CandidateTarget::X86_64SysV,CandidateTarget::Aarch64]{
            assert_eq!(candidate_leaf_function_mixed_dead_defs(&b,k,target).unwrap().frame_size,0);
        }
    }
    #[test]
    fn copy_propagation_preserves_disagreeing_phi_and_removes_single_edge_phi(){
        let k=CandidateScalarKind::Int;
        for same in [false,true]{
            let b=vec![
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(true)},CandidateSsaDef{result:2,expr:E::Int(17)},CandidateSsaDef{result:3,expr:E::Int(-19)}],exit:Branch{condition:1,yes:1,no:2}},
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:4,expr:E::Copy{source:2,kind:k}}],exit:Goto(3)},
                CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:5,expr:E::Copy{source:if same{2}else{3},kind:k}}],exit:Goto(3)},
                CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:6,kind:k,incoming:vec![(1,4),(2,5)]}],defs:vec![CandidateSsaDef{result:7,expr:E::Copy{source:6,kind:k}}],exit:Goto(4)},
                CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:8,kind:k,incoming:vec![(3,7)]}],defs:vec![CandidateSsaDef{result:9,expr:E::Copy{source:8,kind:k}}],exit:Return(9)},
            ];
            let p=candidate_propagate_scalar_copies(&b,k).unwrap();
            assert!(p.iter().all(|x|x.defs.iter().all(|d|!matches!(d.expr,E::Copy{..}))));
            assert!(p[4].phis.is_empty());
            assert_eq!(p[3].phis.len(),if same{0}else{1});
            assert!(matches!(p[4].exit,Return(v) if v==if same{2}else{6}));
            if !same{assert_eq!(p[3].phis[0].incoming,vec![(1,2),(2,3)]);}
            let q=candidate_propagate_scalar_copies(&p,k).unwrap();
            assert_eq!(candidate_ssa_liveness(&p,k).unwrap(),candidate_ssa_liveness(&q,k).unwrap());
            let mut bad=b.clone();bad[4].defs[0].expr=E::Copy{source:999,kind:k};
            assert!(candidate_propagate_scalar_copies(&bad,k).is_err());
        }
    }
    #[test]
    fn fixed_point_fuses_noncontiguous_linear_chains(){
        let k=CandidateScalarKind::Int;
        let b=vec![
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:1,expr:E::Bool(false)}],exit:Branch{condition:1,yes:1,no:2}},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:2,expr:E::Int(17)}],exit:Goto(3)},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:3,expr:E::Int(-19)}],exit:Goto(4)},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:4,expr:E::Copy{source:2,kind:k}}],exit:Goto(5)},
            CandidateSsaBlock{phis:vec![],defs:vec![CandidateSsaDef{result:5,expr:E::Copy{source:3,kind:k}}],exit:Goto(5)},
            CandidateSsaBlock{phis:vec![CandidateSsaPhi{result:6,kind:k,incoming:vec![(3,4),(4,5)]}],defs:vec![],exit:Return(6)},
        ];
        let f=fuse_linear_scalar_blocks(&b,k).unwrap();
        assert_eq!(f.len(),4);
        assert_eq!(f[3].phis[0].incoming,vec![(1,4),(2,5)]);
        assert_eq!(fuse_linear_scalar_blocks(&f,k).unwrap(),f);
        let p=candidate_optimize_scalar_fixed_point(&b,k).unwrap();
        assert_eq!(p.len(),1);
        assert_eq!(p[0].defs,vec![CandidateSsaDef{result:3,expr:E::Int(-19)}]);
        assert_eq!(p[0].exit,Return(3));
        assert_eq!(candidate_optimize_scalar_fixed_point(&p,k).unwrap(),p);
        let mut bad=b.clone();bad[5].phis[0].incoming.pop();
        assert!(candidate_optimize_scalar_fixed_point(&bad,k).is_err());
        for target in [CandidateTarget::X86_64SysV,CandidateTarget::Aarch64]{
            let leaf=candidate_leaf_function_mixed_fixed_point(&b,k,target).unwrap();
            assert_eq!(leaf.frame_size,0);
            assert!(!leaf.assembly.contains(".Ledge"));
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
