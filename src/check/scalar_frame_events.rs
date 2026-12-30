//! Restricted diagnostic extraction, not a production allocator.
//! Only nontrapping scalar operations; refuse calls, branches, mutation,
//! ownership, cleanup and suspension rather than omit their effects.
use super::{TProgram,TStmt,TExpr,TE};
use crate::ast::{Type,BinOp};
use crate::diag::{Diagnostic,Pos};
fn deny() -> Diagnostic { Diagnostic::new(Pos::default(),"E_FRAME_EVENTS","unsupported checked scalar frame graph") }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Op { Begin=0, Use=1, Drop=2, Nop=3, Exit=5 }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Event { pub op:Op, pub cell:u32, pub next:Vec<usize> }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Cell { pub slot:u32, pub size:u64, pub align:u64 }
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct FrameGraph { pub cells:Vec<Cell>,pub events:Vec<Event> }
fn size(t:Type)->Option<u64>{match t {Type::Int|Type::Float=>Some(8),Type::Bool=>Some(4),_=>None}}
fn reads(e:&TE, locals:&[Type], out:&mut Vec<usize>, fuel:&mut usize, depth:usize)->Result<(),Diagnostic>{
    if depth>=64 || size(e.ty).is_none(){return Err(deny());}
    *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
    match &e.e {
        TExpr::I64(_) if e.ty==Type::Int=>{},
        TExpr::Bool(_) if e.ty==Type::Bool=>{},
        TExpr::F64(_) if e.ty==Type::Float=>{},
        TExpr::Local(i) if locals.get(*i as usize)==Some(&e.ty)=>out.push(*i as usize),
        TExpr::Not(v) if e.ty==Type::Bool&&v.ty==Type::Bool=>reads(v,locals,out,fuel,depth+1)?,
        TExpr::FNeg(v) if e.ty==Type::Float&&v.ty==Type::Float=>reads(v,locals,out,fuel,depth+1)?,
        TExpr::IntToFloat(v) if e.ty==Type::Float&&v.ty==Type::Int=>reads(v,locals,out,fuel,depth+1)?,
        TExpr::Bin(op,a,b) if e.ty==Type::Bool&&a.ty==b.ty&&
            (matches!(op,BinOp::Eq|BinOp::Ne)||
             (matches!(a.ty,Type::Int|Type::Float)&&matches!(op,BinOp::Lt|BinOp::Le|BinOp::Gt|BinOp::Ge)))=>{
                reads(a,locals,out,fuel,depth+1)?;reads(b,locals,out,fuel,depth+1)?;
            },
        _=>return Err(deny())
    }
    Ok(())
}
struct Step { writes:Option<usize>, reads:Vec<usize>, terminal:bool }
fn flatten(body:&[TStmt],locals:&[Type],ret:Type,out:&mut Vec<Step>,fuel:&mut usize,depth:usize)->Result<(),Diagnostic>{
    if depth>=64{return Err(deny());}
    for s in body{
        *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
        if out.last().is_some_and(|x|x.terminal){return Err(deny());}
        let mut r=Vec::new();
        match s{
            TStmt::Block(inner)=>flatten(inner,locals,ret,out,fuel,depth+1)?,
            TStmt::Set(slot,v) if locals.get(*slot as usize)==Some(&v.ty)=>{
                reads(v,locals,&mut r,fuel,0)?;
                out.push(Step{writes:Some(*slot as usize),reads:r,terminal:false});
            },
            TStmt::Return(Some(v)) if v.ty==ret=>{
                reads(v,locals,&mut r,fuel,0)?;
                out.push(Step{writes:None,reads:r,terminal:true});
            },
            _=>return Err(deny())
        }
    }
    Ok(())
}
fn main_cells(p:&TProgram)->Result<(&super::TFunc,Vec<Cell>),Diagnostic>{
    if p.funcs.len()!=1||p.main!=0||p.heap||p.strings||p.task_main||p.guest_eh||p.raise_tag||p.catch_depth
        ||!p.generators.is_empty()||!p.tasks.is_empty()||!p.imports.is_empty()||!p.data.is_empty()
        ||!p.globals.is_empty()||!p.actors.is_empty(){return Err(deny());}
    let f=&p.funcs[0];let n=f.locals.len();
    if f.name!="main"||!f.params.is_empty()||n==0||n>32||size(f.ret).is_none(){return Err(deny());}
    let cells=f.locals.iter().enumerate().map(|(i,t)|{
        let s=size(*t).ok_or_else(deny)?;Ok(Cell{slot:i as u32,size:s,align:s})
    }).collect::<Result<Vec<_>,Diagnostic>>()?;
    Ok((f,cells))
}
pub fn derive(p:&TProgram)->Result<FrameGraph,Diagnostic>{
    let (f,cells)=main_cells(p)?;let n=cells.len();
    let mut steps=Vec::new();flatten(&f.body,&f.locals,f.ret,&mut steps,&mut 10000,0)?;
    if !steps.last().is_some_and(|x|x.terminal){return Err(deny());}
    let mut defined=[false;32];let mut last=[0usize;32];
    for (i,s) in steps.iter().enumerate(){
        for &j in &s.reads{if !defined[j]{return Err(deny());}last[j]=i;}
        if let Some(j)=s.writes{if defined[j]{return Err(deny());}defined[j]=true;last[j]=i;}
    }
    if defined[..n].iter().any(|v|!*v){return Err(deny());}
    let mut events=Vec::new();let mut live=[false;32];
    let mut emit=|op,cell:usize|{
        let next=if op==Op::Exit{vec![]}else{vec![events.len()+1]};
        events.push(Event{op,cell:cell as u32,next});
    };
    for (i,s) in steps.iter().enumerate(){
        for &j in &s.reads{emit(Op::Use,j);}
        for j in 0..n{if live[j]&&last[j]==i{emit(Op::Drop,j);live[j]=false;}}
        if let Some(j)=s.writes{
            emit(Op::Begin,j);live[j]=true;
            if last[j]==i{emit(Op::Drop,j);live[j]=false;}
        }
    }
    emit(Op::Exit,0);
    if live.iter().any(|x|*x)||events.len()>128{return Err(deny());}
    Ok(FrameGraph{cells,events})
}

