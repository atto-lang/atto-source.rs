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

/// Static declaration-level rank witness for the direct scalar call slice.
/// Not a runtime task identity, capacity certificate or liveness guarantee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCallRank {
    pub function: u32,
    pub rank: u32,
}

type CallGraph = std::collections::BTreeMap<u32, std::collections::BTreeSet<u32>>;

fn direct_call_graph(sites: &[TaskWaitSite]) -> Result<CallGraph, Diagnostic> {
    use TaskWaitSiteKind::*;
    const MAX_FUNCTIONS: usize = 64;
    const MAX_SITES: usize = 16_384;
    if sites.is_empty() || sites.len() > MAX_SITES {
        return Err(deny("direct task call site budget"));
    }
    let mut pcs = std::collections::BTreeMap::<u32, std::collections::BTreeSet<u32>>::new();
    let mut graph = CallGraph::new();
    for site in sites {
        if !pcs.entry(site.function).or_default().insert(site.pc) {
            return Err(deny("duplicate direct task call site"));
        }
        let outgoing = graph.entry(site.function).or_default();
        match &site.kind {
            AwaitTaskCall { function } => { outgoing.insert(*function); }
            ScalarSegment | ForwardJump | CooperativeReadyValue | ResumeDelivery | Return | Unreachable => {}
            CooperativeBackEdge | AwaitFuture | SpawnRegistration { .. } | Timer =>
                return Err(deny("direct call profile excludes loops, unresolved futures, spawn and timers")),
        }
    }
    if graph.len() > MAX_FUNCTIONS {
        return Err(deny("direct task function budget"));
    }
    for (function, sites) in &pcs {
        if sites.iter().copied().ne(0..sites.len() as u32)
            || graph[function].iter().any(|f| !graph.contains_key(f)) {
            return Err(deny("incomplete direct task call inventory"));
        }
    }
    Ok(graph)
}

/// Validate a rank certificate against supplied wait sites, without trusting
/// the rank generator. The caller must obtain complete sites independently
/// from the checked compiler plan; arbitrary supplied sites cannot prove that.
pub fn verify_direct_task_call_order_v1(sites: &[TaskWaitSite], ranks: &[TaskCallRank]) -> Result<(), Diagnostic> {
    let graph = direct_call_graph(sites)?;
    if ranks.len() != graph.len() { return Err(deny("incomplete direct task rank domain")); }
    let mut checked = std::collections::BTreeMap::new();
    for r in ranks {
        if !graph.contains_key(&r.function) || r.rank >= graph.len() as u32
            || checked.insert(r.function, r.rank).is_some() {
            return Err(deny("invalid direct task rank domain"));
        }
    }
    for (caller, callees) in graph {
        if callees.iter().any(|callee| checked[callee] >= checked[&caller]) {
            return Err(deny("direct task call rank does not decrease"));
        }
    }
    Ok(())
}

pub(crate) fn direct_task_call_order(sites: &[TaskWaitSite]) -> Result<Vec<TaskCallRank>, Diagnostic> {
    let mut remaining = direct_call_graph(sites)?;
    let mut ranks = Vec::with_capacity(remaining.len());
    // Remove leaf declarations first; a cyclic residual cannot be certified.
    while !remaining.is_empty() {
        let ready: Vec<_> = remaining.iter().filter(|(_, edges)| edges.is_empty()).map(|(&f,_)| f).collect();
        if ready.is_empty() { return Err(deny("cyclic direct task call graph")); }
        for f in ready {
            remaining.remove(&f);
            for edges in remaining.values_mut() { edges.remove(&f); }
            ranks.push(TaskCallRank { function: f, rank: ranks.len() as u32 });
        }
    }
    verify_direct_task_call_order_v1(sites, &ranks)?;
    Ok(ranks)
}

#[cfg(test)]
mod direct_call_order_tests {
    use super::*;
    #[test]
    fn all_three_declaration_graphs_agree_with_closure() {
        let edges: Vec<_> = (0u32..3).flat_map(|a| (0u32..3).filter(move |b| *b != a).map(move |b| (a,b))).collect();
        let (mut dags, mut assignments, mut accepted) = (0,0,0);
        for mask in 0..64 {
            let mut sites = Vec::new();
            let mut reach = [[false;3];3];
            for a in 0u32..3 {
                let mut pc = 0;
                for (k,&(from,to)) in edges.iter().enumerate() {
                    if from == a && mask & (1 << k) != 0 {
                        sites.push(TaskWaitSite { function:a, pc, kind:TaskWaitSiteKind::AwaitTaskCall { function:to } });
                        reach[a as usize][to as usize] = true;
                        pc += 1;
                    }
                }
                sites.push(TaskWaitSite { function:a, pc, kind:TaskWaitSiteKind::Return });
            }
            for k in 0..3 { for i in 0..3 { for j in 0..3 {
                reach[i][j] |= reach[i][k] && reach[k][j];
            }}}
            let dag = (0..3).all(|i| !reach[i][i]);
            let result = direct_task_call_order(&sites);
            assert_eq!(result.is_ok(),dag);
            if let Ok(ranks) = result {
                verify_direct_task_call_order_v1(&sites,&ranks).unwrap();
                dags += 1;
            }
            for a in 0..3 { for b in 0..3 { for c in 0..3 {
                let ranks: Vec<_> = [a,b,c].into_iter().enumerate().map(|(f,rank)| TaskCallRank{function:f as u32,rank}).collect();
                let valid = verify_direct_task_call_order_v1(&sites,&ranks).is_ok();
                let values = [a,b,c];
                let expected = edges.iter().enumerate().all(|(k,&(from,to))|
                    mask & (1 << k) == 0 || values[to as usize] < values[from as usize]);
                assert_eq!(valid,expected);
                assignments += 1;
                accepted += usize::from(valid);
            }}}
        }
        assert_eq!((dags,assignments,accepted),(25,1728,123));
        println!("DIRECT_TASK_RANK_MODEL_PASS graphs=64 assignments=1728 dags=25 accepted=123");
    }
    #[test]
    fn malformed_sites_and_rank_controls_are_rejected() {
        use TaskWaitSiteKind::*;
        let sites = vec![
            TaskWaitSite {function:0,pc:0,kind:AwaitTaskCall{function:1}},
            TaskWaitSite {function:0,pc:1,kind:Return},
            TaskWaitSite {function:1,pc:0,kind:Return},
        ];
        let proof = direct_task_call_order(&sites).unwrap();
        for k in [AwaitFuture,Timer,CooperativeBackEdge,SpawnRegistration{function:1,detached:false},
            AwaitTaskCall{function:0},AwaitTaskCall{function:2}] {
            let mut mutated=sites.clone();mutated[0].kind=k;
            assert!(direct_task_call_order(&mutated).is_err());
        }
        let mut gap=sites.clone();gap[1].pc=2;
        assert!(direct_task_call_order(&gap).is_err());
        let mut duplicate=sites.clone();duplicate.push(duplicate[0].clone());
        assert!(direct_task_call_order(&duplicate).is_err());
        assert!(verify_direct_task_call_order_v1(&sites,&proof[..1]).is_err());
        let mut tied=proof.clone();tied[1].rank=tied[0].rank;
        assert!(verify_direct_task_call_order_v1(&sites,&tied).is_err());
        let mut bad=proof.clone();bad[1].function=bad[0].function;
        assert!(verify_direct_task_call_order_v1(&sites,&bad).is_err());
        let mut bad=proof.clone();bad[0].rank=2;
        assert!(verify_direct_task_call_order_v1(&sites,&bad).is_err());
    }
}
