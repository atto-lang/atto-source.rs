//! Standalone native backing owner using the physical reservation ledger.
//! Charges requested backing bytes, not allocator metadata or RSS. No guest
//! ABI or scheduler integration. The trusted owner cannot refund before free.
use crate::physical_reservation_ledger_v1::{LedgerError, Reservation, ReservationLedger};
use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::ptr::NonNull;

#[derive(Debug, PartialEq, Eq)]
pub enum BackingError { InvalidSize, Ledger(LedgerError), AllocationFailed }

pub struct ChargedBacking<'a, const N: usize> {
    ledger: &'a ReservationLedger<N>,
    block: Option<Block<'a,N>>,
}
struct Block<'a,const N:usize> {
    ptr: NonNull<u8>, layout: Layout, receipt: Reservation<'a,N>,
}
impl<'a,const N:usize> ChargedBacking<'a,N> {
    pub fn new(ledger:&'a ReservationLedger<N>)->Self { Self{ledger,block:None} }
    pub fn len(&self)->usize {self.block.as_ref().map_or(0,|b|b.layout.size())}
    pub fn bytes(&self)->&[u8] {
        match &self.block {None=>&[],Some(b)=>unsafe{std::slice::from_raw_parts(b.ptr.as_ptr(),b.layout.size())}}
    }
    pub fn bytes_mut(&mut self)->&mut [u8] {
        match &mut self.block {None=>&mut [],Some(b)=>unsafe{std::slice::from_raw_parts_mut(b.ptr.as_ptr(),b.layout.size())}}
    }
    pub fn resize(&mut self,size:usize)->Result<(),BackingError> {
        self.resize_with(size,|layout|unsafe{alloc_zeroed(layout)})
    }
    // Internal allocator seam: caller must return null or a uniquely owned
    // zeroed allocation of exactly the supplied layout from the global allocator.
    fn resize_with(&mut self,size:usize,allocate:impl FnOnce(Layout)->*mut u8)->Result<(),BackingError>{
        if size==self.len(){return Ok(())}
        if size==0 {self.release();return Ok(())}
        let layout=Layout::from_size_align(size,8).map_err(|_|BackingError::InvalidSize)?;
        let receipt=self.ledger.reserve(u64::try_from(size).map_err(|_|BackingError::InvalidSize)?).map_err(BackingError::Ledger)?;
        let Some(ptr)=NonNull::new(allocate(layout)) else {
            // No physical block exists. Return the unused reservation.
            self.ledger.acknowledge_reclaim(receipt).map_err(|(e,_)|BackingError::Ledger(e))?;
            return Err(BackingError::AllocationFailed)
        };
        if let Some(old)=&self.block {
            // Fresh allocation and old backing are independently owned.
            unsafe{std::ptr::copy_nonoverlapping(old.ptr.as_ptr(),ptr.as_ptr(),size.min(old.layout.size()))}
        }
        let old=self.block.replace(Block{ptr,layout,receipt});
        if let Some(old)=old {Self::reclaim(self.ledger,old)}
        Ok(())
    }
    fn reclaim(ledger:&ReservationLedger<N>,b:Block<'a,N>){
        // Clear while allocation is still live. Volatile writes are not a
        // claim that external copies or allocator metadata are scrubbed.
        for i in 0..b.layout.size(){unsafe{std::ptr::write_volatile(b.ptr.as_ptr().add(i),0)}}
        unsafe{dealloc(b.ptr.as_ptr(),b.layout)}
        // If bookkeeping is poisoned the charge stays retained, fail closed.
        let _=ledger.acknowledge_reclaim(b.receipt);
    }
    pub fn release(&mut self){if let Some(b)=self.block.take(){Self::reclaim(self.ledger,b)}}
}
impl<const N:usize> Drop for ChargedBacking<'_,N>{fn drop(&mut self){self.release()}}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn real_peak_and_rollback(){
        for (cap,admit) in [(8,false),(11,false),(12,true),(16,true)]{
            let l=ReservationLedger::<2>::new(cap);
            let mut b=ChargedBacking::new(&l);
            b.resize(4).unwrap();b.bytes_mut().copy_from_slice(&[1,2,3,4]);
            let r=b.resize_with(8,|layout|{assert_eq!(l.used(),Ok(12));unsafe{alloc_zeroed(layout)}});
            assert_eq!(r.is_ok(),admit);
            assert_eq!(&b.bytes()[..4],&[1,2,3,4]);
            if admit{assert_eq!(b.bytes(),&[1,2,3,4,0,0,0,0]);assert_eq!(l.used(),Ok(8))}
            else{assert_eq!(b.len(),4);assert_eq!(l.used(),Ok(4))}
            b.release();assert_eq!(l.used(),Ok(0));
        }
    }
    #[test] fn allocation_failure_refunds_only_new_charge(){
        let l=ReservationLedger::<2>::new(12);
        let mut b=ChargedBacking::new(&l);b.resize(4).unwrap();b.bytes_mut()[0]=42;
        assert_eq!(b.resize_with(8,|_|{assert_eq!(l.used(),Ok(12));std::ptr::null_mut()}),Err(BackingError::AllocationFailed));
        assert_eq!(l.used(),Ok(4));assert_eq!(b.bytes(),&[42,0,0,0]);drop(b);assert_eq!(l.used(),Ok(0));
    }
    #[test] fn shrink_and_sibling(){
        let l=ReservationLedger::<3>::new(16);
        let mut a=ChargedBacking::new(&l);let mut b=ChargedBacking::new(&l);
        a.resize(8).unwrap();b.resize(4).unwrap();a.bytes_mut()[0]=9;b.bytes_mut()[0]=7;
        a.resize(4).unwrap();assert_eq!(a.bytes(),&[9,0,0,0]);assert_eq!(b.bytes(),&[7,0,0,0]);assert_eq!(l.used(),Ok(8));
        a.resize(0).unwrap();assert_eq!(l.used(),Ok(4));drop(b);assert_eq!(l.used(),Ok(0));
    }
}
