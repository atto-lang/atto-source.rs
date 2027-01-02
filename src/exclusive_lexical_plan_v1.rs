//! Compiler-host candidate planning only; NOT executable lowering authority.
//! The typed producer must authenticate the scope, complete CFG/call graph,
//! ownership, lifetime, exceptional cleanup and allocation identity facts.
use crate::runtime_parking_effects::{infer_parking, CallableParking, ParkingEffects};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact { Unknown, Refuted, Proven }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub complete_cfg: Fact,
    pub complete_calls: Fact,
    pub whole_heap_exclusive: Fact,
    pub fixed_live_allocation: Fact,
    pub nonescaping: Fact,
    pub cleanup_complete: Fact,
    pub requested_extent: Fact,
}
impl Evidence {
    fn complete(self)->bool {
        [self.complete_cfg,self.complete_calls,self.whole_heap_exclusive,
         self.fixed_live_allocation,self.nonescaping,self.cleanup_complete,
         self.requested_extent].iter().all(|&f|f==Fact::Proven)
    }
}
/// Per-call direct memory effects, independently authenticated by the typed
/// producer. Nonparking does not imply memory preservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallMemory {
    pub preserves_allocation: Fact,
    pub preserves_exclusivity: Fact,
    pub nonescaping: Fact,
    pub cleanup_complete: Fact,
}
impl CallMemory {
    fn complete(self)->bool {
        [self.preserves_allocation,self.preserves_exclusivity,self.nonescaping,
         self.cleanup_complete].iter().all(|&f|f==Fact::Proven)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op { Pure, Access, Call(usize), Exit, UnwindExit, Suspend, Escape, Invalidate, Unknown }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node { pub op:Op, pub successors:Vec<usize> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision { RetainChecks, Candidate }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { InvalidGraph, InvalidCalls }

/// Scope-level all-path gate. Edges must include exceptional paths; exits
/// explicitly leave the lexical scope. Loops are allowed (no liveness claim).
/// Never consumes an external index receipt as proof or emits guest code.
pub fn plan(evidence:Evidence,nodes:&[Node],calls:&[CallableParking],memory:&[CallMemory])->Result<Decision,Error>{
    let n=nodes.len();
    if n==0||n>64{return Err(Error::InvalidGraph)}
    for node in nodes {
        if node.successors.len()>n{return Err(Error::InvalidGraph)}
        let exit=matches!(node.op,Op::Exit|Op::UnwindExit);
        if exit!=node.successors.is_empty(){return Err(Error::InvalidGraph)}
        let mut seen=0u64;
        for &target in &node.successors{
            if target>=n||seen&(1u64<<target)!=0{return Err(Error::InvalidGraph)}
            seen|=1u64<<target;
        }
        if matches!(node.op,Op::Call(i) if i>=calls.len()){return Err(Error::InvalidCalls)}
    }
    if memory.len()!=calls.len(){return Err(Error::InvalidCalls)}
    // Validate graph budget and targets before cloning bounded call edges.
    let effects=infer_parking(calls).map_err(|_|Error::InvalidCalls)?;
    // Reuse the same transitive closure algorithm for an independent bit:
    // unresolved here means missing/refuted direct memory preservation.
    let memory_graph:Vec<_>=calls.iter().zip(memory).map(|(call,m)|CallableParking{
        direct:ParkingEffects{unresolved:!m.complete(),..Default::default()},
        calls:call.calls.clone(),
    }).collect();
    let memory_effects=infer_parking(&memory_graph).map_err(|_|Error::InvalidCalls)?;
    if !evidence.complete(){return Ok(Decision::RetainChecks)}
    let mut seen=1u64;
    let mut work=vec![0usize];
    let mut access=false;
    let mut exit=false;
    while let Some(i)=work.pop(){
        let node=&nodes[i];
        match node.op{
            Op::Suspend|Op::Escape|Op::Invalidate|Op::Unknown=>return Ok(Decision::RetainChecks),
            Op::Call(j) if !effects[j].safe_with_exclusive_loan() || memory_effects[j].unresolved=>return Ok(Decision::RetainChecks),
            Op::Access=>access=true,
            Op::Exit|Op::UnwindExit=>exit=true,
            _=>{}
        }
        for &j in &node.successors{
            if seen&(1u64<<j)==0{seen|=1u64<<j;work.push(j);}
        }
    }
    Ok(if access&&exit{Decision::Candidate}else{Decision::RetainChecks})
}


/// All identities are supplied by the trusted compiler snapshot owner.
/// Digests are opaque bindings, not proof of their authenticity. Zero denotes
/// missing identity; no serialized or external receipt is accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub source:[u8;32],
    pub compiler:[u8;32],
    pub dependencies:[u8;32],
    pub target:[u8;32],
    pub runtime_abi:[u8;32],
    pub scope:[u8;32],
}
impl Snapshot {
    fn complete(self)->bool{
        [self.source,self.compiler,self.dependencies,self.target,self.runtime_abi,self.scope]
            .iter().all(|d|*d!=[0;32])
    }
}

/// In-process candidate receipt. Full bounded input equality (including
/// unreachable rows) is deliberately conservative. No digest-only cache
/// acceptance; a matching receipt is still not executable lowering authority.
pub struct CandidateReceipt {
    snapshot:Snapshot,
    evidence:Evidence,
    nodes:Vec<Node>,
    calls:Vec<(ParkingEffects,Vec<Option<usize>>)>,
    memory:Vec<CallMemory>,
}
impl CandidateReceipt {
    pub fn issue(snapshot:Snapshot,evidence:Evidence,nodes:&[Node],
        calls:&[CallableParking],memory:&[CallMemory])->Result<Option<Self>,Error>{
        if !snapshot.complete() || plan(evidence,nodes,calls,memory)?!=Decision::Candidate {
            return Ok(None);
        }
        // plan validated the bounds before these copies.
        Ok(Some(Self{snapshot,evidence,nodes:nodes.to_vec(),
            calls:calls.iter().map(|c|(c.direct,c.calls.clone())).collect(),
            memory:memory.to_vec()}))
    }
    pub fn matches(&self,snapshot:Snapshot,evidence:Evidence,nodes:&[Node],
        calls:&[CallableParking],memory:&[CallMemory])->bool{
        snapshot.complete() && self.snapshot==snapshot && self.evidence==evidence
            && self.nodes.as_slice()==nodes && self.memory.as_slice()==memory
            && self.calls.len()==calls.len()
            && self.calls.iter().zip(calls).all(|((direct,edges),current)|
                *direct==current.direct && edges==&current.calls)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use Fact::*;
    fn evidence()->Evidence{Evidence{complete_cfg:Proven,complete_calls:Proven,
        whole_heap_exclusive:Proven,fixed_live_allocation:Proven,nonescaping:Proven,
        cleanup_complete:Proven,requested_extent:Proven}}
    fn memory()->CallMemory{CallMemory{preserves_allocation:Proven,preserves_exclusivity:Proven,nonescaping:Proven,cleanup_complete:Proven}}
    fn node(op:Op,successors:&[usize])->Node{Node{op,successors:successors.to_vec()}}
    #[test]
    fn exclusive_receipt_snapshot_and_input_invalidation(){
        let stamp=Snapshot{source:[1;32],compiler:[2;32],dependencies:[3;32],
            target:[4;32],runtime_abi:[5;32],scope:[6;32]};
        let nodes=[node(Op::Access,&[1]),node(Op::Call(0),&[2]),node(Op::Exit,&[])];
        let mut calls=[CallableParking{direct:Default::default(),calls:vec![Some(1)]},
            CallableParking{direct:Default::default(),calls:vec![Some(0)]}];
        let mem=[memory(),memory()];
        let receipt=CandidateReceipt::issue(stamp,evidence(),&nodes,&calls,&mem).unwrap().unwrap();
        assert!(receipt.matches(stamp,evidence(),&nodes,&calls,&mem));
        for field in 0..6{
            for value in [[0;32],[9;32]]{
                let mut current=stamp;
                match field{0=>current.source=value,1=>current.compiler=value,
                    2=>current.dependencies=value,3=>current.target=value,
                    4=>current.runtime_abi=value,_=>current.scope=value}
                assert!(!receipt.matches(current,evidence(),&nodes,&calls,&mem));
                if value==[0;32]{assert!(CandidateReceipt::issue(current,evidence(),&nodes,&calls,&mem).unwrap().is_none());}
            }
        }
        let mut e=evidence();e.cleanup_complete=Unknown;
        assert!(!receipt.matches(stamp,e,&nodes,&calls,&mem));
        let mut altered=nodes.clone();altered[0].successors.push(2);
        assert!(!receipt.matches(stamp,evidence(),&altered,&calls,&mem));
        altered=nodes.clone();altered[0].op=Op::Pure;
        assert!(!receipt.matches(stamp,evidence(),&altered,&calls,&mem));
        let mut altered_mem=mem;altered_mem[1].preserves_allocation=Refuted;
        assert!(!receipt.matches(stamp,evidence(),&nodes,&calls,&altered_mem));
        assert!(CandidateReceipt::issue(stamp,evidence(),&nodes,&calls,&altered_mem).unwrap().is_none());
        calls[1].direct.runtime_park=true;
        assert!(!receipt.matches(stamp,evidence(),&nodes,&calls,&mem));
        assert!(CandidateReceipt::issue(stamp,evidence(),&nodes,&calls,&mem).unwrap().is_none());
        calls[1].direct.runtime_park=false;calls[1].calls.clear();
        assert!(!receipt.matches(stamp,evidence(),&nodes,&calls,&mem));
        assert!(!receipt.matches(stamp,evidence(),&nodes,&calls[..1],&mem));
        assert!(!receipt.matches(stamp,evidence(),&nodes,&calls,&mem[..1]));
        println!("EXCLUSIVE_RECEIPT_INVALIDATION_PASS");
    }
    #[test]
    fn exclusive_lexical_plan_controls(){
        let good=[node(Op::Access,&[1,2]),node(Op::Exit,&[]),node(Op::UnwindExit,&[])];
        assert_eq!(plan(evidence(),&good,&[],&[]),Ok(Decision::Candidate));
        for v in [Unknown,Refuted]{
            for field in 0..7{
                let mut e=evidence();
                match field{0=>e.complete_cfg=v,1=>e.complete_calls=v,2=>e.whole_heap_exclusive=v,
                    3=>e.fixed_live_allocation=v,4=>e.nonescaping=v,5=>e.cleanup_complete=v,
                    _=>e.requested_extent=v}
                assert_eq!(plan(e,&good,&[],&[]),Ok(Decision::RetainChecks));
            }
        }
        for op in [Op::Suspend,Op::Escape,Op::Invalidate,Op::Unknown]{
            let bad=[node(Op::Access,&[1,2]),node(Op::Exit,&[]),node(op,&[1])];
            assert_eq!(plan(evidence(),&bad,&[],&[]),Ok(Decision::RetainChecks));
        }
        let chain=[node(Op::Access,&[1]),node(Op::Call(0),&[2]),node(Op::Exit,&[])];
        for direct in [ParkingEffects{explicit_suspend:true,..Default::default()},
            ParkingEffects{runtime_park:true,..Default::default()},
            ParkingEffects{unresolved:true,..Default::default()}]{
            let calls=[CallableParking{direct:Default::default(),calls:vec![Some(1)]},
                CallableParking{direct,calls:vec![Some(0)]}];
            assert_eq!(plan(evidence(),&chain,&calls,&vec![memory();calls.len()]),Ok(Decision::RetainChecks));
        }
        let calls=[CallableParking{direct:Default::default(),calls:vec![None]}];
        assert_eq!(plan(evidence(),&chain,&calls,&vec![memory();calls.len()]),Ok(Decision::RetainChecks));
        // A nonparking call can still invalidate storage, escape a reference
        // or leave cleanup incomplete, including through recursive callees.
        let recursive=[CallableParking{direct:Default::default(),calls:vec![Some(1)]},
            CallableParking{direct:Default::default(),calls:vec![Some(0)]}];
        for fact in [Unknown,Refuted]{
            for field in 0..4{
                let mut m=memory();
                match field{0=>m.preserves_allocation=fact,1=>m.preserves_exclusivity=fact,
                    2=>m.nonescaping=fact,_=>m.cleanup_complete=fact}
                assert_eq!(plan(evidence(),&chain,&recursive,&[memory(),m]),Ok(Decision::RetainChecks));
            }
        }
        assert_eq!(plan(evidence(),&chain,&recursive,&[memory(),memory()]),Ok(Decision::Candidate));
        let calls=[CallableParking{direct:Default::default(),calls:vec![Some(0)]}];
        assert_eq!(plan(evidence(),&chain,&calls,&vec![memory();calls.len()]),Ok(Decision::Candidate));
        assert_eq!(plan(evidence(),&chain,&calls,&[]),Err(Error::InvalidCalls));
        assert_eq!(plan(evidence(),&chain,&[],&[]),Err(Error::InvalidCalls));
        assert_eq!(plan(evidence(),&[node(Op::Access,&[])],&[],&[]),Err(Error::InvalidGraph));
        assert_eq!(plan(evidence(),&[node(Op::Exit,&[0])],&[],&[]),Err(Error::InvalidGraph));
        assert_eq!(plan(evidence(),&[node(Op::Access,&[0,0])],&[],&[]),Err(Error::InvalidGraph));
        assert_eq!(plan(evidence(),&[node(Op::Access,&[0])],&[],&[]),Ok(Decision::RetainChecks));
    }
    #[test]
    fn exclusive_lexical_plan_exhaustive(){
        let ops=[Op::Pure,Op::Access,Op::Exit,Op::UnwindExit,Op::Suspend,Op::Escape,Op::Invalidate,Op::Unknown];
        let(mut valid,mut admitted)=(0usize,0usize);
        for mask in 0u16..512{
            for a in ops{for b in ops{for c in ops{
                let nodes:Vec<_>=[a,b,c].into_iter().enumerate().map(|(i,op)|
                    Node{op,successors:(0..3).filter(|&j|mask&(1<<(3*i+j))!=0).collect()}).collect();
                let well_formed=nodes.iter().all(|n|matches!(n.op,Op::Exit|Op::UnwindExit)==n.successors.is_empty());
                let actual=plan(evidence(),&nodes,&[],&[]);
                if !well_formed{assert_eq!(actual,Err(Error::InvalidGraph));continue;}
                valid+=1;
                // Independent transitive closure; no worklist.
                let mut reach=[[false;3];3];
                for i in 0..3{reach[i][i]=true;for &j in &nodes[i].successors{reach[i][j]=true;}}
                for k in 0..3{for i in 0..3{for j in 0..3{if reach[i][k]&&reach[k][j]{reach[i][j]=true;}}}}
                let safe=(0..3).filter(|&i|reach[0][i]).all(|i|matches!(nodes[i].op,Op::Pure|Op::Access|Op::Exit|Op::UnwindExit));
                let has_access=(0..3).any(|i|reach[0][i]&&nodes[i].op==Op::Access);
                let has_exit=(0..3).any(|i|reach[0][i]&&matches!(nodes[i].op,Op::Exit|Op::UnwindExit));
                let expected=if safe&&has_access&&has_exit{admitted+=1;Decision::Candidate}else{Decision::RetainChecks};
                assert_eq!(actual,Ok(expected));
            }}}
        }
        println!("EXCLUSIVE_PLAN_PASS valid={valid} admitted={admitted}");
    }
}
