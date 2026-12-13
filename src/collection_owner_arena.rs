//! Actual host storage differential: fixed inline i64 cells vs existing OwnerArena.
//! This is NOT guest lowering or a raw Offset32 ABI. OwnerArena owns the backing
//! allocation and opaque epoch-fenced handles. No new allocation on read/write.
use crate::owner_arena::{OwnerArena,ArenaHandle,ArenaError};
use crate::collection_storage_placement::{self as placement,Facts,Lifetime,Storage};

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Error { IndexOutOfBounds, Placement(placement::Error), Arena(ArenaError), Extent }
impl From<ArenaError> for Error { fn from(e:ArenaError)->Self{Self::Arena(e)} }
impl From<placement::Error> for Error { fn from(e:placement::Error)->Self{Self::Placement(e)} }

fn slot(len:usize,index:i64)->Result<usize,Error>{
    if index<0 || (index as u64)>=len as u64{return Err(Error::IndexOutOfBounds)}
    usize::try_from(index).map_err(|_|Error::IndexOutOfBounds)
}
/// Caller-owned fixed inline storage. Actual frame placement is a compiler
/// decision; the host type does not assert that an enclosing value is on stack.
pub struct InlineSequence<const N:usize>{cells:[i64;N]}
impl<const N:usize> InlineSequence<N>{
    pub fn new(cells:[i64;N])->Self{Self{cells}}
    pub fn get(&self,index:i64)->Result<i64,Error>{Ok(self.cells[slot(N,index)?])}
    pub fn set(&mut self,index:i64,value:i64)->Result<(),Error>{self.cells[slot(N,index)?]=value;Ok(())}
}
/// OwnerArena-backed sequence. The handle is opaque, never serialized as a raw
/// heap offset. Reuse of a region invalidates old sequences through epoch checks.
pub struct ArenaSequence{handle:ArenaHandle,len:usize}
impl ArenaSequence{
    pub fn new(arena:&mut OwnerArena,initial:&[i64])->Result<Self,Error>{
        let len=u64::try_from(initial.len()).map_err(|_|Error::Extent)?;
        let bytes=match placement::plan(Facts{static_len:None,len,lifetime:Lifetime::OwnerRegion,
            ownership_proved:true,identity_observable:true,stack_remaining:0,heap_remaining:arena.remaining_bytes() as u64})?{
            Storage::Heap32{bytes}=>usize::try_from(bytes).map_err(|_|Error::Extent)?,
            Storage::Stack{..}=>return Err(Error::Extent),
        };
        let handle=arena.allocate(bytes,8)?;
        // Freshly minted handle, exact length, exclusive borrow. No user code
        // or fallible conversion occurs during initialization.
        let dst=arena.write(handle).expect("fresh exclusive arena handle");
        assert_eq!(dst.len(),bytes);
        for (chunk,value) in dst.chunks_exact_mut(8).zip(initial){chunk.copy_from_slice(&value.to_le_bytes());}
        Ok(Self{handle,len:initial.len()})
    }
    fn span(&self,index:i64)->Result<core::ops::Range<usize>,Error>{
        let s=slot(self.len,index)?.checked_mul(8).ok_or(Error::Extent)?;
        Ok(s..s.checked_add(8).ok_or(Error::Extent)?)
    }
    pub fn get(&self,arena:&OwnerArena,index:i64)->Result<i64,Error>{
        let bytes=arena.read(self.handle)?;
        let span=self.span(index)?;
        let word: [u8;8]=bytes.get(span).ok_or(Error::Extent)?.try_into().map_err(|_|Error::Extent)?;
        Ok(i64::from_le_bytes(word))
    }
    pub fn set(&self,arena:&mut OwnerArena,index:i64,value:i64)->Result<(),Error>{
        let bytes=arena.write(self.handle)?;
        let span=self.span(index)?;
        bytes.get_mut(span).ok_or(Error::Extent)?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn differential<const N:usize>() -> usize {
        let initial=core::array::from_fn::<_,N,_>(|i|i as i64*17-32);
        let mut inline=InlineSequence::new(initial);
        let mut arena=OwnerArena::new(4096).unwrap();
        let prefix=arena.allocate(8,8).unwrap();arena.write(prefix).unwrap().fill(0xa5);
        let seq=ArenaSequence::new(&mut arena,&initial).unwrap();
        let suffix=arena.allocate(8,8).unwrap();arena.write(suffix).unwrap().fill(0x5a);
        let used=arena.used_bytes();
        let mut oracle=initial;
        let mut cases=0;
        for index in (-20..=20).chain([i64::MIN,-4294967296,2147483648,4294967296,i64::MAX]){
            for value in [i64::MIN,-1,0,42,i64::MAX]{
                let valid=index>=0&&(index as u64)<N as u64;
                let expected=if valid{oracle[index as usize]=value;Ok(())}else{Err(Error::IndexOutOfBounds)};
                assert_eq!(inline.set(index,value),expected);
                assert_eq!(seq.set(&mut arena,index,value),expected);
                assert_eq!(inline.get(index),if valid{Ok(value)}else{Err(Error::IndexOutOfBounds)});
                assert_eq!(seq.get(&arena,index),if valid{Ok(value)}else{Err(Error::IndexOutOfBounds)});
                for (i,v) in oracle.iter().enumerate(){assert_eq!(inline.get(i as i64),Ok(*v));assert_eq!(seq.get(&arena,i as i64),Ok(*v));}
                assert_eq!(arena.read(prefix).unwrap(),&[0xa5;8]);
                assert_eq!(arena.read(suffix).unwrap(),&[0x5a;8]);
                assert_eq!(arena.used_bytes(),used);
                cases+=1;
            }
        }
        cases
    }
    #[test]
    fn stack_inline_and_owner_arena_match(){
        let n=differential::<1>()+differential::<2>()+differential::<3>()+differential::<8>()+differential::<16>();
        assert_eq!(n,1150);
        println!("COLLECTION_OWNER_ARENA_DIFFERENTIAL_PASS cases={n} guest_refinement=false");
    }
    #[test]
    fn epoch_foreign_region_exhaustion_and_alignment(){
        let mut a=OwnerArena::new(24).unwrap();
        let sentinel=a.allocate(1,1).unwrap();a.write(sentinel).unwrap()[0]=77;
        let seq=ArenaSequence::new(&mut a,&[11,22]).unwrap();
        assert_eq!(a.used_bytes(),24);
        assert!(ArenaSequence::new(&mut a,&[33]).is_err());
        assert_eq!(a.used_bytes(),24);assert_eq!(a.read(sentinel).unwrap(),&[77]);
        assert_eq!(seq.get(&a,1),Ok(22));
        let mut b=OwnerArena::new(24).unwrap();
        let other=ArenaSequence::new(&mut b,&[99]).unwrap();
        assert_eq!(seq.set(&mut b,0,42),Err(Error::Arena(ArenaError::ForeignArena)));
        assert_eq!(other.get(&b,0),Ok(99));
        a.reset().unwrap();
        let fresh=ArenaSequence::new(&mut a,&[88]).unwrap();
        assert_eq!(seq.set(&mut a,0,42),Err(Error::Arena(ArenaError::StaleHandle)));
        assert_eq!(fresh.get(&a,0),Ok(88));
        a.retire();
        assert_eq!(fresh.get(&a,0),Err(Error::Arena(ArenaError::Retired)));
        let mut tight=OwnerArena::new(9).unwrap();
        let p=tight.allocate(1,1).unwrap();tight.write(p).unwrap()[0]=123;
        // Payload fits remaining bytes, but alignment does not.
        assert!(ArenaSequence::new(&mut tight,&[1]).is_err());
        assert_eq!(tight.used_bytes(),1);assert_eq!(tight.read(p).unwrap(),&[123]);
        println!("COLLECTION_OWNER_ARENA_LIFECYCLE_PASS");
    }
}

/// Trusted host-side admission failure. This is not a guest error ABI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AdmittedError {
    Placement(placement::StrictError),
    Arena(ArenaError),
    Extent,
}
impl ArenaSequence {
    /// Explicit host operation, with the effect decision supplied by trusted
    /// lowering/caller policy. No guest may supply its own authority bit.
    /// None is an empty descriptor without any backing reservation.
    /// The existing arena must already have been admitted by its owner.
    pub fn new_with_effect(
        arena: &mut OwnerArena, initial: &[i64], allocation_allowed: bool,
    ) -> Result<Option<Self>, AdmittedError> {
        if arena.is_retired() { return Err(AdmittedError::Arena(ArenaError::Retired)); }
        let len = u64::try_from(initial.len()).map_err(|_| AdmittedError::Extent)?;
        let plan = placement::plan_strict(placement::StrictFacts {
            kind: placement::StrictKind::Dynamic,
            facts: Facts { static_len: None, len, lifetime: Lifetime::OwnerRegion,
                ownership_proved: true, identity_observable: true, stack_remaining: 0,
                heap_remaining: arena.remaining_bytes() as u64 },
            provided_inline: None, region_proved: true, allocation_allowed,
        }).map_err(AdmittedError::Placement)?;
        let bytes = match plan {
            placement::StrictPlacement::EmptySentinel => return Ok(None),
            placement::StrictPlacement::NewBacking { bytes } =>
                usize::try_from(bytes).map_err(|_| AdmittedError::Extent)?,
            _ => return Err(AdmittedError::Extent),
        };
        let handle = arena.allocate(bytes, 8).map_err(AdmittedError::Arena)?;
        // Exclusive arena access and a newly issued exact-size handle.
        // Scalar writes are infallible; no callbacks or suspension.
        let dst = arena.write(handle).expect("fresh exclusive arena handle");
        assert_eq!(dst.len(), bytes);
        for (chunk, value) in dst.chunks_exact_mut(8).zip(initial) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        Ok(Some(Self { handle, len: initial.len() }))
    }
}
#[cfg(test)]
mod effect_tests {
    use super::*;
    #[test]
    fn authorization_and_physical_alignment_preserve_existing_storage() {
        let mut cases = 0;
        for capacity in 0..=64 {
            for prefix in 0..=capacity.min(9) {
                for len in 0..=6 {
                    for allowed in [false, true] {
                        let mut a = OwnerArena::new(capacity).unwrap();
                        let guard = if prefix > 0 {
                            let h = a.allocate(prefix, 1).unwrap();
                            a.write(h).unwrap().fill(0xa5);
                            Some(h)
                        } else { None };
                        let input = [11, -22, 33, -44, 55, -66];
                        let before = a.used_bytes();
                        let out = ArenaSequence::new_with_effect(&mut a, &input[..len], allowed);
                        let bytes = len * 8;
                        let end = ((prefix + 7) / 8) * 8 + bytes;
                        if len == 0 {
                            assert!(matches!(out, Ok(None)));
                            assert_eq!(a.used_bytes(), before);
                        } else if !allowed {
                            assert!(matches!(out, Err(AdmittedError::Placement(placement::StrictError::AllocationDenied))));
                            assert_eq!(a.used_bytes(), before);
                        } else if bytes > capacity - prefix {
                            assert!(matches!(out, Err(AdmittedError::Placement(placement::StrictError::HeapBudget))));
                            assert_eq!(a.used_bytes(), before);
                        } else if end > capacity {
                            assert!(matches!(out, Err(AdmittedError::Arena(ArenaError::OutOfSpace))));
                            assert_eq!(a.used_bytes(), before);
                        } else {
                            let s = out.unwrap().unwrap();
                            assert_eq!(a.used_bytes(), end);
                            for (i, v) in input[..len].iter().enumerate() {
                                assert_eq!(s.get(&a, i as i64), Ok(*v));
                            }
                        }
                        if let Some(h) = guard {
                            assert!(a.read(h).unwrap().iter().all(|&b| b == 0xa5));
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 8470);
        let mut a = OwnerArena::new(8).unwrap();
        a.retire();
        assert!(matches!(ArenaSequence::new_with_effect(&mut a, &[], false),
            Err(AdmittedError::Arena(ArenaError::Retired))));
        println!("ARENA_EFFECT_ADMISSION_PASS cases={cases} retired_control=1");
    }
}


/// Owned growable i64 buffer on the existing bump arena. One initial cell
/// binds even an empty buffer to its arena/epoch. No raw handle escapes.
/// Old blocks are scrubbed but remain charged until bulk reset; not a
/// reclaiming allocator, guest lowering or actor concurrency admission.
#[derive(Debug)]
pub struct GrowingArenaSequence {
    handle: ArenaHandle,
    len: usize,
    capacity: usize,
}

impl GrowingArenaSequence {
    pub fn new(arena: &mut OwnerArena) -> Result<Self, Error> {
        let handle = arena.allocate(8, 8)?;
        Ok(Self { handle, len: 0, capacity: 1 })
    }

    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
    pub fn capacity(&self) -> usize { self.capacity }

    pub fn get(&self, arena: &OwnerArena, index: i64) -> Result<i64, Error> {
        let bytes = arena.read(self.handle)?;
        let start = slot(self.len, index)?.checked_mul(8).ok_or(Error::Extent)?;
        let raw: [u8; 8] = bytes.get(start..start+8).ok_or(Error::Extent)?
            .try_into().map_err(|_| Error::Extent)?;
        Ok(i64::from_le_bytes(raw))
    }

    pub fn set(&mut self, arena: &mut OwnerArena, index: i64, value: i64) -> Result<(), Error> {
        let bytes = arena.write(self.handle)?;
        let start = slot(self.len, index)?.checked_mul(8).ok_or(Error::Extent)?;
        bytes.get_mut(start..start+8).ok_or(Error::Extent)?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// No allocation for spare capacity. Doubling charges the complete
    /// replacement while old storage remains charged. All fallible arithmetic
    /// and arena identity/epoch checks precede publication of length/capacity.
    pub fn try_add(&mut self, arena: &mut OwnerArena, value: i64) -> Result<(), Error> {
        let extent = self.capacity.checked_mul(8).ok_or(Error::Extent)?;
        if arena.read(self.handle)?.len() != extent || self.len > self.capacity {
            return Err(Error::Extent);
        }
        let next_len = self.len.checked_add(1).ok_or(Error::Extent)?;
        let offset = self.len.checked_mul(8).ok_or(Error::Extent)?;
        if self.len == self.capacity {
            let next_capacity = self.capacity.checked_mul(2).ok_or(Error::Extent)?;
            let next_bytes = next_capacity.checked_mul(8).ok_or(Error::Extent)?;
            let handle = arena.grow_private_buffer(self.handle, next_bytes, 8)?;
            self.handle = handle;
            self.capacity = next_capacity;
        }
        // The handle is private, fresh/live and the offset is within the
        // admitted capacity. Exclusive arena borrow forbids reset or another
        // allocation between the checks and this write.
        arena.write(self.handle).expect("validated private buffer")[offset..offset+8]
            .copy_from_slice(&value.to_le_bytes());
        self.len = next_len;
        Ok(())
    }
}

// A loan exposes only initialized cells, never spare capacity or handles.
// Borrowing the entire arena is conservative but prevents relocation/reset
// while any slice is live. It does not certify guest or actor-level loans.
pub struct ArrayReadLoan<'a> { bytes: &'a [u8] }
pub struct ArrayWriteLoan<'a> { bytes: &'a mut [u8] }

fn loan_span(len: usize, lo: i64, hi: i64) -> Result<core::ops::Range<usize>, Error> {
    if lo < 0 || hi < lo || (hi as u64) > len as u64 {
        return Err(Error::IndexOutOfBounds);
    }
    let start = usize::try_from(lo).map_err(|_| Error::Extent)?.checked_mul(8).ok_or(Error::Extent)?;
    let end = usize::try_from(hi).map_err(|_| Error::Extent)?.checked_mul(8).ok_or(Error::Extent)?;
    Ok(start..end)
}

fn loan_get(bytes: &[u8], index: i64) -> Result<i64, Error> {
    let start = slot(bytes.len()/8,index)?.checked_mul(8).ok_or(Error::Extent)?;
    let raw: [u8;8] = bytes.get(start..start+8).ok_or(Error::Extent)?.try_into().map_err(|_|Error::Extent)?;
    Ok(i64::from_le_bytes(raw))
}
impl ArrayReadLoan<'_> {
    pub fn len(&self) -> usize { self.bytes.len()/8 }
    pub fn is_empty(&self) -> bool { self.bytes.is_empty() }
    pub fn get(&self,index:i64) -> Result<i64,Error> { loan_get(self.bytes,index) }
}
impl ArrayWriteLoan<'_> {
    pub fn len(&self) -> usize { self.bytes.len()/8 }
    pub fn is_empty(&self) -> bool { self.bytes.is_empty() }
    pub fn get(&self,index:i64) -> Result<i64,Error> { loan_get(self.bytes,index) }
    pub fn set(&mut self,index:i64,value:i64) -> Result<(),Error> {
        let start=slot(self.len(),index)?.checked_mul(8).ok_or(Error::Extent)?;
        self.bytes.get_mut(start..start+8).ok_or(Error::Extent)?.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }
}

impl GrowingArenaSequence {
    /// Borrow a half-open initialized subrange.
    ///
    /// ```compile_fail,E0502
    /// use atto_compiler::{owner_arena::OwnerArena,collection_owner_arena::GrowingArenaSequence};
    /// let mut a=OwnerArena::new(128).unwrap();
    /// let mut v=GrowingArenaSequence::new(&mut a).unwrap();
    /// v.try_add(&mut a,42).unwrap();
    /// let loan=v.read_loan(&a,0,1).unwrap();
    /// v.try_add(&mut a,7).unwrap();
    /// assert_eq!(loan.get(0).unwrap(),42);
    /// ```
    ///
    /// ```compile_fail,E0502
    /// use atto_compiler::{owner_arena::OwnerArena,collection_owner_arena::GrowingArenaSequence};
    /// let mut a=OwnerArena::new(128).unwrap();
    /// let v=GrowingArenaSequence::new(&mut a).unwrap();
    /// let loan=v.read_loan(&a,0,0).unwrap();
    /// a.reset().unwrap();
    /// assert!(loan.is_empty());
    /// ```
    pub fn read_loan<'a>(&'a self,arena:&'a OwnerArena,lo:i64,hi:i64)->Result<ArrayReadLoan<'a>,Error>{
        let bytes=arena.read(self.handle)?;
        let span=loan_span(self.len,lo,hi)?;
        Ok(ArrayReadLoan{bytes:bytes.get(span).ok_or(Error::Extent)?})
    }

