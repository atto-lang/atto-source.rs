//! Host-only OwnedBytes adapter over the actual ActorSlabHeap.
//! No guest linkage, no ambient owner issuance, no zero-GC claim.
//! The heap is exclusively owned by this wrapper; raw Ref32 never escapes.
#![allow(dead_code)]
#[path = "slab_utf8.rs"]
pub(crate) mod utf8;
use crate::actor_slab_heap::{ActorSlabHeap, Config, Handle32, SlabError, Stats};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Domain { pub(crate) tenant: u64, pub(crate) actor: u64, pub(crate) incarnation: u64, pub(crate) epoch: u64 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RegionKey { domain: Domain, handle: Handle32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry { handle: Handle32, capacity: usize }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault { Owner, Stale, Bounds, Quota, Slots, Heap(SlabError), Injected }
pub(crate) struct SlabOwnedBytes {
    domain: Domain,
    heap: ActorSlabHeap,
    entries: [Option<Entry>; 4],
    logical_limit: usize,
    charged: usize,
    #[cfg(test)]
    allocations: usize,
    #[cfg(test)]
    copied_bytes: usize,
    #[cfg(test)]
    peak_requested: usize,
}
impl SlabOwnedBytes {
    /// Trusted runtime must issue a nonrepeating domain; this adapter does not issue it.
    /// Slab committed budget is enforced independently of this logical capacity ledger.
    pub(crate) fn new(domain: Domain, config: Config, logical_limit: usize) -> Result<Self, Fault> {
        if domain.tenant == 0 || domain.actor == 0 || domain.incarnation == 0 || domain.epoch == 0 { return Err(Fault::Owner); }
        if config.handle_capacity == 0 || logical_limit > u32::MAX as usize { return Err(Fault::Quota); }
        let heap = ActorSlabHeap::new(config).map_err(Fault::Heap)?;
        Ok(Self { domain, heap, entries: [None;4], logical_limit, charged:0,
            #[cfg(test)] allocations:0,
            #[cfg(test)] copied_bytes:0,
            #[cfg(test)] peak_requested:0,
        })
    }
    fn owner(&self, caller: Domain) -> Result<(),Fault> {
        if caller != self.domain { Err(Fault::Owner) } else { Ok(()) }
    }
    fn entry(&self, caller: Domain, key: RegionKey) -> Result<(usize,Entry),Fault> {
        self.owner(caller)?;
        if key.domain != self.domain { return Err(Fault::Stale); }
        self.entries.iter().enumerate().find_map(|(i,e)| e.filter(|v|v.handle==key.handle).map(|v|(i,v))).ok_or(Fault::Stale)
    }
    fn allocate_block(&mut self, capacity: usize) -> Result<Handle32, Fault> {
        let handle = self.heap.allocate_handle(capacity, 8).map_err(Fault::Heap)?;
        #[cfg(test)]
        {
            self.allocations += 1;
            self.peak_requested = self.peak_requested.max(self.charged + capacity);
        }
        Ok(handle)
    }
    pub(crate) fn allocate(&mut self, caller: Domain, capacity: usize) -> Result<RegionKey,Fault> {
        self.owner(caller)?;
        if capacity==0 { return Err(Fault::Bounds); }
        if capacity>self.logical_limit-self.charged { return Err(Fault::Quota); }
        let i=self.entries.iter().position(Option::is_none).ok_or(Fault::Slots)?;
        let h=self.allocate_block(capacity)?;
        self.entries[i]=Some(Entry{handle:h,capacity});
        self.charged+=capacity;
        Ok(RegionKey{domain:self.domain,handle:h})
    }
    pub(crate) fn view(&self, caller: Domain, key: RegionKey, length: usize) -> Result<&[u8],Fault> {
        let (_,e)=self.entry(caller,key)?;
        if length>e.capacity { return Err(Fault::Bounds); }
        let r=self.heap.resolve_handle(e.handle).map_err(Fault::Heap)?;
        self.heap.bytes(r,length).map_err(Fault::Heap)
    }
    pub(crate) fn write(&mut self, caller: Domain, key: RegionKey, offset: usize, byte: u8) -> Result<(),Fault> {
        let (_,e)=self.entry(caller,key)?;
        if offset>=e.capacity { return Err(Fault::Bounds); }
        let r=self.heap.resolve_handle(e.handle).map_err(Fault::Heap)?;
        self.heap.bytes_mut(r,e.capacity).map_err(Fault::Heap)?[offset]=byte;
        Ok(())
    }
    pub(crate) fn retire(&mut self,caller:Domain,key:RegionKey)->Result<(),Fault>{
        let (i,e)=self.entry(caller,key)?;
        self.heap.free_handle(e.handle).map_err(Fault::Heap)?;
        self.entries[i]=None;
        self.charged-=e.capacity;
        Ok(())
    }
    pub(crate) fn grow(&mut self,caller:Domain,key:RegionKey,used:usize,capacity:usize)->Result<RegionKey,Fault>{
        self.grow_inner(caller,key,used,capacity,false)
    }
    fn grow_inner(&mut self,caller:Domain,key:RegionKey,used:usize,capacity:usize,fail:bool)->Result<RegionKey,Fault>{
        if capacity < self.entry(caller,key)?.1.capacity { return Err(Fault::Bounds); }
        self.resize_inner(caller,key,used,capacity,fail)
    }
    // Only a live owner can request compaction. Empty storage retires separately.
    fn resize_inner(&mut self,caller:Domain,key:RegionKey,used:usize,capacity:usize,fail:bool)->Result<RegionKey,Fault>{
        let (i,old)=self.entry(caller,key)?;
        if capacity==0 || used>old.capacity || used>capacity { return Err(Fault::Bounds); }
        if capacity==old.capacity { return Ok(key); }
        if capacity>self.logical_limit-self.charged { return Err(Fault::Quota); }
        let old_ref=self.heap.resolve_handle(old.handle).map_err(Fault::Heap)?;
        self.heap.bytes(old_ref,used).map_err(Fault::Heap)?;
        let fresh=self.allocate_block(capacity)?;
        // No heap growth between resolving references and copying. No raw word escapes.
        let copy_result=(||->Result<(),Fault>{
            let fresh_ref=self.heap.resolve_handle(fresh).map_err(Fault::Heap)?;
            self.heap.copy_range(old_ref, 0, fresh_ref, 0, used).map_err(Fault::Heap)?;
            #[cfg(test)]
            { self.copied_bytes += used; }
            if fail { return Err(Fault::Injected); }
            Ok(())
        })();
        if let Err(err)=copy_result {
            self.heap.free_handle(fresh).expect("unpublished replacement must retire");
            return Err(err);
        }
        if let Err(err)=self.heap.free_handle(old.handle) {
            self.heap.free_handle(fresh).expect("unpublished replacement must retire");
            return Err(Fault::Heap(err));
        }
        self.entries[i]=Some(Entry{handle:fresh,capacity});
        self.charged=self.charged-old.capacity+capacity;
        Ok(RegionKey{domain:self.domain,handle:fresh})
    }
    pub(crate) fn stats(&self)->Stats { self.heap.stats() }
}
#[cfg(test)]
mod tests {
    use super::*;
    const A:Domain=Domain{tenant:1,actor:2,incarnation:3,epoch:4};
    const B:Domain=Domain{tenant:1,actor:2,incarnation:4,epoch:4};
    fn config()->Config { let mut c=Config::new(65536,65536); c.handle_capacity=8; c.commit_granule=4096; c }
    #[test]
    fn actual_slab_growth_rollback_and_rounded_charge(){
        let mut a=SlabOwnedBytes::new(A,config(),4096).unwrap();
        let x=a.allocate(A,300).unwrap();
        let other=a.allocate(A,17).unwrap();
        for i in 0..300 { a.write(A,x,i,(i%251) as u8).unwrap(); }
        a.write(A,other,0,99).unwrap();
        let before=a.stats().live_block_bytes;
        assert!(before>=317);
        assert_eq!(a.grow_inner(A,x,300,600,true),Err(Fault::Injected));
        assert_eq!(a.charged,317);
        assert_eq!(a.stats().live_block_bytes,before);
        for i in 0..300 { assert_eq!(a.view(A,x,300).unwrap()[i],(i%251) as u8); }
        let y=a.grow(A,x,300,600).unwrap();
        assert_eq!(a.view(A,x,1),Err(Fault::Stale));
        assert_eq!(a.charged,617);
        for i in 0..300 { assert_eq!(a.view(A,y,600).unwrap()[i],(i%251) as u8); }
        assert!(a.view(A,y,600).unwrap()[300..].iter().all(|b|*b==0));
        assert_eq!(a.view(A,other,1).unwrap(), &[99]);
        a.retire(A,y).unwrap(); a.retire(A,other).unwrap();
        assert_eq!(a.charged,0); assert_eq!(a.stats().live_block_bytes,0);
    }
    #[test]
    fn logical_quota_and_domain_binding(){
        let mut a=SlabOwnedBytes::new(A,config(),10).unwrap();
        let mut b=SlabOwnedBytes::new(B,config(),10).unwrap();
        let x=a.allocate(A,4).unwrap(); let y=b.allocate(B,4).unwrap();
        assert_eq!(x.handle,y.handle);
        assert_eq!(b.view(B,x,1),Err(Fault::Stale));
        assert_eq!(b.write(B,x,0,1),Err(Fault::Stale));
        assert_eq!(b.retire(B,x),Err(Fault::Stale));
        assert_eq!(b.view(A,y,1),Err(Fault::Owner));
        assert_eq!(a.grow(A,x,4,7),Err(Fault::Quota));
        assert_eq!(a.view(A,x,5),Err(Fault::Bounds));
        assert_eq!(a.write(A,x,4,1),Err(Fault::Bounds));
        assert_eq!(a.grow(A,x,4,4),Ok(x));
        assert_eq!(a.charged,4);
    }
    #[test]
    fn descriptor_limit_and_slab_handle_exhaustion(){
        let mut c=config(); c.handle_capacity=1;
        let mut a=SlabOwnedBytes::new(A,c,100).unwrap();
        let x=a.allocate(A,4).unwrap();
        assert_eq!(a.grow(A,x,4,8),Err(Fault::Heap(SlabError::HandleTableFull)));
        assert_eq!(a.charged,4);
        assert_eq!(a.view(A,x,4).unwrap(), &[0;4]);
        a.retire(A,x).unwrap();
        let y=a.allocate(A,4).unwrap();
        assert_ne!(x,y);
        assert_eq!(a.view(A,x,1),Err(Fault::Stale));
        let mut b=SlabOwnedBytes::new(A,config(),100).unwrap();
        for _ in 0..4 { b.allocate(A,4).unwrap(); }
        assert_eq!(b.allocate(A,4),Err(Fault::Slots));
    }
}
