//! Checker-bound typed pointer operations for the existing bounded profile.
//! Not general HIR/MIR, runtime pointer storage or a guest-callable API.
use crate::ast::{BinOp, Type};
use super::lifetime::{self, Block, CopySlot, Error, Event, Exit, Handle, Lane, Place};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PlaceSlot(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ValueSlot(pub u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HandleId(pub usize);

#[derive(Clone, Copy, Debug)]
pub(super) struct LocalPointer {
    pub place: PlaceSlot,
    pub handle: HandleId,
    pub value: ValueSlot,
    pub referent: Type,
}
// Only shared read authority exists in this profile. There is no write,
// escape, move, or raw-address operation.
#[derive(Clone, Copy, Debug)]
pub(super) enum Operation {
    Initialize(PlaceSlot),
    AcquireReadOnly(PlaceSlot, HandleId),
    ReadCopy(HandleId, ValueSlot),
    Consume(HandleId),
    UseCopy(ValueSlot),
    Effect,
}
/// A branch owns its authenticated comparison; a guard is not a free-standing
/// operation that can be detached from its control-flow edge.
#[derive(Clone, Copy, Debug)]
pub(super) struct Comparison { pub copy: ValueSlot, pub op: BinOp, pub limit: i64 }
#[derive(Clone, Copy, Debug)]
pub(super) enum Terminator {
    Return,
    Jump(usize),
    Branch { guard: Comparison, yes: usize, no: usize },
}
pub(super) struct TypedBlock { pub ops: Vec<Operation>, pub exit: Terminator }

pub(super) fn verify(locals: &[Type], pointers: &[LocalPointer], blocks: &[TypedBlock]) -> Result<(), Error> {
    verify_with(locals,pointers,blocks,lifetime::verify_many)
}
fn verify_with(locals: &[Type], pointers: &[LocalPointer], blocks: &[TypedBlock],
    verify_graph:fn(&[Lane],&[Block<'_>])->Result<(),Error>)->Result<(),Error>{
    let n = pointers.len();
    if n == 0 || n > 8 || locals.len() != 2*n || blocks.is_empty() || blocks.len()>64 {
        return Err(Error::Budget);
    }
    let mut occupied=[false;16];
    let mut handles=[false;8];
    let mut lanes=Vec::with_capacity(n);
    for p in pointers {
        // Generic referent admission requires its own layout/copy proof.
        if p.referent!=Type::Int || p.handle.0>=n || handles[p.handle.0] {
            return Err(Error::Identity);
        }
        handles[p.handle.0]=true;
        for slot in [p.place.0,p.value.0] {
            let i=slot as usize;
            if locals.get(i)!=Some(&p.referent) || occupied[i] {
                return Err(Error::Identity);
            }
            occupied[i]=true;
        }
        lanes.push(Lane{place:Place(p.place.0),handle:Handle(16+p.handle.0 as u32),copy:CopySlot(p.value.0)});
    }
    let place=|s:PlaceSlot| pointers.iter().find(|p|p.place==s).ok_or(Error::Identity);
    let value=|s:ValueSlot| pointers.iter().find(|p|p.value==s).ok_or(Error::Identity);
    let handle=|h:HandleId| pointers.iter().find(|p|p.handle==h).ok_or(Error::Identity);
    let mut fuel=512usize;
    let mut events=Vec::with_capacity(blocks.len());
    let mut exits=Vec::with_capacity(blocks.len());
    for b in blocks {
        fuel=fuel.checked_sub(b.ops.len()).ok_or(Error::Budget)?;
        let mut out=Vec::with_capacity(b.ops.len());
        for op in &b.ops {
            out.push(match *op {
                Operation::Initialize(s)=>Event::Init(Place(place(s)?.place.0)),
                Operation::AcquireReadOnly(s,h)=>{
                    let p=place(s)?;
                    if p.handle!=h {return Err(Error::Identity);}
                    Event::Acquire(Place(s.0),Handle(16+handle(h)?.handle.0 as u32))
                }
                Operation::ReadCopy(h,s)=>{
                    let p=handle(h)?;
                    if p.value!=s || value(s)?.referent!=p.referent {return Err(Error::Identity);}
                    Event::Read(Handle(16+h.0 as u32),CopySlot(s.0))
                }
                Operation::Consume(h)=>Event::Release(Handle(16+handle(h)?.handle.0 as u32)),
                Operation::UseCopy(s)=>Event::UseCopy(CopySlot(value(s)?.value.0)),
                Operation::Effect=>Event::Effect,
            });
        }
        let exit=match b.exit {
            Terminator::Return=>Exit::Return,
            Terminator::Jump(to)=>Exit::Jump(to),
            Terminator::Branch{guard,yes,no}=>{
                if yes==no || guard.limit<0 || !matches!(guard.op,BinOp::Lt|BinOp::Le|BinOp::Gt|BinOp::Ge) {
                    return Err(Error::Edge);
                }
                fuel=fuel.checked_sub(1).ok_or(Error::Budget)?;
                out.push(Event::GuardCopy(CopySlot(value(guard.copy)?.value.0)));
                Exit::Branch(yes,no)
            }
        };
        events.push(out);
        exits.push(exit);
    }
    let graph:Vec<_>=events.iter().zip(exits).map(|(e,exit)|Block{events:e,exit}).collect();
    verify_graph(&lanes,&graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lane(place:u32,handle:usize,value:u32)->LocalPointer {
        LocalPointer{place:PlaceSlot(place),handle:HandleId(handle),value:ValueSlot(value),referent:Type::Int}
    }
    fn straight()->TypedBlock {
        use Operation::*;
        TypedBlock{ops:vec![
            Initialize(PlaceSlot(0)),AcquireReadOnly(PlaceSlot(0),HandleId(0)),
            ReadCopy(HandleId(0),ValueSlot(1)),Consume(HandleId(0)),
            UseCopy(ValueSlot(1)),Effect,
        ],exit:Terminator::Return}
    }
    #[test]
    fn typed_roles_reject_wrong_types_and_unknown_slots() {
        let p=[lane(0,0,1)];
        assert_eq!(verify(&[Type::Int,Type::Int],&p,&[straight()]),Ok(()));
        assert_eq!(verify(&[Type::Int,Type::Bool],&p,&[straight()]),Err(Error::Identity));
        let mut bad=p;
        bad[0].referent=Type::Bool;
        assert_eq!(verify(&[Type::Bool,Type::Bool],&bad,&[straight()]),Err(Error::Identity));
        assert_eq!(verify(&[Type::Int,Type::Int],&[lane(0,0,0)],&[straight()]),Err(Error::Identity));
        assert_eq!(verify(&[Type::Int,Type::Int],&[lane(0,0,99)],&[straight()]),Err(Error::Identity));
        for (i,op) in [
            (0,Operation::Initialize(PlaceSlot(1))),
            (1,Operation::AcquireReadOnly(PlaceSlot(0),HandleId(1))),
            (2,Operation::ReadCopy(HandleId(0),ValueSlot(0))),
            (4,Operation::UseCopy(ValueSlot(0))),
        ] {
            let mut b=straight();b.ops[i]=op;
            assert_eq!(verify(&[Type::Int,Type::Int],&p,&[b]),Err(Error::Identity));
        }
    }
    #[test]
    fn nested_typed_branches_require_authenticated_guards_and_equal_joins() {
        use Operation::*;
        let p=[lane(0,0,1),lane(2,1,3)];
        let locals=[Type::Int;4];
        let graph=|mutation:usize| {
            let guard=|copy,op,limit| Comparison{copy:ValueSlot(copy),op,limit};
            let mut blocks=vec![
                TypedBlock{ops:vec![Initialize(PlaceSlot(0)),AcquireReadOnly(PlaceSlot(0),HandleId(0)),
                    ReadCopy(HandleId(0),ValueSlot(1)),Initialize(PlaceSlot(2)),
                    AcquireReadOnly(PlaceSlot(2),HandleId(1)),ReadCopy(HandleId(1),ValueSlot(3))],
                    exit:Terminator::Branch{guard:guard(1,BinOp::Lt,21),yes:1,no:2}},
                TypedBlock{ops:vec![],exit:Terminator::Branch{guard:guard(3,BinOp::Ge,22),yes:3,no:4}},
                TypedBlock{ops:vec![Consume(HandleId(0)),Consume(HandleId(1))],exit:Terminator::Jump(5)},
                TypedBlock{ops:vec![Consume(HandleId(1)),Consume(HandleId(0))],exit:Terminator::Jump(5)},
                TypedBlock{ops:vec![Consume(HandleId(0)),Consume(HandleId(1))],exit:Terminator::Jump(5)},
                TypedBlock{ops:vec![UseCopy(ValueSlot(1)),UseCopy(ValueSlot(3)),Effect],exit:Terminator::Return},
            ];
            match mutation {
                0=>{},
                1=>blocks[4].ops.pop().map(|_|()).unwrap(),
                2=>blocks[1].exit=Terminator::Branch{guard:guard(2,BinOp::Ge,22),yes:3,no:4},
                3=>blocks[1].exit=Terminator::Branch{guard:guard(3,BinOp::Add,22),yes:3,no:4},
                4=>blocks[1].exit=Terminator::Branch{guard:guard(3,BinOp::Ge,22),yes:3,no:3},
                5=>blocks[1].exit=Terminator::Branch{guard:guard(3,BinOp::Ge,22),yes:1,no:4},
                6=>blocks[1].ops.push(Consume(HandleId(1))),
                7=>blocks[1].exit=Terminator::Branch{guard:guard(3,BinOp::Ge,-1),yes:3,no:4},
                _=>unreachable!(),
            }
            blocks
        };
        assert_eq!(verify(&locals,&p,&graph(0)),Ok(()));
        for (mutation,expected) in [(1,Error::Join),(2,Error::Identity),(3,Error::Edge),
            (4,Error::Edge),(5,Error::Edge),(6,Error::Lifetime),(7,Error::Edge)] {
            assert_eq!(verify(&locals,&p,&graph(mutation)),Err(expected),"mutation {mutation}");
        }
    }

    #[test]
    fn typed_cycle_candidate_is_separate_from_production_admission(){
        use Operation::*;
        let p=[lane(0,0,1)];
        let locals=[Type::Int,Type::Int];
        let graph=||vec![
            TypedBlock{ops:vec![Initialize(PlaceSlot(0)),AcquireReadOnly(PlaceSlot(0),HandleId(0)),
                ReadCopy(HandleId(0),ValueSlot(1))],exit:Terminator::Jump(1)},
            TypedBlock{ops:vec![],exit:Terminator::Branch{guard:Comparison{copy:ValueSlot(1),op:BinOp::Gt,limit:0},yes:2,no:3}},
            TypedBlock{ops:vec![],exit:Terminator::Jump(1)},
            TypedBlock{ops:vec![Consume(HandleId(0)),UseCopy(ValueSlot(1))],exit:Terminator::Return},
        ];
        assert_eq!(verify(&locals,&p,&graph()),Err(Error::Edge));
        assert_eq!(verify_with(&locals,&p,&graph(),lifetime::verify_invariant_cycles),Ok(()));
        let mut bad=graph();bad[2].ops.push(Consume(HandleId(0)));
        assert_eq!(verify_with(&locals,&p,&bad,lifetime::verify_invariant_cycles),Err(Error::Join));
    }

    #[test]
    fn typed_lifetime_and_cross_lane_checks() {
        use Operation::*;
        let p=[lane(0,0,1),lane(2,1,3)];
        let locals=[Type::Int;4];
        let mut b=straight();
        b.ops.truncate(4);
        b.ops.extend([Initialize(PlaceSlot(2)),AcquireReadOnly(PlaceSlot(2),HandleId(1)),
            ReadCopy(HandleId(1),ValueSlot(3)),Consume(HandleId(1)),UseCopy(ValueSlot(3))]);
        assert_eq!(verify(&locals,&p,&[TypedBlock{ops:b.ops.clone(),exit:Terminator::Return}]),Ok(()));
        let mut cross=b.ops.clone();cross[6]=ReadCopy(HandleId(1),ValueSlot(1));
        assert_eq!(verify(&locals,&p,&[TypedBlock{ops:cross,exit:Terminator::Return}]),Err(Error::Identity));
        b.ops.remove(7);
        assert_eq!(verify(&locals,&p,&[b]),Err(Error::Lifetime));
    }
}
