//! Bounded, diagnostic-only projection of the actual checked guest IR.
//! No lexical declaration ordinal, nominal type identity, feasibility,
//! obligation discharge or source-to-lowering proof is asserted.
use crate::{ast::Type,check::{TE,TExpr,TProgram,TStmt},sha256::hex_digest,Diagnostic,Pos};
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
    /// Lexical candidates from checked statements, not dynamic handler selection.
    pub lexical_handlers: LexicalHandlers,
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
/// IDs are local to this diagnostic traversal of the checked function.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct CatchSite {
    pub ordinal: usize,
    pub saved_slot: u32,
    /// Checked lexical snapshot slot, not a runtime identity.
    pub snapshot_slot: u32,
    pub outer_catch: Option<usize>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum LexicalRoute { CatchCandidate(usize), OutsideLocalCatch }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct ExplicitEvent {
    pub ordinal: usize,
    pub kind: Kind,
    pub route: LexicalRoute,
    /// Checker-issued operand provenance, not a dynamic occurrence identity.
    pub operand: OperandOrigin,
}
/// Only the built-in Error is supported by this compiler slice.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum OperandOrigin {
    FreshBuiltinError,
    CaughtBuiltinError { handle_slot: u32 },
    LocalBuiltinError { handle_slot: u32 },
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct LexicalHandlers {
    pub catches: Vec<CatchSite>,
    pub events: Vec<ExplicitEvent>,
    pub opaque_regions: usize,
}
/// Inventory only: no claim of reachability, nominal matching, dynamic
/// activation, payload evaluation, or compiler-to-runtime correspondence.
/// Unsupported regions are skipped, not interpreted as safe normal flow.
fn local_type(params: &[Type], locals: &[Type], slot: u32) -> Option<Type> {
    (slot as usize).checked_sub(params.len()).and_then(|index| locals.get(index)).copied()
}

fn operand_origin(error: &TE, params: &[Type], locals: &[Type], active: &[u32], owners: &[u32]) -> R<OperandOrigin> {
    if error.ty != Type::Error { return Err(denied("non-nominal checked error operand")); }
    let local = |slot| local_type(params, locals, slot);
    match &error.e {
        TExpr::ErrorNew { message, message_tmp, handle_tmp }
            if message.ty == Type::Str && local(*message_tmp) == Some(Type::Str)
                && local(handle_tmp.index()) == Some(Type::Error)
                && *message_tmp != handle_tmp.index() => Ok(OperandOrigin::FreshBuiltinError),
        TExpr::ErrorHandle(slot) if local(slot.index()) == Some(Type::Error)
            && active.contains(&slot.index()) =>
                Ok(OperandOrigin::CaughtBuiltinError { handle_slot: slot.index() }),
        TExpr::ErrorHandle(slot) if local(slot.index()) == Some(Type::Error)
            && owners.contains(&slot.index()) =>
                Ok(OperandOrigin::LocalBuiltinError { handle_slot: slot.index() }),
        _ => Err(denied("unsupported checked error operand or lexical slot")),
    }
}