// Bounded acyclic point graph: successor IDs are strictly smaller than
// their predecessor because the graph is constructed backwards.
struct Point { writes:Option<usize>,reads:Vec<usize>,next:Vec<usize> }
fn point(points:&mut Vec<Point>,p:Point)->Result<usize,Diagnostic>{
    let id=points.len();
    if id>=128||p.next.iter().any(|&j|j>=id){return Err(deny());}
    points.push(p);Ok(id)
}
fn points_for(body:&[TStmt],continuation:Option<usize>,locals:&[Type],ret:Type,
              points:&mut Vec<Point>,fuel:&mut usize,depth:usize)->Result<Option<usize>,Diagnostic>{
    if depth>=64{return Err(deny());}
    let mut next=continuation;
    for s in body.iter().rev(){
        *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
        let mut r=Vec::new();
        next=match s{
            TStmt::Block(inner)=>points_for(inner,next,locals,ret,points,fuel,depth+1)?,
            TStmt::Set(slot,v) if locals.get(*slot as usize)==Some(&v.ty)=>{
                reads(v,locals,&mut r,fuel,0)?;
                Some(point(points,Point{writes:Some(*slot as usize),reads:r,next:vec![next.ok_or_else(deny)?]})?)
            },
            TStmt::Return(Some(v)) if v.ty==ret=>{
                reads(v,locals,&mut r,fuel,0)?;
                Some(point(points,Point{writes:None,reads:r,next:vec![]})?)
            },
            TStmt::If(arms,otherwise) if !arms.is_empty()&&arms.len()<=128=>{
                let mut other=match otherwise{
                    Some(inner)=>points_for(inner,next,locals,ret,points,fuel,depth+1)?,
                    None=>next,
                };
                for (cond,inner) in arms.iter().rev(){
                    *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
                    if cond.ty!=Type::Bool{return Err(deny());}
                    let yes=points_for(inner,next,locals,ret,points,fuel,depth+1)?.ok_or_else(deny)?;
                    let no=other.ok_or_else(deny)?;
                    let mut read=Vec::new();reads(cond,locals,&mut read,fuel,0)?;
                    other=Some(point(points,Point{writes:None,reads:read,next:if yes==no{vec![yes]}else{vec![yes,no]}})?);
                }
                other
            },
            _=>return Err(deny())
        }
    }
    Ok(next)
}
fn event(events:&mut Vec<Event>,op:Op,cell:u32,next:Vec<usize>)->Result<usize,Diagnostic>{
    if events.len()>=128{return Err(deny());}
    let id=events.len();events.push(Event{op,cell,next});Ok(id)
}
fn drops(events:&mut Vec<Event>,mask:u32,mut target:usize)->Result<usize,Diagnostic>{
    for i in (0..32).rev(){
        if mask&(1u32<<i)!=0{target=event(events,Op::Drop,i,vec![target])?;}
    }
    Ok(target)
}
/// Acyclic nontrapping scalar CFG extraction. All locals are globally
/// single-definition, and all syntactic points must be reachable. Entry
/// demand must be empty (no implicit initialization). Outgoing edges retire
/// their own dead cells. This is diagnostic, not an allocator or an owned
/// destructor schedule.
pub fn derive_cfg(p:&TProgram)->Result<FrameGraph,Diagnostic>{
    let (f,cells)=main_cells(p)?;let n=cells.len();
    let mut points=Vec::new();
    let entry=points_for(&f.body,None,&f.locals,f.ret,&mut points,&mut 10000,0)?.ok_or_else(deny)?;
    let mut reachable=vec![false;points.len()];let mut todo=vec![entry];
    while let Some(i)=todo.pop(){if !reachable[i]{reachable[i]=true;todo.extend(&points[i].next);}}
    if reachable.iter().any(|v|!*v){return Err(deny());}
    let mut defined=0u32;let mut before=vec![0u32;points.len()];let mut after=before.clone();
    let bit=|i:usize|1u32<<i;
    for (i,p) in points.iter().enumerate(){
        let mut r=0u32;for &j in &p.reads{r|=bit(j);}
        let d=p.writes.map_or(0,bit);
        if d&(defined|r)!=0{return Err(deny());}defined|=d;
        after[i]=p.next.iter().fold(0,|v,&j|v|before[j]);
        before[i]=r|(after[i]&!d);
    }
    let all=if n==32{u32::MAX}else{(1u32<<n)-1};
    if defined!=all||before[entry]!=0{return Err(deny());}
    let mut events=Vec::new();let mut entries=vec![0;points.len()];
    for (i,p) in points.iter().enumerate(){
        let d=p.writes.map_or(0,bit);
        let retain=before[i]&after[i];
        let current=retain|d;
        if after[i]&!current!=0{return Err(deny());}
        let mut target=if p.next.is_empty(){
            event(&mut events,Op::Exit,0,vec![])?
        }else{
            let mut targets=Vec::new();
            for &j in &p.next{
                let e=drops(&mut events,current&!before[j],entries[j])?;
                if !targets.contains(&e){targets.push(e);}
            }
            if targets.len()==1{targets[0]}else{event(&mut events,Op::Nop,0,targets)?}
        };
        if let Some(j)=p.writes{target=event(&mut events,Op::Begin,j as u32,vec![target])?;}
        target=drops(&mut events,before[i]&!after[i],target)?;
        for &j in p.reads.iter().rev(){target=event(&mut events,Op::Use,j as u32,vec![target])?;}
        entries[i]=target;
    }
    let root=entries[entry];events.swap(0,root);
    for e in &mut events{for j in &mut e.next{if *j==0{*j=root;}else if *j==root{*j=0;}}}
    Ok(FrameGraph{cells,events})
}

