//! Host-only OwnedBytes adapter over the actual ActorSlabHeap.
//! No guest linkage, no ambient owner issuance, no zero-GC claim.
//! The heap is exclusively owned by this wrapper; raw Ref32 never escapes.
#![allow(dead_code)]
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
}
impl SlabOwnedBytes {
    /// Trusted runtime must issue a nonrepeating domain; this adapter does not issue it.
    /// Slab committed budget is enforced independently of this logical capacity ledger.
    pub(crate) fn new(domain: Domain, config: Config, logical_limit: usize) -> Result<Self, Fault> {
        if domain.tenant == 0 || domain.actor == 0 || domain.incarnation == 0 || domain.epoch == 0 { return Err(Fault::Owner); }
        if config.handle_capacity == 0 || logical_limit > u32::MAX as usize { return Err(Fault::Quota); }
        let heap = ActorSlabHeap::new(config).map_err(Fault::Heap)?;
        Ok(Self { domain, heap, entries: [None;4], logical_limit, charged:0 })
    }
    fn owner(&self, caller: Domain) -> Result<(),Fault> {
        if caller != self.domain { Err(Fault::Owner) } else { Ok(()) }
    }
    fn entry(&self, caller: Domain, key: RegionKey) -> Result<(usize,Entry),Fault> {
        self.owner(caller)?;
        if key.domain != self.domain { return Err(Fault::Stale); }
        self.entries.iter().enumerate().find_map(|(i,e)| e.filter(|v|v.handle==key.handle).map(|v|(i,v))).ok_or(Fault::Stale)
    }
    pub(crate) fn allocate(&mut self, caller: Domain, capacity: usize) -> Result<RegionKey,Fault> {
        self.owner(caller)?;
        if capacity==0 { return Err(Fault::Bounds); }
        if capacity>self.logical_limit-self.charged { return Err(Fault::Quota); }
        let i=self.entries.iter().position(Option::is_none).ok_or(Fault::Slots)?;
        let h=self.heap.allocate_handle(capacity,8).map_err(Fault::Heap)?;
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
        let (i,old)=self.entry(caller,key)?;
        if used>old.capacity || capacity<old.capacity { return Err(Fault::Bounds); }
        if capacity==old.capacity { return Ok(key); }
        if capacity>self.logical_limit-self.charged { return Err(Fault::Quota); }
        let old_ref=self.heap.resolve_handle(old.handle).map_err(Fault::Heap)?;
        self.heap.bytes(old_ref,used).map_err(Fault::Heap)?;
        let fresh=self.heap.allocate_handle(capacity,8).map_err(Fault::Heap)?;
        // No heap growth between resolving references and copying. No raw word escapes.
        let copy_result=(||->Result<(),Fault>{
            let fresh_ref=self.heap.resolve_handle(fresh).map_err(Fault::Heap)?;
            self.heap.bytes_mut(fresh_ref,capacity).map_err(Fault::Heap)?;
            let mut scratch=[0u8;256];
            let mut at=0;
            while at<used {
                let count=(used-at).min(scratch.len());
                let end=at+count;
                scratch[..count].copy_from_slice(&self.heap.bytes(old_ref,end).map_err(Fault::Heap)?[at..end]);
                self.heap.bytes_mut(fresh_ref,end).map_err(Fault::Heap)?[at..end].copy_from_slice(&scratch[..count]);
                if fail { return Err(Fault::Injected); }
                at=end;
            }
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

impl SlabOwnedBytes {
    /// Synchronous relocation of a complete byte region between two live,
    /// exclusively borrowed heaps in the same tenant epoch. The trusted
    /// caller holds lifecycle admission for both endpoints through return.
    /// Numeric domains alone cannot grant that authority. No object graphs,
    /// cross-VM pointers, queue admission or outstanding native views.
    pub(crate) fn move_bytes_to(
        &mut self,
        caller: Domain,
        key: RegionKey,
        destination: Domain,
        receiver: &mut Self,
    ) -> Result<RegionKey, Fault> {
        self.move_bytes_inner(caller, key, destination, receiver, false)
    }

    fn move_bytes_inner(
        &mut self,
        caller: Domain,
        key: RegionKey,
        destination: Domain,
        receiver: &mut Self,
        fail_before_commit: bool,
    ) -> Result<RegionKey, Fault> {
        let (_, entry) = self.entry(caller, key)?;
        receiver.owner(destination)?;
        if caller.tenant != destination.tenant
            || caller.epoch != destination.epoch
            || caller.actor == destination.actor
        {
            return Err(Fault::Owner);
        }
        // Keep source charged and accessible until destination storage has
        // been reserved and initialized. No handle is published early.
        let source = self.view(caller, key, entry.capacity)?;
        let next = receiver.allocate(destination, entry.capacity)?;
        let result = (|| {
            let target = receiver.heap.resolve_handle(next.handle).map_err(Fault::Heap)?;
            receiver.heap.bytes_mut(target, entry.capacity)
                .map_err(Fault::Heap)?
                .copy_from_slice(source);
            if fail_before_commit {
                return Err(Fault::Injected);
            }
            Ok(())
        })();
        // Retiring the old generation commits the handoff. After this
        // succeeds the only remaining operation is returning the new key.
        if let Err(error) = result.and_then(|()| self.retire(caller, key)) {
            receiver.retire(destination, next)?;
            return Err(error);
        }
        Ok(next)
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::*;

    const FROM: Domain = Domain { tenant: 1, actor: 10, incarnation: 2, epoch: 3 };
    const TO: Domain = Domain { actor: 11, ..FROM };

    fn heap(domain: Domain, limit: usize) -> SlabOwnedBytes {
        let mut config = Config::new(65536, 65536);
        config.handle_capacity = 8;
        config.commit_granule = 4096;
        SlabOwnedBytes::new(domain, config, limit).unwrap()
    }

    #[test]
    fn bytes_survive_sender_heap_teardown_and_retire_once() {
        let mut sender = heap(FROM, 1024);
        let mut receiver = heap(TO, 1024);
        let old = sender.allocate(FROM, 513).unwrap();
        for i in 0..513 {
            sender.write(FROM, old, i, (i % 251) as u8).unwrap();
        }
        let new = sender.move_bytes_to(FROM, old, TO, &mut receiver).unwrap();
        assert_eq!(sender.charged, 0);
        assert_eq!(sender.stats().live_block_bytes, 0);
        assert_eq!(sender.view(FROM, old, 1), Err(Fault::Stale));
        assert_eq!(sender.retire(FROM, old), Err(Fault::Stale));
        assert_eq!(receiver.view(TO, old, 1), Err(Fault::Stale));
        sender.heap.retire();
        drop(sender);
        assert_eq!(receiver.charged, 513);
        for (i, byte) in receiver.view(TO, new, 513).unwrap().iter().enumerate() {
            assert_eq!(*byte, (i % 251) as u8);
        }
        receiver.retire(TO, new).unwrap();
        assert_eq!(receiver.retire(TO, new), Err(Fault::Stale));
        assert_eq!(receiver.charged, 0);
        assert_eq!(receiver.stats().live_block_bytes, 0);
    }

    #[test]
    fn quota_and_precommit_failure_preserve_sender_and_unrelated_bytes() {
        let mut sender = heap(FROM, 64);
        let mut receiver = heap(TO, 16);
        let old = sender.allocate(FROM, 16).unwrap();
        sender.write(FROM, old, 15, 42).unwrap();
        let other = receiver.allocate(TO, 1).unwrap();
        receiver.write(TO, other, 0, 7).unwrap();
        assert_eq!(sender.move_bytes_to(FROM, old, TO, &mut receiver), Err(Fault::Quota));
        assert_eq!(receiver.view(TO, other, 1).unwrap(), &[7]);
        receiver.retire(TO, other).unwrap();
        assert_eq!(sender.move_bytes_inner(FROM, old, TO, &mut receiver, true), Err(Fault::Injected));
        assert_eq!(receiver.charged, 0);
        assert_eq!(receiver.stats().live_block_bytes, 0);
        assert_eq!(sender.charged, 16);
        assert_eq!(sender.view(FROM, old, 16).unwrap()[15], 42);
        let new = sender.move_bytes_to(FROM, old, TO, &mut receiver).unwrap();
        assert_eq!(receiver.view(TO, new, 16).unwrap()[15], 42);
        receiver.retire(TO, new).unwrap();
    }

    #[test]
    fn unauthorized_or_restarted_destination_never_receives_bytes() {
        let mut sender = heap(FROM, 16);
        let old = sender.allocate(FROM, 16).unwrap();
        for destination in [
            Domain { tenant: 2, ..TO },
            Domain { epoch: 4, ..TO },
            Domain { incarnation: 3, ..FROM },
            FROM,
        ] {
            let mut receiver = heap(destination, 16);
            assert_eq!(sender.move_bytes_to(FROM, old, destination, &mut receiver), Err(Fault::Owner));
            assert_eq!(receiver.charged, 0);
        }
        let mut restarted = heap(Domain { incarnation: 3, ..TO }, 16);
        assert_eq!(sender.move_bytes_to(FROM, old, TO, &mut restarted), Err(Fault::Owner));
        assert_eq!(restarted.charged, 0);
        assert_eq!(sender.view(FROM, old, 16).unwrap(), &[0; 16]);
        sender.retire(FROM, old).unwrap();
    }
}