fn lexical_handlers(body: &[TStmt], params: &[Type], locals: &[Type]) -> R<LexicalHandlers> {
    let pending = match body.first() {
        Some(TStmt::UnwindFrame { msg, .. }) if local_type(params, locals, *msg) == Some(Type::Error) => Some(*msg),
        Some(TStmt::UnwindFrame { .. }) => return Err(denied("invalid pending error slot")),
        _ => None,
    };
    #[derive(Clone, Copy)]
    struct WalkInput<'a> {
        params: &'a [Type],
        locals: &'a [Type],
        pending: Option<u32>,
    }
    #[derive(Clone, Copy)]
    struct WalkPosition { outer: Option<usize>, depth: usize }
    fn walk(body: &[TStmt], position: WalkPosition,
        ordinal: &mut usize, out: &mut LexicalHandlers, input: WalkInput<'_>,
        active: &mut Vec<u32>, owners: &mut Vec<u32>) -> R<()> {
        let WalkPosition { outer, depth } = position;
        let WalkInput { params, locals, pending } = input;
        if depth >= 32 { return Err(denied("handler nesting budget")); }
        let owner_base = owners.len();
        for stmt in body {
            if *ordinal >= 4096 { return Err(denied("handler work budget")); }
            let id = *ordinal;
            *ordinal += 1;
            match stmt {
                TStmt::Block(inner) => walk(inner, WalkPosition { outer, depth: depth+1 }, ordinal, out, input, active, owners)?,
                TStmt::If(arms, otherwise) => {
                    // Visit syntactic arms, regardless of feasibility.
                    for (_, arm) in arms {
                        if *ordinal >= 4096 { return Err(denied("handler arm budget")); }
                        *ordinal += 1;
                        walk(arm, WalkPosition { outer, depth: depth+1 }, ordinal, out, input, active, owners)?;
                    }
                    if let Some(arm) = otherwise {
                        walk(arm, WalkPosition { outer, depth: depth+1 }, ordinal, out, input, active, owners)?;
                    }
                }
                TStmt::Try { saved, body, catch: Some(handler), finally: None, .. } => {
                    if local_type(params, locals, *saved) != Some(Type::Bool) {
                        return Err(denied("invalid catch depth slot"));
                    }
                    let snapshot_slot = match handler.first() {
                        Some(TStmt::Set(dst, TE { e: TExpr::ErrorHandle(src), ty: Type::Error }))
                            if Some(src.index()) == pending && *dst != src.index()
                            && local_type(params, locals, *dst) == Some(Type::Error)
                            && !active.contains(dst) && !owners.contains(dst) => *dst,
                        _ => return Err(denied("missing checked catch snapshot")),
                    };
                    out.catches.push(CatchSite { ordinal: id, saved_slot: *saved, snapshot_slot, outer_catch: outer });
                    walk(body, WalkPosition { outer: Some(id), depth: depth+1 }, ordinal, out, input, active, owners)?;
                    // The current handler is not a candidate for its own errors,
                    // but its checked snapshot is available for lexical rethrow.
                    active.push(snapshot_slot);
                    walk(handler, WalkPosition { outer, depth: depth+1 }, ordinal, out, input, active, owners)?;
                    active.pop();
                }
                TStmt::Set(dst, error @ TE { e: TExpr::ErrorNew { handle_tmp, .. }, .. }) => {
                    if local_type(params, locals, *dst) != Some(Type::Error)
                        || Some(*dst) == pending || *dst == handle_tmp.index()
                        || active.contains(dst) || owners.contains(dst) {
                        return Err(denied("invalid lexical Error owner"));
                    }
                    operand_origin(error, params, locals, active, owners)?;
                    owners.push(*dst);
                    // Construction can still fail; no normal-flow proof.
                    out.opaque_regions += 1;
                }
                TStmt::Set(dst, TE { e: TExpr::ErrorHandle(src), ty: Type::Error }) => {
                    let source = src.index();
                    if Some(source) == pending && active.last() == Some(dst) {
                        // Compiler-issued catch snapshot, validated on handler entry.
                        out.opaque_regions += 1;
                    } else {
                        // The parent compiler admits moves only in the sequential
                        // function body. Never infer moves across control-flow joins.
                        if depth != 0 || !active.is_empty()
                            || local_type(params, locals, *dst) != Some(Type::Error)
                            || *dst == source || Some(*dst) == pending
                            || owners.contains(dst) {
                            return Err(denied("invalid lexical Error move"));
                        }
                        let index = owners.iter().position(|&s| s == source)
                            .ok_or_else(|| denied("move from inactive Error owner"))?;
                        if local_type(params, locals, source) != Some(Type::Error) {
                            return Err(denied("invalid Error move source"));
                        }
                        owners[index] = *dst;
                        out.opaque_regions += 1;
                    }
                }
                TStmt::Set(_, TE { ty: Type::Error, .. }) =>
                    return Err(denied("unsupported nominal Error assignment")),
                TStmt::Throw(error) | TStmt::Raise(error) => {
                    let operand = operand_origin(error.as_expr(), params, locals, active, owners)?;
                    let ordinary = matches!(stmt, TStmt::Throw(_));
                    if !ordinary && !matches!(operand, OperandOrigin::FreshBuiltinError) {
                        return Err(denied("existing Error raise not admitted"));
                    }
                    let route = if ordinary {
                        outer.map(LexicalRoute::CatchCandidate).unwrap_or(LexicalRoute::OutsideLocalCatch)
                    } else { LexicalRoute::OutsideLocalCatch };
                    out.events.push(ExplicitEvent { ordinal: id,
                        kind: if ordinary { Kind::Throw } else { Kind::Raise }, route, operand });
                }
                // Do not infer flow through unwinding, cleanup, expressions,
                // loops, or other unsupported constructs.
                _ => out.opaque_regions += 1,
            }
        }
        owners.truncate(owner_base);
        Ok(())
    }
    let mut out = LexicalHandlers { catches: vec![], events: vec![], opaque_regions: 0 };
    let mut ordinal = 0;
    walk(body, WalkPosition { outer: None, depth: 0 }, &mut ordinal, &mut out,
        WalkInput { params, locals, pending }, &mut vec![], &mut vec![])?;
    Ok(out)
}
fn ensure_supported(p:&TProgram)->R<()>{
    if p.task_main||!p.tasks.is_empty()||!p.generators.is_empty()||!p.actors.is_empty(){
        return Err(denied("task, generator and actor entry unsupported"));
    }
    Ok(())
}
fn project_function(p:&TProgram,index:u32,source_sha256:&str,guest_sha256:&str)->R<Census>{
    let f=p.funcs.get(index as usize).ok_or_else(||denied("missing checked function"))?;
    Ok(Census{source_sha256:source_sha256.to_owned(),guest_sha256:guest_sha256.to_owned(),
        function_index:index,function_name:f.name.clone(),nodes:project(&f.body)?,
        lexical_handlers:lexical_handlers(&f.body,&f.params,&f.locals)?})
}
pub(crate) fn from_checked(p:&TProgram,source:&str,guest:&[u8])->R<Census>{
    ensure_supported(p)?;
    project_function(p,p.main,&hex_digest(source.as_bytes()),&hex_digest(guest))
}
/// Explicit checked-IR selection, not a declaration resolver. Fail the entire
/// batch if any selected ordinal or projection is unsupported.
pub(crate) fn from_checked_selected(p:&TProgram,source:&str,guest:&[u8],selected:&[u32])->R<Vec<Census>>{
    ensure_supported(p)?;
    validate_selection(selected)?;
    if selected.iter().any(|&i|p.funcs.get(i as usize).is_none()){
        return Err(denied("missing checked function"));
    }
    let source_digest=hex_digest(source.as_bytes());
    let guest_digest=hex_digest(guest);
    selected.iter().map(|&i|project_function(p,i,&source_digest,&guest_digest)).collect()
}
pub(crate) fn validate_selection(selected:&[u32])->R<()>{
    if selected.is_empty()||selected.len()>64{
        return Err(denied("checked function selection budget"));
    }
    let unique:std::collections::BTreeSet<_>=selected.iter().copied().collect();
    if unique.len()!=selected.len(){return Err(denied("duplicate checked function ordinal"));}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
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
    #[test]
    fn opaque_cleanup_and_budgets_remain_fail_closed(){
        let opaque=TStmt::Try{saved:0,body:vec![TStmt::Return(None)],
            catch:Some(vec![]),finally:Some(vec![]),pos:Pos::default()};
        let result=lexical_handlers(&[opaque.clone()], &[], &[]).unwrap();
        assert!(result.catches.is_empty()&&result.events.is_empty());
        assert_eq!(result.opaque_regions,1);
        assert_eq!(project(&[opaque]).unwrap()[0].kind,Kind::Gap);
        assert!(lexical_handlers(&vec![TStmt::Return(None);4097], &[], &[]).is_err());
        assert!(project(&vec![TStmt::Return(None);257]).is_err());
    }

    #[test]
    fn operand_frame_types_are_not_interchangeable(){
        use crate::check::CheckedErrorOperand;
        let op=CheckedErrorOperand::literal_message(0,0,0,1);
        assert_eq!(operand_origin(op.as_expr(), &[], &[Type::Str,Type::Error], &[], &[]).unwrap(),
            OperandOrigin::FreshBuiltinError);
        for locals in [vec![Type::Int,Type::Error],vec![Type::Str,Type::Int],vec![Type::Str],vec![]] {
            assert!(operand_origin(op.as_expr(), &[], &locals, &[], &[]).is_err());
        }
        assert!(operand_origin(op.as_expr(), &[Type::Str], &[Type::Error], &[], &[]).is_err());
        let alias=CheckedErrorOperand::literal_message(0,0,0,0);
        assert!(operand_origin(alias.as_expr(), &[], &[Type::Str,Type::Error], &[], &[]).is_err());
    }
}
