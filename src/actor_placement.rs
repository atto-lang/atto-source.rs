//! Fixed-capacity destination-field construction substrate.
//! Homogeneous owned fields, no unsafe, no backing allocation, no guest ABI.
//! Physical struct layout and asynchronous teardown are future work. A field's own destructor may allocate or panic; a second panic during unwinding aborts as in Rust.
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
enum Phase { Free, Reserved, Initializing, Live, Poisoned }

struct Slot<T, const F: usize> {
    storage_gen: u64,
    object_gen: u64,
    phase: Phase,
    fields: [Option<T>; F],
    initialized: usize,
}
impl<T, const F: usize> Slot<T,F> {
    fn drain(&mut self) {
        while self.initialized != 0 {
            self.initialized -= 1;
            // Remove ownership before running arbitrary destructor code.
            drop(self.fields[self.initialized].take());
        }
    }
    fn clear(&mut self) {
        // If a destructor unwinds, finish the remaining reverse-order cleanup.
        // No slot can be published/reused after the cleanup has panicked.
        struct Drain<'a,T,const F:usize>(&'a mut Slot<T,F>);
        impl<T,const F:usize> Drop for Drain<'_,T,F> {
            fn drop(&mut self) { self.0.drain(); }
        }
        let guard=Drain(self);
        guard.0.drain();
    }
    fn rollback(&mut self) {
        self.phase=Phase::Poisoned;
        self.clear();
        self.phase=Phase::Reserved;
    }
}

impl<T,const F:usize> Drop for Slot<T,F> {
    fn drop(&mut self) { self.clear(); }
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
pub struct Destination<'a,T,const F: usize> {
    slot: &'a mut Slot<T,F>,
    local_only: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl<T,const F: usize> Destination<'_,T,F> {
    pub fn write(&mut self, field: usize, value:T) -> Result<(),PlacementError> {
        if field != self.slot.initialized || field >= F { return Err(PlacementError::FieldOrder); }
        self.write_owned(field,value).map_err(|(error,_)|error)
    }
    /// Denied writes return ownership to the caller without dropping the value.
    pub fn write_owned(&mut self, field:usize, value:T)->Result<(),(PlacementError,T)> {
        if field!=self.slot.initialized || field>=F {return Err((PlacementError::FieldOrder,value));}
        self.slot.fields[field]=Some(value);
        self.slot.initialized+=1;
        Ok(())
    }
}
impl<T,const F: usize> Drop for Destination<'_,T,F> {
    fn drop(&mut self) {
        if self.slot.phase == Phase::Initializing {
            self.slot.rollback();
        }
    }
}

/// Arena is sole mutable authority. Keys identify storage/object lifetimes,
/// not independently owned capabilities. Supervisor must ensure non-reused
/// actor/incarnation/arena identities; this does not authenticate callers.
pub struct PlacementArena<T,const F: usize,const N: usize> {
    actor:u64, incarnation:u64, arena:u64, slots:[Slot<T,F>;N],
}
impl<T,const F: usize,const N: usize> PlacementArena<T,F,N> {
    pub fn new(actor:u64, incarnation:u64, arena:u64)->Result<Self,PlacementError> {
        if actor==0 || incarnation==0 || arena==0 {return Err(PlacementError::InvalidIdentity);}
        if F==0 || F>64 || N>MAX_ARENA_SLOTS ||
            std::mem::size_of::<Slot<T,F>>().checked_mul(N).is_none_or(|b|b>MAX_ARENA_INLINE_BYTES) {
            return Err(PlacementError::InvalidCapacity);
        }
        Ok(Self{actor,incarnation,arena,slots:std::array::from_fn(|_|Slot{
            storage_gen:1,object_gen:0,phase:Phase::Free,fields:std::array::from_fn(|_|None),initialized:0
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
        s.rollback();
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
