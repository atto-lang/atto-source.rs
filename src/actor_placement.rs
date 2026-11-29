//! Fixed-capacity destination-field construction substrate.
//! Homogeneous Copy fields only, no unsafe, no backing allocation, no guest ABI.
//! Physical struct layout and ownership-bearing fields are future work.
use crate::actor_arena::{MAX_ARENA_INLINE_BYTES, MAX_ARENA_SLOTS};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementError {
    InvalidIdentity, InvalidCapacity, Exhausted, Foreign, StaleStorage,
    StaleObject, WrongPhase, FieldOrder, Incomplete, GenerationExhausted,
}
#[derive(Debug, PartialEq, Eq)]
pub enum InitError<E> { Placement(PlacementError), Constructor(E) }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageKey { actor: u64, incarnation: u64, arena: u64, slot: usize, generation: u64 }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObjectKey { storage: StorageKey, generation: u64 }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase { Free, Reserved, Initializing, Live }

struct Slot<T: Copy, const F: usize> {
    storage_gen: u64,
    object_gen: u64,
    phase: Phase,
    fields: [Option<T>; F],
    initialized: usize,
}
impl<T: Copy, const F: usize> Slot<T,F> {
    fn clear(&mut self) {
        while self.initialized != 0 {
            self.initialized -= 1;
            self.fields[self.initialized] = None;
        }
    }
}

/// An exclusive construction loan; there is no way to obtain a read handle
/// from this builder. On failure or unwind, clear only initialized fields.
/// The construction loan is deliberately non-Send, matching ArenaContext.
///
/// ```compile_fail
/// use atto_compiler::actor_placement::PlacementArena;
/// let mut arena = PlacementArena::<i64,1,1>::new(1,1,1).unwrap();
/// let key = arena.reserve().unwrap();
/// arena.initialize(key, |dst| std::thread::scope(|scope| {
///     scope.spawn(move || dst.write(0,42)).join().unwrap()
/// })).unwrap();
/// ```
///
/// ```
/// use atto_compiler::actor_placement::PlacementArena;
/// let mut arena = PlacementArena::<i64,1,1>::new(1,1,1).unwrap();
/// let key = arena.reserve().unwrap();
/// let object = arena.initialize(key, |dst| dst.write(0,42)).unwrap();
/// assert_eq!(arena.read(object,0), Ok(&42));
/// ```
pub struct Destination<'a,T: Copy,const F: usize> {
    slot: &'a mut Slot<T,F>,
    local_only: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl<T: Copy,const F: usize> Destination<'_,T,F> {
    pub fn write(&mut self, field: usize, value:T) -> Result<(),PlacementError> {
        if field != self.slot.initialized || field >= F { return Err(PlacementError::FieldOrder); }
        self.slot.fields[field]=Some(value);
        self.slot.initialized+=1;
        Ok(())
    }
}
impl<T: Copy,const F: usize> Drop for Destination<'_,T,F> {
    fn drop(&mut self) {
        if self.slot.phase == Phase::Initializing {
            self.slot.clear();
            self.slot.phase=Phase::Reserved;
        }
    }
}

