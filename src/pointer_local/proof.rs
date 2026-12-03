//! Retain the verified lifetime graph through source erasure and bind it to
//! actual checked scalar slots. This is a bounded bridge, not general MIR.
use super::checked::{Assignment, Guard};
use super::lifetime::{self, Block, Error, Event, Exit, Lane};
use super::typed::{self, Comparison, HandleId, LocalPointer, Operation, PlaceSlot, Terminator, TypedBlock, ValueSlot};
use crate::ast::Type;

#[derive(Debug)]
struct OwnedBlock { events: Vec<Event>, exit: Exit }

#[derive(Debug)]
pub(super) struct Proof {
    lanes: Vec<Lane>,
    blocks: Vec<OwnedBlock>,
}
impl Proof {
    pub(super) fn new(lanes: &[Lane], blocks: &[Block<'_>]) -> Result<Self, Error> {
        lifetime::verify_many(lanes, blocks)?;
        Ok(Self { lanes: lanes.to_vec(), blocks: blocks.iter().map(|b|
            OwnedBlock { events: b.events.to_vec(), exit: b.exit }).collect() })
    }

    pub(super) fn bind(&self, owners: &[u32], copies: &[u32], read_owners: &[usize],
        assignments: &[Assignment], guard: Option<&Guard>, masks: &[u8], locals: &[Type]) -> Result<(), Error> {
        let n = self.lanes.len();
        if n == 0 || n > 8 || owners.len() != n || copies.len() != n ||
            read_owners.len() != n || assignments.len() != 2*n ||
            masks.is_empty() || masks.len() > 9 ||
            owners.iter().chain(copies).any(|&s| s >= 2*n as u32) {
            return Err(Error::Identity);
        }
        let mut by_owner = [None;8];
        for (i,&owner) in read_owners.iter().enumerate() {
            if owner>=n || by_owner[owner].replace(i).is_some() { return Err(Error::Identity); }
        }
        let mut bound=Vec::with_capacity(n);
        for (i,&slot) in owners.iter().enumerate() {
            let ci=by_owner[i].ok_or(Error::Identity)?;
            // Erased handles are abstract identities, never actual guest slots.
            bound.push(LocalPointer { place: PlaceSlot(slot), handle: HandleId(i), value: ValueSlot(copies[ci]), referent: *locals.get(slot as usize).ok_or(Error::Identity)? });
        }
        let place = |p| self.lanes.iter().position(|l| l.place==p).ok_or(Error::Identity);
        let handle = |h| self.lanes.iter().position(|l| l.handle==h).ok_or(Error::Identity);
        let copy = |s| self.lanes.iter().position(|l| l.copy==s).ok_or(Error::Identity);
        let mut tail=Vec::new();
        for (i,&mask) in masks.iter().enumerate() {
            if mask==0 || u16::from(mask)>=(1u16<<n) { return Err(Error::Identity); }
            for (j,&owner) in read_owners.iter().enumerate() {
                if mask & (1u8<<j)!=0 { tail.push(Event::UseCopy(self.lanes[owner].copy)); }
            }
            if i+1<masks.len() { tail.push(Event::Effect); }
        }
        // Canonical structured CFG: each branch allocates its left region,
        // right region and dedicated forward join in source order.
        let entry=self.blocks.first().ok_or(Error::Edge)?;
        let mut guards=vec![None;self.blocks.len()];
        let prefix=if let Some(g)=guard {
            if self.blocks.len()>64 {return Err(Error::Budget);}
            let mut next=1;
            let end=self.match_sequence(Some(g),read_owners,&mut guards,&mut next,0,1)?;
            let last=self.blocks.get(end).ok_or(Error::Edge)?;
            if next!=self.blocks.len() || end+1!=next || last.exit!=Exit::Return || !last.events.ends_with(&tail) {
                return Err(Error::Edge);
            }
            if last.events[..last.events.len()-tail.len()].iter().any(|e|!matches!(e,Event::Release(_))) {
                return Err(Error::Lifetime);
            }
            &entry.events[..entry.events.len()-1]
        } else {
            if self.blocks.len()!=1 || entry.exit!=Exit::Return || !entry.events.ends_with(&tail) {
                return Err(Error::Edge);
            }
            &entry.events[..entry.events.len()-tail.len()]
        };
        let mut projected=Vec::new();
        for &event in prefix {
            match event {
                Event::Init(p)=>projected.push(Assignment::Owner(place(p)?)),
                Event::Read(_,s)=>projected.push(Assignment::Copy(by_owner[copy(s)?].ok_or(Error::Identity)?)),
                Event::Acquire(..)|Event::Release(..)=>{},
                _=>return Err(Error::Lifetime),
            }
        }
        if projected.as_slice()!=assignments { return Err(Error::Identity); }
        let original:Vec<_>=self.blocks.iter().map(|b|Block{events:&b.events,exit:b.exit}).collect();
        lifetime::verify_many(&self.lanes,&original)?;
        let mut rebound=Vec::new();
        for (block_index,b) in self.blocks.iter().enumerate() {
            let mut events=Vec::new();
            let mut comparison=None;
            for (i,&e) in b.events.iter().enumerate() {
                if let Event::GuardCopy(s)=e {
                    let g=guards[block_index].ok_or(Error::Edge)?;
                    if i+1!=b.events.len() || !matches!(b.exit,Exit::Branch(..)) {
                        return Err(Error::Edge);
                    }
                    comparison=Some(Comparison{copy:bound[copy(s)?].value,op:g.op,limit:g.limit});
                    continue;
                }
                events.push(match e {
                    Event::Init(p)=>Operation::Initialize(bound[place(p)?].place),
                    Event::Acquire(p,h)=>Operation::AcquireReadOnly(bound[place(p)?].place,bound[handle(h)?].handle),
                    Event::Read(h,s)=>Operation::ReadCopy(bound[handle(h)?].handle,bound[copy(s)?].value),
                    Event::Release(h)=>Operation::Consume(bound[handle(h)?].handle),
                    Event::GuardCopy(_)=>return Err(Error::Edge),
                    Event::UseCopy(s)=>Operation::UseCopy(bound[copy(s)?].value),
                    Event::Effect=>Operation::Effect,
                });
            }
            let exit=match b.exit {
                Exit::Return if comparison.is_none()=>Terminator::Return,
                Exit::Jump(to) if comparison.is_none()=>Terminator::Jump(to),
                Exit::Branch(yes,no)=>Terminator::Branch{guard:comparison.ok_or(Error::Edge)?,yes,no},
                _=>return Err(Error::Edge),
            };
            rebound.push(TypedBlock{ops:events,exit});
        }
        typed::verify(locals,&bound,&rebound)
    }

    fn match_sequence<'a>(&self,mut guard:Option<&'a Guard>,read_owners:&[usize],
        guards:&mut [Option<&'a Guard>],next:&mut usize,mut index:usize,depth:usize)->Result<usize,Error>{
        while let Some(g)=guard {
            if depth>4 || *next>=self.blocks.len(){return Err(Error::Budget);}
            let b=self.blocks.get(index).ok_or(Error::Edge)?;
            let owner=*read_owners.get(g.copy_index).ok_or(Error::Identity)?;
            let lane=self.lanes.get(owner).ok_or(Error::Identity)?;
            let (last,pre)=b.events.split_last().ok_or(Error::Lifetime)?;
            if *last!=Event::GuardCopy(lane.copy) ||
                (index!=0 && pre.iter().any(|e|!matches!(e,Event::Release(_)))) {
                return Err(Error::Lifetime);
            }
            guards[index]=Some(g);
            let Exit::Branch(yes,no)=b.exit else {return Err(Error::Edge);};
            if yes!=*next {return Err(Error::Edge);}
            *next+=1;
            let left=self.match_sequence(g.yes.as_deref(),read_owners,guards,next,yes,depth+1)?;
            if no!=*next {return Err(Error::Edge);}
            *next+=1;
            let right=self.match_sequence(g.no.as_deref(),read_owners,guards,next,no,depth+1)?;
            let join=*next;
            if join>=self.blocks.len(){return Err(Error::Edge);}
            for end in [left,right] {
                let arm=self.blocks.get(end).ok_or(Error::Edge)?;
                if arm.exit!=Exit::Jump(join) || arm.events.iter().any(|e|!matches!(e,Event::Release(_))) {
                    return Err(Error::Edge);
                }
            }
            *next+=1;
            index=join;
            guard=g.next.as_deref();
        }
        Ok(index)
    }

    #[cfg(test)]
    pub(super) fn drop_first_release(&mut self) {
        for b in &mut self.blocks {
            if let Some(i)=b.events.iter().position(|e|matches!(e,Event::Release(_))) {
                b.events.remove(i);return;
            }
        }
        panic!("test proof lacks release");
    }
    #[cfg(test)]
    pub(super) fn change_first_use(&mut self) {
        let first=self.lanes[0].copy;
        let second=self.lanes[1].copy;
        for b in &mut self.blocks {
            if let Some(e)=b.events.iter_mut().find(|e|matches!(e,Event::UseCopy(_))) {
                *e=Event::UseCopy(if *e==Event::UseCopy(first){second}else{first});return;
            }
        }
        panic!("test proof lacks copy use");
    }
}