// Cyclic diagnostic graph: explicit point anchors permit forward and back edges.
fn cycle_point(points:&mut Vec<Point>,p:Point)->Result<usize,Diagnostic>{
    if points.len()>=128{return Err(deny());}
    let id=points.len();points.push(p);Ok(id)
}
fn cycle_points(body:&[TStmt],continuation:Option<usize>,locals:&[Type],ret:Type,
              points:&mut Vec<Point>,fuel:&mut usize,scope:(usize,Option<(usize,usize)>))->Result<Option<usize>,Diagnostic>{
    let (depth, loops) = scope;
    if depth>=64{return Err(deny());}
    let mut next=continuation;
    for s in body.iter().rev(){
        *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
        let mut r=Vec::new();
        next=match s{
            TStmt::Block(inner)=>cycle_points(inner,next,locals,ret,points,fuel,(depth+1,loops))?,
            TStmt::Set(slot,v) if locals.get(*slot as usize)==Some(&v.ty)=>{
                reads(v,locals,&mut r,fuel,0)?;
                Some(cycle_point(points,Point{writes:Some(*slot as usize),reads:r,next:vec![next.ok_or_else(deny)?]})?)
            },
            TStmt::Return(Some(v)) if v.ty==ret=>{
                reads(v,locals,&mut r,fuel,0)?;
                Some(cycle_point(points,Point{writes:None,reads:r,next:vec![]})?)
            },
            TStmt::If(arms,otherwise) if !arms.is_empty()&&arms.len()<=128=>{
                let mut other=match otherwise{
                    Some(inner)=>cycle_points(inner,next,locals,ret,points,fuel,(depth+1,loops))?,
                    None=>next,
                };
                for (cond,inner) in arms.iter().rev(){
                    *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
                    if cond.ty!=Type::Bool{return Err(deny());}
                    let yes=cycle_points(inner,next,locals,ret,points,fuel,(depth+1,loops))?.ok_or_else(deny)?;
                    let no=other.ok_or_else(deny)?;
                    let mut read=Vec::new();reads(cond,locals,&mut read,fuel,0)?;
                    other=Some(cycle_point(points,Point{writes:None,reads:read,next:if yes==no{vec![yes]}else{vec![yes,no]}})?);
                }
                other
            },
            TStmt::Loop{cond,body,update}=>{
                let exit=next.ok_or_else(deny)?;
                let head=cycle_point(points,Point{writes:None,reads:vec![],next:vec![]})?;
                let step=cycle_points(update,Some(head),locals,ret,points,fuel,(depth+1,None))?.ok_or_else(deny)?;
                let body_entry=cycle_points(body,Some(step),locals,ret,points,fuel,(depth+1,Some((exit,step))))?.ok_or_else(deny)?;
                let mut read=Vec::new();
                let mut successors=vec![body_entry];
                if let Some(c)=cond{
                    if c.ty!=Type::Bool{return Err(deny());}
                    reads(c,locals,&mut read,fuel,0)?;
                    if body_entry!=exit{successors.push(exit);}
                }
                points[head]=Point{writes:None,reads:read,next:successors};
                Some(head)
            },
            TStmt::Break=>Some(cycle_point(points,Point{writes:None,reads:vec![],next:vec![loops.ok_or_else(deny)?.0]})?),
            TStmt::Continue=>Some(cycle_point(points,Point{writes:None,reads:vec![],next:vec![loops.ok_or_else(deny)?.1]})?),
            _=>return Err(deny())
        }
    }
    Ok(next)
}