    /// Exclusive mutation of initialized cells only.
    ///
    /// ```compile_fail,E0499
    /// use atto_compiler::{owner_arena::OwnerArena,collection_owner_arena::GrowingArenaSequence};
    /// let mut a=OwnerArena::new(128).unwrap();
    /// let mut v=GrowingArenaSequence::new(&mut a).unwrap();
    /// v.try_add(&mut a,42).unwrap();
    /// let mut first=v.write_loan(&mut a,0,1).unwrap();
    /// let mut second=v.write_loan(&mut a,0,1).unwrap();
    /// first.set(0,1).unwrap();
    /// second.set(0,2).unwrap();
    /// ```
    pub fn write_loan<'a>(&'a mut self,arena:&'a mut OwnerArena,lo:i64,hi:i64)->Result<ArrayWriteLoan<'a>,Error>{
        let bytes=arena.write(self.handle)?;
        let span=loan_span(self.len,lo,hi)?;
        Ok(ArrayWriteLoan{bytes:bytes.get_mut(span).ok_or(Error::Extent)?})
    }
}

#[cfg(test)]
mod growing_loan_tests {
    use super::*;
    #[test]
    fn exhaustive_initialized_half_open_ranges() {
        let mut cases=0;
        for n in 0..=12 {
            let mut a=OwnerArena::new(512).unwrap();
            let mut v=GrowingArenaSequence::new(&mut a).unwrap();
            let guard=a.allocate(8,8).unwrap();
            a.write(guard).unwrap().fill(0xa5);
            let mut oracle=Vec::new();
            for i in 0..n { v.try_add(&mut a,i*17).unwrap(); oracle.push(i*17); }
            let used=a.used_bytes();
            let indices:Vec<i64>=(-1..=n+1).chain([i64::MIN,4294967296,i64::MAX]).collect();
            for &lo in &indices { for &hi in &indices {
                let valid=0<=lo&&lo<=hi&&hi<=n;
                if valid {
                    {
                        let first=v.read_loan(&a,lo,hi).unwrap();
                        let second=v.read_loan(&a,lo,hi).unwrap();
                        assert_eq!(first.len(),(hi-lo) as usize);
                        for i in 0..hi-lo {
                            assert_eq!(first.get(i),Ok(oracle[(lo+i) as usize]));
                            assert_eq!(second.get(i),first.get(i));
                        }
                        assert_eq!(first.get(hi-lo),Err(Error::IndexOutOfBounds));
                    }
                    {
                        let mut w=v.write_loan(&mut a,lo,hi).unwrap();
                        for i in 0..hi-lo { w.set(i,42-i).unwrap(); oracle[(lo+i) as usize]=42-i; }
                        for i in [i64::MIN,-1,hi-lo,4294967296,i64::MAX] {
                            assert_eq!(w.set(i,99),Err(Error::IndexOutOfBounds));
                        }
                    }
                } else {
                    assert!(matches!(v.read_loan(&a,lo,hi),Err(Error::IndexOutOfBounds)));
                    assert!(matches!(v.write_loan(&mut a,lo,hi),Err(Error::IndexOutOfBounds)));
                }
                for (i,&expected) in oracle.iter().enumerate() { assert_eq!(v.get(&a,i as i64),Ok(expected)); }
                assert_eq!(a.used_bytes(),used);
                assert_eq!(a.read(guard).unwrap(), &[0xa5;8]);
                cases+=1;
            }}
            v.try_add(&mut a,99).unwrap();
            assert_eq!(v.get(&a,n),Ok(99));
        }
        assert_eq!(cases,2054);
        println!("ARRAY_LOAN_RANGE_PASS cases={cases}");
    }

