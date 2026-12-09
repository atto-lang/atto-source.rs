//! Compiler-host candidate planning only; NOT executable lowering authority.
//! The typed producer must authenticate the scope, complete CFG/call graph,
//! ownership, lifetime, exceptional cleanup and allocation identity facts.
use crate::runtime_parking_effects::{infer_parking, CallableParking};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact { Unknown, Refuted, Proven }
#[derive(Clone, Copy, Debug)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op { Pure, Access, Call(usize), Exit, UnwindExit, Suspend, Escape, Invalidate, Unknown }
#[derive(Clone, Debug)]
pub struct Node { pub op:Op, pub successors:Vec<usize> }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision { RetainChecks, Candidate }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error { InvalidGraph, InvalidCalls }

/// Scope-level all-path gate. Edges must include exceptional paths; exits
/// explicitly leave the lexical scope. Loops are allowed (no liveness claim).
/// Never consumes an external index receipt as proof or emits guest code.
pub fn plan(evidence:Evidence,nodes:&[Node],calls:&[CallableParking])->Result<Decision,Error>{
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
    let effects=infer_parking(calls).map_err(|_|Error::InvalidCalls)?;
    if !evidence.complete(){return Ok(Decision::RetainChecks)}
    let mut seen=1u64;
    let mut work=vec![0usize];
    let mut access=false;
    let mut exit=false;
    while let Some(i)=work.pop(){
        let node=&nodes[i];
        match node.op{
            Op::Suspend|Op::Escape|Op::Invalidate|Op::Unknown=>return Ok(Decision::RetainChecks),
            Op::Call(j) if !effects[j].safe_with_exclusive_loan()=>return Ok(Decision::RetainChecks),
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

#[cfg(test)]
mod tests{
    use super::*;
    use crate::runtime_parking_effects::ParkingEffects;
    use Fact::*;
    fn evidence()->Evidence{Evidence{complete_cfg:Proven,complete_calls:Proven,
        whole_heap_exclusive:Proven,fixed_live_allocation:Proven,nonescaping:Proven,
        cleanup_complete:Proven,requested_extent:Proven}}
    fn node(op:Op,successors:&[usize])->Node{Node{op,successors:successors.to_vec()}}
    #[test]
    fn exclusive_lexical_plan_controls(){
        let good=[node(Op::Access,&[1,2]),node(Op::Exit,&[]),node(Op::UnwindExit,&[])];
        assert_eq!(plan(evidence(),&good,&[]),Ok(Decision::Candidate));
        for v in [Unknown,Refuted]{
            for field in 0..7{
                let mut e=evidence();
                match field{0=>e.complete_cfg=v,1=>e.complete_calls=v,2=>e.whole_heap_exclusive=v,
                    3=>e.fixed_live_allocation=v,4=>e.nonescaping=v,5=>e.cleanup_complete=v,
                    _=>e.requested_extent=v}
                assert_eq!(plan(e,&good,&[]),Ok(Decision::RetainChecks));
            }
        }
        for op in [Op::Suspend,Op::Escape,Op::Invalidate,Op::Unknown]{
            let bad=[node(Op::Access,&[1,2]),node(Op::Exit,&[]),node(op,&[1])];
            assert_eq!(plan(evidence(),&bad,&[]),Ok(Decision::RetainChecks));
        }
        let chain=[node(Op::Access,&[1]),node(Op::Call(0),&[2]),node(Op::Exit,&[])];
        for direct in [ParkingEffects{explicit_suspend:true,..Default::default()},
            ParkingEffects{runtime_park:true,..Default::default()},
            ParkingEffects{unresolved:true,..Default::default()}]{
            let calls=[CallableParking{direct:Default::default(),calls:vec![Some(1)]},
                CallableParking{direct,calls:vec![Some(0)]}];
            assert_eq!(plan(evidence(),&chain,&calls),Ok(Decision::RetainChecks));
        }
        let calls=[CallableParking{direct:Default::default(),calls:vec![None]}];
        assert_eq!(plan(evidence(),&chain,&calls),Ok(Decision::RetainChecks));
        let calls=[CallableParking{direct:Default::default(),calls:vec![Some(0)]}];
        assert_eq!(plan(evidence(),&chain,&calls),Ok(Decision::Candidate));
        assert_eq!(plan(evidence(),&chain,&[]),Err(Error::InvalidCalls));
        assert_eq!(plan(evidence(),&[node(Op::Access,&[])],&[]),Err(Error::InvalidGraph));
        assert_eq!(plan(evidence(),&[node(Op::Exit,&[0])],&[]),Err(Error::InvalidGraph));
        assert_eq!(plan(evidence(),&[node(Op::Access,&[0,0])],&[]),Err(Error::InvalidGraph));
        assert_eq!(plan(evidence(),&[node(Op::Access,&[0])],&[]),Ok(Decision::RetainChecks));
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
                let actual=plan(evidence(),&nodes,&[]);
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
