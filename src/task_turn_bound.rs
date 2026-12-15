//! Opt-in bound over the actual checked scalar task IR, not machine time.
//! Each syntactic expression/statement/step costs one abstract node visit;
//! calls add the entire callee bound PER occurrence, branches conservatively
//! sum all arms. A task's dispatcher rank bounds step visits per turn.
//! Runtime frame allocation, fuel bookkeeping, arithmetic instruction costs
//! and host work are not included. Ordinary compilation remains unchanged.
use crate::{ast::Type,check::{TE,TExpr,TStmt,TProgram,TTaskStep,TSuspend},Diagnostic,Pos};

const MAX_CALL_DEPTH:usize=64;
const MAX_NODES:u64=1_000_000;
const FUEL:u64=4096;
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct TurnBound {
    pub function:u32,
    pub dispatcher_visits:u64,
    pub max_nodes_per_step:u64,
    pub max_typed_node_visits:u64,
}
fn deny(why:&str)->Diagnostic { Diagnostic::new(Pos::default(),"E_TASK_WORK_UNPROVEN",why) }
fn add(a:u64,b:u64)->Result<u64,Diagnostic>{
    a.checked_add(b).filter(|v|*v<=MAX_NODES).ok_or_else(||deny("typed work budget exceeded"))
}
fn scalar(t:Type)->bool{matches!(t,Type::Int|Type::Bool|Type::Float|Type::Void)}
struct Analyzer<'a>{p:&'a TProgram,active:Vec<bool>,memo:Vec<Option<(u64,usize)>>}
impl Analyzer<'_>{
    fn expr(&mut self,e:&TE,depth:usize)->Result<u64,Diagnostic>{
        if !scalar(e.ty){return Err(deny("non-scalar expression"));}
        let children=match &e.e{
            TExpr::I64(_)|TExpr::Bool(_)|TExpr::F64(_)|TExpr::Local(_)=>0,
            TExpr::RefinementCheck(a,..)|TExpr::IntToFloat(a)|TExpr::FNeg(a)|
            TExpr::Neg(a)|TExpr::Not(a)=>self.expr(a,depth)?,
            TExpr::Bin(_,a,b)=>{let a=self.expr(a,depth)?;add(a,self.expr(b,depth)?)?},
            TExpr::Ternary(a,b,c)=>{let a=self.expr(a,depth)?;let b=self.expr(b,depth)?;add(add(a,b)?,self.expr(c,depth)?)?},
            TExpr::Call(index,args)=>{
                let mut total=0;
                for a in args{total=add(total,self.expr(a,depth)?)?;}
                let (body,height)=self.call(*index as usize,depth+1)?;
                if depth+height>MAX_CALL_DEPTH{return Err(deny("synchronous call height exceeded"));}
                add(total,body)?
            },
            _=>return Err(deny("opaque expression or host operation")),
        };
        add(1,children)
    }
    fn stmts(&mut self,body:&[TStmt],depth:usize)->Result<u64,Diagnostic>{
        let mut sum=0;
        for stmt in body{
            let cost=match stmt{
                TStmt::Set(_,e)|TStmt::Expr(e)=>self.expr(e,depth)?,
                TStmt::Return(e)=>match e{Some(e)=>self.expr(e,depth)?,None=>0},
                TStmt::Block(b)=>self.stmts(b,depth)?,
                TStmt::If(arms,other)=>{
                    let mut n=0;
                    for (guard,body) in arms{n=add(n,self.expr(guard,depth)?)?;n=add(n,self.stmts(body,depth)?)?;}
                    if let Some(b)=other{n=add(n,self.stmts(b,depth)?)?;}n
                },
                TStmt::Unreachable=>0,
                _=>return Err(deny("opaque statement, loop, cleanup or iterator in synchronous segment")),
            };
            sum=add(sum,add(1,cost)?)?;
        }
        Ok(sum)
    }
    fn call(&mut self,i:usize,depth:usize)->Result<(u64,usize),Diagnostic>{
        if depth>MAX_CALL_DEPTH{return Err(deny("synchronous call height exceeded"));}
        if i>=self.p.funcs.len()||self.p.tasks.iter().any(|t|t.function as usize==i){
            return Err(deny("invalid synchronous callee"));
        }
        if self.active[i]{return Err(deny("reachable synchronous recursion"));}
        if let Some((n,h))=self.memo[i]{
            if depth+h-1>MAX_CALL_DEPTH{return Err(deny("synchronous call height exceeded"));}
            return Ok((n,h))
        }
        let f=&self.p.funcs[i];
        if !f.params.iter().chain(&f.locals).all(|t|scalar(*t))||!scalar(f.ret){
            return Err(deny("non-scalar synchronous storage"));
        }
        self.active[i]=true;
        let n=self.stmts(&f.body,depth)?;
        // Determine height from resolved call occurrences including nested
        // operands. Memoized subtree heights are essential for shared tails.
        let mut height=1;
        let mut callees=std::cell::RefCell::new(Vec::new());
        crate::check::any_in_stmts(&f.body,&|e|{
            if let TExpr::Call(j,_)=&e.e {callees.borrow_mut().push(*j as usize);}
            false
        });
        for j in callees.get_mut().iter().copied(){
            let (_,h)=self.memo[j].ok_or_else(||deny("unresolved callee height"))?;
            height=height.max(1+h);
        }
        self.active[i]=false;
        if depth+height-1>MAX_CALL_DEPTH{return Err(deny("synchronous call height exceeded"));}
        let value=(add(1,n)?,height);
        self.memo[i]=Some(value);
        Ok(value)
    }
    fn step(&mut self,s:&TTaskStep)->Result<u64,Diagnostic>{
        let work=match s{
            TTaskStep::Run(b)=>self.stmts(b,0)?,
            TTaskStep::Guard{condition,..}=>self.expr(condition,0)?,
            TTaskStep::ReadyInt{value,..}=>self.expr(value,0)?,
            TTaskStep::Return(v)=>match v{Some(e)=>self.expr(e,0)?,None=>0},
            TTaskStep::Suspend(op)=>{
                let mut n=0;
                for e in crate::check::suspend_operands(op){n=add(n,self.expr(e,0)?)?;}
                // All child task bodies have independent turn bounds.
                if let TSuspend::Call{function,..}|TSuspend::Spawn{function,..}=op{
                    if !self.p.tasks.iter().any(|t|t.function==*function){return Err(deny("unknown child task"));}
                }
                n
            },
            TTaskStep::Jump{..}|TTaskStep::Receive{..}|TTaskStep::Unreachable=>0,
        };
        add(1,work)
    }
}
pub(crate) fn from_checked(p:&TProgram)->Result<Vec<TurnBound>,Diagnostic>{
    if !p.task_main||p.tasks.is_empty()||!p.actors.is_empty()||!p.generators.is_empty()||!p.imports.is_empty() {
        return Err(deny("closed scalar task profile only"));
    }
    let mut a=Analyzer{p,active:vec![false;p.funcs.len()],memo:vec![None;p.funcs.len()]};
    let mut bounds=Vec::new();
    for task in &p.tasks{
        let f=p.funcs.get(task.function as usize).ok_or_else(||deny("invalid task index"))?;
        if !f.params.iter().chain(&f.locals).all(|t|scalar(*t))||!scalar(f.ret){
            return Err(deny("non-scalar task storage"));
        }
        if task.steps.is_empty()||task.steps.len()>2048{return Err(deny("invalid step count"));}
        let mut max=0;
        for step in &task.steps{max=max.max(a.step(step)?);}
        let visits=FUEL*task.steps.len() as u64;
        bounds.push(TurnBound{function:task.function,dispatcher_visits:visits,max_nodes_per_step:max,
            max_typed_node_visits:visits.checked_mul(max).ok_or_else(||deny("turn bound overflow"))?});
    }
    Ok(bounds)
}

