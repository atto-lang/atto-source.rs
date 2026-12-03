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