/// Bounded normal-flow, nontrapping scalar storage lifetimes. Repeated
/// assignment starts a new value epoch only after its old reads and drop.
/// No owned destructor, trap, suspension or physical emitter claim.
pub fn derive_loop_cfg(p:&TProgram)->Result<FrameGraph,Diagnostic>{
    let (f,cells)=main_cells(p)?;
    let mut points=Vec::new();
    let entry=cycle_points(&f.body,None,&f.locals,f.ret,&mut points,&mut 10000,(0,None))?.ok_or_else(deny)?;
    finish_points(cells,&points,entry,None).map(|r|r.graph)
}

/// A graph plus a distinguished terminal arithmetic-trap exit. Trivial
/// scalar retirement is logical; no destructor is invoked on a Wasm trap.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct CheckedTrapGraph { pub graph:FrameGraph,pub trap_exit:Option<usize> }

fn finish_points(cells:Vec<Cell>,points:&[Point],entry:usize,trap:Option<usize>)->Result<CheckedTrapGraph,Diagnostic>{
    let n=cells.len();
    let count=points.len();let mut reachable=vec![false;count];let mut todo=vec![entry];
    while let Some(i)=todo.pop(){
        if i>=count{return Err(deny());}
        if !reachable[i]{reachable[i]=true;todo.extend(&points[i].next);}
    }
    if reachable.iter().any(|v|!*v){return Err(deny());}
    let bit=|i:usize|1u32<<i;
    let mut defined=0u32;
    let reads_mask:Vec<u32>=points.iter().map(|p|p.reads.iter().fold(0,|v,&j|v|bit(j))).collect();
    for p in points{defined|=p.writes.map_or(0,bit);}
    let all=if n==32{u32::MAX}else{(1u32<<n)-1};
    if defined!=all{return Err(deny());}
    let mut before=vec![0u32;count];let mut after=before.clone();
    // Monotone least fixed point from empty sets, at most 32*count
    // individual bit additions, plus a final unchanged sweep.
    let mut stable=false;
    for _ in 0..=32*count{
        let mut changed=false;
        for (i,p) in points.iter().enumerate(){
            after[i]=p.next.iter().fold(0,|v,&j|v|before[j]);
            let input=reads_mask[i]|(after[i]&!p.writes.map_or(0,bit));
            if input!=before[i]{if before[i]&!input!=0{return Err(deny());}before[i]=input;changed=true;}
        }
        if !changed{stable=true;break;}
    }
    if !stable||before[entry]!=0{return Err(deny());}
    let mut events=Vec::new();
    let mut anchors=Vec::new();let mut trap_exit=None;
    for _ in 0..count{anchors.push(event(&mut events,Op::Nop,0,vec![])?);}
    for (i,p) in points.iter().enumerate(){
        let d=p.writes.map_or(0,bit);
        let retain=before[i]&after[i]&!d;
        let current=retain|d;
        if after[i]&!current!=0{return Err(deny());}
        let mut target=if p.next.is_empty(){
            let terminal=event(&mut events,Op::Exit,0,vec![])?;
            if trap==Some(i){trap_exit=Some(terminal);}
            terminal
        }else{
            let mut targets=Vec::new();
            for &j in &p.next{
                let e=drops(&mut events,current&!before[j],anchors[j])?;
                if !targets.contains(&e){targets.push(e);}
            }
            if targets.len()==1{targets[0]}else{event(&mut events,Op::Nop,0,targets)?}
        };
        if let Some(j)=p.writes{target=event(&mut events,Op::Begin,j as u32,vec![target])?;}
        target=drops(&mut events,before[i]&!retain,target)?;
        for &j in p.reads.iter().rev(){target=event(&mut events,Op::Use,j as u32,vec![target])?;}
        events[anchors[i]].next=vec![target];
    }
    let root=anchors[entry];events.swap(0,root);
    for e in &mut events{for j in &mut e.next{if *j==0{*j=root;}else if *j==root{*j=0;}}}
    if let Some(id)=trap_exit.as_mut(){if *id==0{*id=root;}else if *id==root{*id=0;}}
    Ok(CheckedTrapGraph{graph:FrameGraph{cells,events},trap_exit})
}