/// Advisory inventory of the actual checked scalar task plan. A function
/// index is a static declaration identity, NOT a runtime task incarnation.
/// These rows do not authenticate a source/MIR census, prove a wait target
/// settles, or prove that emitted guest code preserves every effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskWaitSiteKind {
    ScalarSegment,
    ForwardJump,
    CooperativeBackEdge,
    CooperativeReadyValue,
    AwaitTaskCall { function: u32 },
    AwaitFuture,
    SpawnRegistration { function: u32, detached: bool },
    Timer,
    ResumeDelivery,
    Return,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskWaitSite {
    pub function: u32,
    pub pc: u32,
    pub kind: TaskWaitSiteKind,
}

pub(crate) fn wait_sites_from_checked(p: &TProgram) -> Result<Vec<TaskWaitSite>, Diagnostic> {
    const MAX_SITES: usize = 16_384;
    let mut total = 0usize;
    let mut functions = std::collections::BTreeSet::new();
    for task in &p.tasks {
        total = total.checked_add(task.steps.len()).filter(|n| *n <= MAX_SITES)
            .ok_or_else(|| deny("task wait site budget exceeded"))?;
        if !functions.insert(task.function) {
            return Err(deny("duplicate task function identity"));
        }
    }
    // Reuse the existing closed scalar proof gate: reject opaque operations,
    // non-scalar storage, imports, actor/generator effects and recursive work.
    // A successful work bound alone does not establish settlement.
    from_checked(p)?;
    let mut sites = Vec::with_capacity(total);
    for task in &p.tasks {
        for (pc, step) in task.steps.iter().enumerate() {
            let kind = match step {
                TTaskStep::Run(_) | TTaskStep::Guard { .. } => TaskWaitSiteKind::ScalarSegment,
                TTaskStep::Jump { back: true, .. } => TaskWaitSiteKind::CooperativeBackEdge,
                TTaskStep::Jump { back: false, .. } => TaskWaitSiteKind::ForwardJump,
                TTaskStep::ReadyInt { .. } | TTaskStep::Suspend(TSuspend::ReadyInt(_)) =>
                    TaskWaitSiteKind::CooperativeReadyValue,
                TTaskStep::Suspend(TSuspend::Call { function, .. }) =>
                    TaskWaitSiteKind::AwaitTaskCall { function: *function },
                TTaskStep::Suspend(TSuspend::Await(_)) => TaskWaitSiteKind::AwaitFuture,
                TTaskStep::Suspend(TSuspend::Spawn { function, detached, .. }) =>
                    TaskWaitSiteKind::SpawnRegistration { function: *function, detached: *detached },
                TTaskStep::Suspend(TSuspend::Sleep(_)) => TaskWaitSiteKind::Timer,
                TTaskStep::Receive { .. } => TaskWaitSiteKind::ResumeDelivery,
                TTaskStep::Return(_) => TaskWaitSiteKind::Return,
                TTaskStep::Unreachable => TaskWaitSiteKind::Unreachable,
            };
            sites.push(TaskWaitSite { function: task.function, pc: pc as u32, kind });
        }
    }
    Ok(sites)
}
