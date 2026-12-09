//! Bounded, diagnostic-only projection of the actual checked guest IR.
//! No lexical declaration ordinal, nominal type identity, feasibility,
//! obligation discharge or source-to-lowering proof is asserted.
use crate::{check::{TExpr,TProgram,TStmt},sha256::hex_digest,Diagnostic,Pos};
use std::collections::VecDeque;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind { Step, Throw, Raise, Return, Propagate, Gap }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Node { pub kind:Kind, pub targets:Vec<usize> }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Census {
    pub source_sha256:String,
    pub guest_sha256:String,
    /// Checked IR ordinal, NOT a source declaration key.
    pub function_index:u32,
    pub function_name:String,
    pub nodes:Vec<Node>,
}
impl Census {
    pub fn complete(&self)->bool{false}
    pub fn proof_available(&self)->bool{false}
    pub fn unknown_remainder(&self)->bool{true}
}
pub(crate) fn denied(msg:&str)->Diagnostic{
    Diagnostic::new(Pos::default(),"E_ERROR_PATH_CENSUS",msg)
}
type R<T>=Result<T,Diagnostic>;
struct Builder { nodes:Vec<Node>, edges:usize, fuel:usize }
impl Builder {
    fn add(&mut self,kind:Kind,mut targets:Vec<usize>)->R<usize>{
        targets.sort_unstable();targets.dedup();
        if self.nodes.len()>=256||targets.len()>1024-self.edges{
            return Err(denied("path graph budget"));
        }
        // Allocation ordinal is a decreasing rank for every edge. Validate
        // the invariant before publishing any node, not after traversal.
        if targets.iter().any(|&t|t>=self.nodes.len()){
            return Err(denied("invalid path allocation rank"));
        }
        self.edges+=targets.len();
        let id=self.nodes.len();
        self.nodes.push(Node{kind,targets});Ok(id)
    }
    fn gap(&mut self)->R<usize>{self.add(Kind::Gap,vec![])}
    fn sequence(&mut self,body:&[TStmt],mut next:usize,throw_target:usize,depth:usize)->R<usize>{
        if depth>=32{return Err(denied("path nesting budget"));}
        for stmt in body.iter().rev(){
            self.fuel=self.fuel.checked_sub(1).ok_or_else(||denied("path work budget"))?;
            next=match stmt{
                TStmt::Block(inner)=>self.sequence(inner,next,throw_target,depth+1)?,
                TStmt::Return(None)=>self.add(Kind::Return,vec![])?,
                TStmt::Return(Some(v)) if matches!(&v.e,TExpr::I64(_)|TExpr::Bool(_)|TExpr::F64(_))=>
                    self.add(Kind::Return,vec![])?,
                TStmt::If(arms,other)=>{
                    let mut no=if let Some(other)=other{
                        self.sequence(other,next,throw_target,depth+1)?
                    }else{next};
                    for (cond,yes) in arms.iter().rev(){
                        self.fuel=self.fuel.checked_sub(1).ok_or_else(||denied("path arm budget"))?;
                        let yes=self.sequence(yes,next,throw_target,depth+1)?;
                        no=match &cond.e{
                            TExpr::Bool(true)=>yes,TExpr::Bool(false)=>no,
                            _=>{let gap=self.gap()?;self.add(Kind::Step,vec![yes,no,gap])?}
                        };
                    }
                    no
                },
                TStmt::Try{body,catch:Some(handler),finally:None,..}=>{
                    // Handler body uses the outer continuation, never itself.
                    // Matching and activation remain conditional.
                    let handler=self.sequence(handler,next,throw_target,depth+1)?;
                    let gap=self.gap()?;
                    let candidate=self.add(Kind::Step,vec![handler,throw_target,gap])?;
                    self.sequence(body,next,candidate,depth+1)?
                },
                TStmt::Throw(_)|TStmt::Raise(_)=>{
                    let gap=self.gap()?;
                    let (kind,target)=if matches!(stmt,TStmt::Throw(_)){
                        (Kind::Throw,throw_target)
                    }else{(Kind::Raise,self.add(Kind::Propagate,vec![])?)};
                    // Payload evaluation and dynamic routing may be unknown.
                    let issue=self.add(kind,vec![target,gap])?;
                    self.add(Kind::Step,vec![issue,gap])?
                },
                // No claim that an unwind frame, finally, defer, recover, trap,
                // call, panic, unknown expression, loop or task is normal flow.
                _=>self.gap()?,
            }
        }
        Ok(next)
    }
}
fn project(body:&[TStmt])->R<Vec<Node>>{
    let mut b=Builder{nodes:vec![],edges:0,fuel:4096};
    let end=b.gap()?;
    let outer=b.add(Kind::Propagate,vec![])?;
    let root=b.sequence(body,end,outer,0)?;
    let mut ids=vec![usize::MAX;b.nodes.len()];
    let mut order=vec![root];ids[root]=0;
    let mut queue=VecDeque::from([root]);
    while let Some(old)=queue.pop_front(){
        for &target in &b.nodes[old].targets{
            if ids[target]==usize::MAX{
                ids[target]=order.len();order.push(target);queue.push_back(target);
            }
        }
    }
    Ok(order.into_iter().map(|old|{
        let n=&b.nodes[old];
        let mut targets=n.targets.iter().map(|&t|ids[t]).collect::<Vec<_>>();
        targets.sort_unstable();
        Node{kind:n.kind,targets}
    }).collect())
}
pub(crate) fn from_checked(p:&TProgram,source:&str,guest:&[u8])->R<Census>{
    if p.task_main||!p.tasks.is_empty()||!p.generators.is_empty()||!p.actors.is_empty(){
        return Err(denied("task, generator and actor entry unsupported"));
    }
    let f=p.funcs.get(p.main as usize).ok_or_else(||denied("missing checked main"))?;
    Ok(Census{source_sha256:hex_digest(source.as_bytes()),guest_sha256:hex_digest(guest),
        function_index:p.main,function_name:f.name.clone(),nodes:project(&f.body)?})
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{ast::Type,check::TE};
    fn value()->TE{TE{e:TExpr::I64(42),ty:Type::Int}}
    fn kinds(nodes:&[Node])->Vec<Kind>{nodes.iter().map(|n|n.kind).collect()}
    #[test]
    fn explicit_event_and_gap_survive(){
        let g=project(&[TStmt::Throw(value())]).unwrap();
        assert_eq!(g[0].kind,Kind::Step);
        assert!(kinds(&g).contains(&Kind::Throw));
        assert!(kinds(&g).contains(&Kind::Propagate));
        assert!(kinds(&g).contains(&Kind::Gap));
        assert!(!kinds(&g).contains(&Kind::Return));
    }
    #[test]
    fn known_condition_and_unknown_statement_do_not_invent_return(){
        let yes=vec![TStmt::Return(Some(value()))];
        let no=vec![TStmt::Raise(value())];
        let cond=TE{e:TExpr::Bool(false),ty:Type::Bool};
        let g=project(&[TStmt::If(vec![(cond,yes)],Some(no))]).unwrap();
        assert!(kinds(&g).contains(&Kind::Raise));
        assert!(!kinds(&g).contains(&Kind::Return));
        assert_eq!(project(&[TStmt::Expr(value()),TStmt::Return(Some(value()))]).unwrap(),
            vec![Node{kind:Kind::Gap,targets:vec![]}]);
    }
    #[test]
    fn nested_handler_errors_use_outer_continuation(){
        let inner=TStmt::Try{saved:0,body:vec![TStmt::Throw(value())],
            catch:Some(vec![TStmt::Throw(value())]),finally:None,pos:Pos::default()};
        let outer=TStmt::Try{saved:0,body:vec![inner],
            catch:Some(vec![TStmt::Return(None)]),finally:None,pos:Pos::default()};
        let g=project(&[outer]).unwrap();
        fn visit(g:&[Node],id:usize,seen:usize,active:&mut Vec<usize>,out:&mut Vec<(Kind,usize)>){
            assert!(!active.contains(&id));active.push(id);
            let n=&g[id];let count=seen+usize::from(n.kind==Kind::Throw);
            if n.targets.is_empty(){out.push((n.kind,count));}
            for &t in &n.targets{visit(g,t,count,active,out);}
            active.pop();
        }
        let mut out=vec![];visit(&g,0,0,&mut vec![],&mut out);
        assert!(out.contains(&(Kind::Return,2)));
        assert!(out.contains(&(Kind::Propagate,2)));
        assert!(out.iter().all(|(_,n)|*n<=2));
    }
    #[test]
    fn cleanup_and_budget_fail_closed(){
        let t=TStmt::Try{saved:0,body:vec![TStmt::Return(None)],catch:Some(vec![]),
            finally:Some(vec![]),pos:Pos::default()};
        assert_eq!(project(&[t]).unwrap()[0].kind,Kind::Gap);
        assert!(project(&vec![TStmt::Return(None);257]).is_err());
    }
    #[test]
    fn invalid_builder_rank_never_mutates_the_graph(){
        let mut b=Builder{nodes:vec![],edges:0,fuel:10};
        assert!(b.add(Kind::Step,vec![0]).is_err());
        assert!(b.nodes.is_empty()&&b.edges==0);
        let first=b.gap().unwrap();
        assert_eq!(first,0);
        assert!(b.add(Kind::Step,vec![0,1]).is_err());
        assert_eq!(b.nodes.len(),1);
        assert_eq!(b.edges,0);
        assert_eq!(b.add(Kind::Step,vec![0]).unwrap(),1);
    }

}
