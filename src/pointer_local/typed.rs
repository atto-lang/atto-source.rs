//! Checker-bound typed pointer operations for the existing bounded profile.
//! Not general HIR/MIR, runtime pointer storage or a guest-callable API.
use crate::ast::Type;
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
    GuardCopy(ValueSlot),
    Effect,
}
pub(super) struct TypedBlock { pub ops: Vec<Operation>, pub exit: Exit }

pub(super) fn verify(locals: &[Type], pointers: &[LocalPointer], blocks: &[TypedBlock]) -> Result<(), Error> {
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
                Operation::GuardCopy(s)=>Event::GuardCopy(CopySlot(value(s)?.value.0)),
                Operation::Effect=>Event::Effect,
            });
        }
        events.push(out);
    }
    let graph:Vec<_>=blocks.iter().zip(&events).map(|(b,e)|Block{events:e,exit:b.exit}).collect();
    lifetime::verify_many(&lanes,&graph)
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
        ],exit:Exit::Return}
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
    fn typed_lifetime_and_cross_lane_checks() {
        use Operation::*;
        let p=[lane(0,0,1),lane(2,1,3)];
        let locals=[Type::Int;4];
        let mut b=straight();
        b.ops.truncate(4);
        b.ops.extend([Initialize(PlaceSlot(2)),AcquireReadOnly(PlaceSlot(2),HandleId(1)),
            ReadCopy(HandleId(1),ValueSlot(3)),Consume(HandleId(1)),UseCopy(ValueSlot(3))]);
        assert_eq!(verify(&locals,&p,&[TypedBlock{ops:b.ops.clone(),exit:Exit::Return}]),Ok(()));
        let mut cross=b.ops.clone();cross[6]=ReadCopy(HandleId(1),ValueSlot(1));
        assert_eq!(verify(&locals,&p,&[TypedBlock{ops:cross,exit:Exit::Return}]),Err(Error::Identity));
        b.ops.remove(7);
        assert_eq!(verify(&locals,&p,&[b]),Err(Error::Lifetime));
    }
}