    #[test]
    fn empty_range_still_requires_live_arena_authority() {
        let mut a=OwnerArena::new(128).unwrap();
        let mut b=OwnerArena::new(128).unwrap();
        let mut v=GrowingArenaSequence::new(&mut a).unwrap();
        assert!(matches!(v.read_loan(&b,0,0),Err(Error::Arena(ArenaError::ForeignArena))));
        assert!(matches!(v.write_loan(&mut b,0,0),Err(Error::Arena(ArenaError::ForeignArena))));
        a.reset().unwrap();
        assert!(matches!(v.read_loan(&a,0,0),Err(Error::Arena(ArenaError::StaleHandle))));
        assert!(matches!(v.write_loan(&mut a,0,0),Err(Error::Arena(ArenaError::StaleHandle))));
        a.retire();
        assert!(matches!(v.write_loan(&mut a,0,0),Err(Error::Arena(ArenaError::Retired))));
    }
}

#[cfg(test)]
mod growing_tests {
    use super::*;

    #[test]
    fn growth_matches_vec_and_charges_every_bump_allocation() {
        let mut attempts = 0;
        let mut denied = 0;
        for budget in 0..=320 {
            let mut arena = OwnerArena::new(budget).unwrap();
            if budget < 9 {
                let result = GrowingArenaSequence::new(&mut arena);
                assert_eq!(result.is_ok(), budget >= 8);
                continue;
            }
            let sentinel = arena.allocate(1,1).unwrap();
            arena.write(sentinel).unwrap()[0] = 0xa5;
            if budget < 16 {
                assert!(GrowingArenaSequence::new(&mut arena).is_err());
                assert_eq!(arena.used_bytes(),1);
                continue;
            }
            let mut seq = GrowingArenaSequence::new(&mut arena).unwrap();
            let mut oracle = Vec::new();
            let mut cap = 1usize;
            let mut used = 16usize;
            for n in 0..40 {
                let value = if n % 3 == 0 { i64::MIN } else { n as i64 * 17 };
                let extra = if oracle.len() == cap { cap * 16 } else { 0 };
                let before = (seq.handle, seq.len(), seq.capacity(), arena.used_bytes());
                let result = seq.try_add(&mut arena, value);
                if used + extra <= budget {
                    assert_eq!(result, Ok(()));
                    if extra != 0 {
                        assert!(arena.read(before.0).unwrap().iter().all(|b| *b == 0));
                        cap *= 2;
                        used += extra;
                    }
                    oracle.push(value);
                } else {
                    assert_eq!(result, Err(Error::Arena(ArenaError::OutOfSpace)));
                    assert_eq!((seq.handle, seq.len(), seq.capacity(), arena.used_bytes()), before);
                    denied += 1;
                }
                assert_eq!(seq.len(), oracle.len());
                assert_eq!(seq.capacity(), cap);
                assert_eq!(arena.used_bytes(), used);
                assert_eq!(arena.read(sentinel).unwrap(), &[0xa5]);
                for (i,v) in oracle.iter().enumerate() {
                    assert_eq!(seq.get(&arena,i as i64),Ok(*v));
                }
                for i in [i64::MIN,-1,oracle.len() as i64,4294967296,i64::MAX] {
                    assert_eq!(seq.get(&arena,i),Err(Error::IndexOutOfBounds));
                    assert_eq!(seq.set(&mut arena,i,99),Err(Error::IndexOutOfBounds));
                }
                attempts += 1;
            }
        }
        assert_eq!(attempts, 12200);
        assert!(denied > 0);
        println!("GROWING_ARENA_PASS attempts={attempts} denied={denied}");
    }

    #[test]
    fn foreign_stale_and_retired_empty_and_nonempty_buffers_fail_closed() {
        for filled in [false,true] {
            let mut a=OwnerArena::new(128).unwrap();
            let mut b=OwnerArena::new(128).unwrap();
            let mut seq=GrowingArenaSequence::new(&mut a).unwrap();
            if filled { seq.try_add(&mut a,42).unwrap(); }
            assert_eq!(seq.try_add(&mut b,1),Err(Error::Arena(ArenaError::ForeignArena)));
            assert_eq!(b.used_bytes(),0);
            a.reset().unwrap();
            let fresh=GrowingArenaSequence::new(&mut a).unwrap();
            assert_eq!(seq.try_add(&mut a,1),Err(Error::Arena(ArenaError::StaleHandle)));
            assert_eq!(fresh.len(),0);
            assert_eq!(a.used_bytes(),8);
            a.retire();
            assert_eq!(seq.try_add(&mut a,1),Err(Error::Arena(ArenaError::Retired)));
            assert_eq!(a.used_bytes(),0);
        }
    }
}