// Read census for a closed eager checked i64 expression. All reads are
// may-reads: a nested trap can prevent later reads, so the graph deliberately
// overapproximates them before branching. No expression result or Wasm
// operand-stack lifetime is claimed.
fn checked_reads(e:&TE,locals:&[Type],out:&mut Vec<usize>,fuel:&mut usize,depth:usize)->Result<bool,Diagnostic>{
    if depth>=64||size(e.ty).is_none(){return Err(deny());}
    match &e.e{
        TExpr::Neg(v) if e.ty==Type::Int&&v.ty==Type::Int=>{
            *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
            checked_reads(v,locals,out,fuel,depth+1)?;Ok(true)
        },
        TExpr::Bin(op,a,b) if e.ty==Type::Int&&a.ty==Type::Int&&b.ty==Type::Int&&matches!(op,BinOp::Add|BinOp::Sub|BinOp::Mul)=>{
            *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
            checked_reads(a,locals,out,fuel,depth+1)?;
            checked_reads(b,locals,out,fuel,depth+1)?;Ok(true)
        },
        _=>{reads(e,locals,out,fuel,depth)?;Ok(false)}
    }
}
fn checked_points(body:&[TStmt],continuation:Option<usize>,locals:&[Type],ret:Type,
    points:&mut Vec<Point>,trap:&mut Option<usize>,budget:(&mut usize,usize))->Result<Option<usize>,Diagnostic>{
    let (fuel, depth) = budget;
    if depth>=64{return Err(deny());}
    let mut next=continuation;
    for stmt in body.iter().rev(){
        *fuel=fuel.checked_sub(1).ok_or_else(deny)?;
        let (value,writes,successors)=match stmt{
            TStmt::Block(inner)=>{next=checked_points(inner,next,locals,ret,points,trap,(&mut *fuel,depth+1))?;continue;},
            TStmt::Set(slot,v) if locals.get(*slot as usize)==Some(&v.ty)=>(v,Some(*slot as usize),vec![next.ok_or_else(deny)?]),
            TStmt::Return(Some(v)) if v.ty==ret=>(v,None,vec![]),
            _=>return Err(deny()),
        };
        let mut read=Vec::new();
        let may_trap=checked_reads(value,locals,&mut read,fuel,0)?;
        let normal=cycle_point(points,Point{writes,reads:if may_trap{vec![]}else{read.clone()},next:successors})?;
        next=Some(if may_trap{
            let terminal=match *trap{
                Some(id)=>id,
                None=>{let id=cycle_point(points,Point{writes:None,reads:vec![],next:vec![]})?;*trap=Some(id);id}
            };
            cycle_point(points,Point{writes:None,reads:read,next:vec![normal,terminal]})?
        }else{normal});
    }
    Ok(next)
}
/// Closed straight-line checked arithmetic. Split evaluation from commit
/// so the trap edge never initializes a destination or observes its result.
pub fn derive_checked_trap(p:&TProgram)->Result<CheckedTrapGraph,Diagnostic>{
    let (f,cells)=main_cells(p)?;
    let mut points=Vec::new();let mut trap=None;
    let entry=checked_points(&f.body,None,&f.locals,f.ret,&mut points,&mut trap,(&mut 10000,0))?.ok_or_else(deny)?;
    finish_points(cells,&points,entry,trap)
}