/// Arena is sole mutable authority. Keys identify storage/object lifetimes,
/// not independently owned capabilities. Supervisor must ensure non-reused
/// actor/incarnation/arena identities; this does not authenticate callers.
pub struct PlacementArena<T: Copy,const F: usize,const N: usize> {
    actor:u64, incarnation:u64, arena:u64, slots:[Slot<T,F>;N],
}
impl<T: Copy,const F: usize,const N: usize> PlacementArena<T,F,N> {
    pub fn new(actor:u64, incarnation:u64, arena:u64)->Result<Self,PlacementError> {
        if actor==0 || incarnation==0 || arena==0 {return Err(PlacementError::InvalidIdentity);}
        if F==0 || F>64 || N>MAX_ARENA_SLOTS ||
            std::mem::size_of::<Slot<T,F>>().checked_mul(N).is_none_or(|b|b>MAX_ARENA_INLINE_BYTES) {
            return Err(PlacementError::InvalidCapacity);
        }
        Ok(Self{actor,incarnation,arena,slots:std::array::from_fn(|_|Slot{
            storage_gen:1,object_gen:0,phase:Phase::Free,fields:[None;F],initialized:0
        })})
    }
    pub fn reserve(&mut self)->Result<StorageKey,PlacementError> {
        let (i,s)=self.slots.iter_mut().enumerate().find(|(_,s)|
            s.phase==Phase::Free && s.storage_gen!=u64::MAX && s.object_gen!=u64::MAX)
            .ok_or(PlacementError::Exhausted)?;
        s.phase=Phase::Reserved;
        Ok(StorageKey{actor:self.actor,incarnation:self.incarnation,arena:self.arena,slot:i,generation:s.storage_gen})
    }
    fn index(&self,k:StorageKey)->Result<usize,PlacementError>{
        if (k.actor,k.incarnation,k.arena)!=(self.actor,self.incarnation,self.arena) {return Err(PlacementError::Foreign);}
        let s=self.slots.get(k.slot).ok_or(PlacementError::StaleStorage)?;
        if s.storage_gen!=k.generation || s.phase==Phase::Free {return Err(PlacementError::StaleStorage);}
        Ok(k.slot)
    }
    fn live_index(&self,k:ObjectKey)->Result<usize,PlacementError>{
        let i=self.index(k.storage)?;
        let s=&self.slots[i];
        if s.phase!=Phase::Live || s.object_gen!=k.generation {return Err(PlacementError::StaleObject);}
        Ok(i)
    }
    pub fn initialize<E>(&mut self,k:StorageKey,init:impl FnOnce(&mut Destination<'_,T,F>)->Result<(),E>)->Result<ObjectKey,InitError<E>>{
        let i=self.index(k).map_err(InitError::Placement)?;
        let slot=&mut self.slots[i];
        if slot.phase!=Phase::Reserved {return Err(InitError::Placement(PlacementError::WrongPhase));}
        let generation=slot.object_gen.checked_add(1).ok_or(InitError::Placement(PlacementError::GenerationExhausted))?;
        slot.phase=Phase::Initializing;
        let dst=&mut Destination{slot,local_only:std::marker::PhantomData};
        init(dst).map_err(InitError::Constructor)?;
        if dst.slot.initialized!=F {return Err(InitError::Placement(PlacementError::Incomplete));}
        dst.slot.object_gen=generation;
        dst.slot.phase=Phase::Live;
        Ok(ObjectKey{storage:k,generation})
    }
    pub fn read(&self,k:ObjectKey,field:usize)->Result<&T,PlacementError>{
        let i=self.live_index(k)?;
        self.slots[i].fields.get(field).and_then(Option::as_ref).ok_or(PlacementError::FieldOrder)
    }
    pub fn destroy(&mut self,k:ObjectKey)->Result<(),PlacementError>{
        let i=self.live_index(k)?;
        let s=&mut self.slots[i];
        s.clear();
        s.phase=Phase::Reserved;
        Ok(())
    }
    pub fn free(&mut self,k:StorageKey)->Result<(),PlacementError>{
        let i=self.index(k)?;
        let s=&mut self.slots[i];
        if s.phase!=Phase::Reserved {return Err(PlacementError::WrongPhase);}
        s.storage_gen=s.storage_gen.saturating_add(1);
        s.phase=Phase::Free;
        Ok(())
    }
    pub fn reserved_count(&self)->usize{self.slots.iter().filter(|s|s.phase!=Phase::Free).count()}
    pub fn live_count(&self)->usize{self.slots.iter().filter(|s|s.phase==Phase::Live).count()}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_wrap_generations() {
        let mut a=PlacementArena::<u64,1,1>::new(1,1,1).unwrap();
        a.slots[0].object_gen=u64::MAX-1;
        let s=a.reserve().unwrap();
        let o=a.initialize(s,|d|d.write(0,42)).unwrap();
        a.destroy(o).unwrap();
        assert_eq!(a.initialize::<()>(s,|_|panic!("retired")),Err(InitError::Placement(PlacementError::GenerationExhausted)));
        a.free(s).unwrap();
        assert_eq!(a.reserve(),Err(PlacementError::Exhausted));
        let mut b=PlacementArena::<u64,1,1>::new(1,1,2).unwrap();
        b.slots[0].storage_gen=u64::MAX-1;
        let s=b.reserve().unwrap();b.free(s).unwrap();
        assert_eq!(b.reserve(),Err(PlacementError::Exhausted));
    }
}
