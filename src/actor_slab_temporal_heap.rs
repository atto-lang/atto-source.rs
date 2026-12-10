//! Trusted host-only temporal adapter. No raw pointer/borrow escapes, all accesses
//! re-resolve under one mutex because slab growth may relocate backing storage.
use crate::actor_slab_heap::{ActorSlabHeap, Config, ScopedHandle32, SlabError};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Slab(SlabError), Closed, Authority, Draining, Conflict, Bounds, LoanCap, Poisoned }
impl From<SlabError> for Error { fn from(e:SlabError)->Self { Self::Slab(e) } }
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode { Read, Write }
struct Slot { handle: ScopedHandle32, extent:usize, readers:usize, writer:bool, draining:bool }
/// Shared payload ceilings, configured once by trusted host code.
/// One lock covers both process and supervisor charges; no caller-supplied
/// release receipt or mutable cap is exposed.
#[derive(Clone)]
pub struct PayloadBudgetRoot { inner:Arc<Mutex<SharedPayload>> }
#[derive(Clone)]
pub struct PayloadBudgetScope { root:PayloadBudgetRoot, group:usize }
struct SharedPayload { cap:usize, used:usize, groups:Vec<(usize,usize)> }
impl PayloadBudgetRoot {
    pub fn new(process_cap:usize,supervisor_caps:&[usize])->Result<Self,Error>{
        if supervisor_caps.is_empty(){return Err(Error::Slab(SlabError::InvalidConfig))}
        let mut groups=Vec::new();
        groups.try_reserve_exact(supervisor_caps.len()).map_err(|_|Error::Slab(SlabError::OutOfMemory))?;
        groups.extend(supervisor_caps.iter().map(|&cap|(cap,0)));
        Ok(Self{inner:Arc::new(Mutex::new(SharedPayload{cap:process_cap,used:0,groups}))})
    }
    pub fn scope(&self,group:usize)->Result<PayloadBudgetScope,Error>{
        let s=self.inner.lock().map_err(|_|Error::Poisoned)?;
        if group>=s.groups.len(){return Err(Error::Authority)}
        Ok(PayloadBudgetScope{root:self.clone(),group})
    }
    /// Conservative shared charge including in-flight reservations.
    pub fn used(&self)->Result<usize,Error>{Ok(self.inner.lock().map_err(|_|Error::Poisoned)?.used)}
}
impl PayloadBudgetScope {
    pub fn used(&self)->Result<usize,Error>{Ok(self.root.inner.lock().map_err(|_|Error::Poisoned)?.groups[self.group].1)}
    fn lock(&self)->Result<MutexGuard<'_,SharedPayload>,Error>{self.root.inner.lock().map_err(|_|Error::Poisoned)}
    // Commit a conservative charge before the local slab operation. No root
    // lock escapes this method. A pending charge is part of root.used().
    fn reserve(&self,n:usize)->Result<(),Error>{
        let mut b=self.lock()?;
        let next=b.next(self.group,n,false)?;
        b.commit(self.group,next);
        Ok(())
    }
    // Only call after known allocation failure or successful physical release.
    fn refund(&self,n:usize)->Result<(),Error>{
        let mut b=self.lock()?;
        let next=b.next(self.group,n,true)?;
        b.commit(self.group,next);
        Ok(())
    }
}
impl SharedPayload {
    fn next(&self,group:usize,n:usize,release:bool)->Result<(usize,usize),Error>{
        let (cap,used)=self.groups[group];
        if release {
            Ok((self.used.checked_sub(n).ok_or(Error::Poisoned)?,used.checked_sub(n).ok_or(Error::Poisoned)?))
        }else{
            let p=self.used.checked_add(n).ok_or(Error::Slab(SlabError::BudgetExceeded))?;
            let g=used.checked_add(n).ok_or(Error::Slab(SlabError::BudgetExceeded))?;
            if p>self.cap||g>cap{return Err(Error::Slab(SlabError::BudgetExceeded))}
            Ok((p,g))
        }
    }
    fn commit(&mut self,group:usize,next:(usize,usize)){self.used=next.0;self.groups[group].1=next.1;}
}
struct State { slab:ActorSlabHeap, slots:Vec<Option<Slot>>, open:bool, active:usize, cap:usize, payload_cap:Option<usize>, charged_payload:usize, shared:Option<PayloadBudgetScope> }
impl State {
    // Precompute the charge under the heap mutex; publish only with a slot.
    fn next_payload_charge(&self, bytes:usize)->Result<usize,Error>{
        let next=self.charged_payload.checked_add(bytes).ok_or(Error::Slab(SlabError::BudgetExceeded))?;
        if self.payload_cap.is_some_and(|cap|next>cap){return Err(Error::Slab(SlabError::BudgetExceeded))}
        Ok(next)
    }
    fn reserve_shared(&self,n:usize)->Result<(),Error>{
        if let Some(g)=&self.shared{g.reserve(n)?;} Ok(())
    }
    fn refund_failed_allocation(&mut self,n:usize)->Result<(),Error>{
        if let Some(g)=&self.shared {
            if g.refund(n).is_err(){
                // Shared state may be poisoned; retain conservative charge and
                // close this heap, never retry a possibly completed refund.
                self.open=false;
                return Err(Error::Poisoned)
            }
        }
        Ok(())
    }
    fn index(&self,h:&ScopedHandle32)->Result<usize,Error>{
        self.slab.resolve_scoped_handle(h)?;
        let i=((h.word() & ((1u32 << self.slab.handle_slot_bits())-1))-1) as usize;
        let s=self.slots.get(i).and_then(Option::as_ref).ok_or(Error::Authority)?;
        if s.handle.word()!=h.word(){return Err(Error::Authority)}
        Ok(i)
    }
    fn settle(&mut self,i:usize)->Result<(),Error>{
        if let Some(s)=&self.slots[i] {
            if s.draining && s.readers==0 && !s.writer {
                let next=self.charged_payload.checked_sub(s.extent).ok_or(Error::Poisoned)?;
                let scope=self.shared.clone();
                let mut shared=scope.as_ref().map(PayloadBudgetScope::lock).transpose()?;
                let shared_next=match (&scope,&shared){(Some(g),Some(b))=>Some(b.next(g.group,s.extent,true)?),_=>None};
                self.slab.free_scoped_handle(&s.handle)?;
                if let (Some(g),Some(b),Some(n))=(&scope,&mut shared,shared_next){b.commit(g.group,n);}
                self.slots[i]=None;
                self.charged_payload=next;
            }
        }
        if !self.open && self.slots.iter().all(Option::is_none){self.slab.retire()}
        Ok(())
    }
    fn stop(&mut self)->Result<(),Error>{
        self.open=false;
        // Mark every slot before attempting any fallible free.
        for s in self.slots.iter_mut().flatten(){s.draining=true;}
        let mut first_error=None;
        for i in 0..self.slots.len(){
            if let Err(e)=self.settle(i){if first_error.is_none(){first_error=Some(e);}}
        }
        first_error.map_or(Ok(()),Err)
    }
}
/// Logical payload accounting, sampled atomically under the temporal heap lock.
/// Backing capacity is distinct: it can exceed payload bytes after reclamation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryUsage {
    pub open: bool,
    pub live_payload_bytes: usize,
    pub retiring_payload_bytes: usize,
    pub charged_payload_bytes: usize,
    pub slab_backing_capacity_bytes: usize,
    pub active_loans: usize,
}
pub struct TemporalHeap { state:Arc<Mutex<State>> }
pub struct Lease { state:Arc<Mutex<State>>, index:usize, handle:ScopedHandle32, mode:Mode }
fn lock(s:&Mutex<State>)->Result<MutexGuard<'_,State>,Error>{s.lock().map_err(|_|Error::Poisoned)}
impl TemporalHeap {
    pub fn new(config:Config,slot_cap:usize,loan_cap:usize)->Result<Self,Error>{
        Self::new_with_profile(config,slot_cap,loan_cap,None,None,None)
    }
    /// Explicit aggregate slab backing cap; temporal slot storage is separate.
    pub fn new_with_aggregate_peak_budget(config:Config,slot_cap:usize,loan_cap:usize,cap:usize)->Result<Self,Error>{
        Self::new_with_profile(config,slot_cap,loan_cap,Some(cap),None,None)
    }
    /// Optional logical payload ceiling, independent of the slab backing ceiling.
    /// All admissions are serialized with allocation and publication under the heap lock.
    pub fn new_with_payload_budget(config:Config,slot_cap:usize,loan_cap:usize,payload_cap:usize,backing_cap:Option<usize>)->Result<Self,Error>{
        Self::new_with_profile(config,slot_cap,loan_cap,backing_cap,Some(payload_cap),None)
    }
    /// Opt-in actor, supervisor and process logical payload admission.
    /// Lock order is heap then shared root; shared root methods never acquire a heap.
    pub fn new_with_hierarchical_budget(config:Config,slot_cap:usize,loan_cap:usize,payload_cap:usize,backing_cap:Option<usize>,scope:PayloadBudgetScope)->Result<Self,Error>{
        Self::new_with_profile(config,slot_cap,loan_cap,backing_cap,Some(payload_cap),Some(scope))
    }
    fn new_with_profile(config:Config,slot_cap:usize,loan_cap:usize,peak:Option<usize>,payload_cap:Option<usize>,shared:Option<PayloadBudgetScope>)->Result<Self,Error>{
        if config.handle_capacity==0 || config.handle_capacity as usize>slot_cap || loan_cap==0 {
            return Err(Error::Slab(SlabError::InvalidConfig));
        }
        let mut slots=Vec::new();
        slots.try_reserve_exact(config.handle_capacity as usize).map_err(|_|Error::Slab(SlabError::OutOfMemory))?;
        slots.resize_with(config.handle_capacity as usize,||None);
        let slab=match peak {Some(cap)=>ActorSlabHeap::new_with_aggregate_peak_budget(config,cap)?,None=>ActorSlabHeap::new(config)?};
        Ok(Self{state:Arc::new(Mutex::new(State{slab,slots,open:true,active:0,cap:loan_cap,payload_cap,charged_payload:0,shared}))})
    }
    pub fn allocate(&self,bytes:usize)->Result<ScopedHandle32,Error>{
        let mut s=lock(&self.state)?;
        if !s.open{return Err(Error::Closed)}
        let next=s.next_payload_charge(bytes)?;
        s.reserve_shared(bytes)?;
        // Heap lock remains held; unrelated heaps can now allocate concurrently.
        let h=match s.slab.allocate_scoped_handle(bytes,8){
            Ok(h)=>h,
            Err(e)=>{s.refund_failed_allocation(bytes)?;return Err(e.into())}
        };
        let i=((h.word() & ((1u32 << s.slab.handle_slot_bits())-1))-1) as usize;
        assert!(s.slots[i].is_none(),"allocator returned occupied slot");
        s.slots[i]=Some(Slot{handle:h.clone(),extent:bytes,readers:0,writer:false,draining:false});
        s.charged_payload=next;
        Ok(h)
    }

    /// Trusted host byte-storage promotion, not a guest move or typed destructor.
    /// The source Option is consumed only after an unpublished slab copy exists.
    /// Caller owns the source exclusively; bytes must not contain borrowed references.
    pub fn promote_bytes<const N:usize>(&self,source:&mut Option<[u8;N]>)->Result<ScopedHandle32,Error>{
        self.promote_bytes_impl::<N,false>(source)
    }
    // The true specialization is invoked only by the in-module fault test.
    fn promote_bytes_impl<const N:usize,const INJECT_POST_COPY:bool>(&self,source:&mut Option<[u8;N]>)->Result<ScopedHandle32,Error>{
        let input=source.as_ref().ok_or(Error::Authority)?;
        let mut s=lock(&self.state)?;
        if !s.open{return Err(Error::Closed)}
        let next=s.next_payload_charge(N)?;
        s.reserve_shared(N)?;
        // Heap lock remains held; unrelated heaps can now allocate concurrently.
        let h=match s.slab.allocate_scoped_handle(N,8){
            Ok(h)=>h,
            Err(e)=>{s.refund_failed_allocation(N)?;return Err(e.into())}
        };
        let i=((h.word() & ((1u32 << s.slab.handle_slot_bits())-1))-1) as usize;
        assert!(s.slots[i].is_none(),"allocator returned occupied slot");
        let copied=s.slab.resolve_scoped_handle(&h).and_then(|r|s.slab.bytes_mut(r,N)).map(|dst|dst.copy_from_slice(input));
        let copied=copied.and(if INJECT_POST_COPY{Err(SlabError::InvalidRef)}else{Ok(())});
        if let Err(e)=copied {
            // An unexpected allocator contradiction must never publish a handle.
            // Preserve source; close admission if rollback itself fails.
            if s.slab.free_scoped_handle(&h).is_err(){
                // Keep the unpublished allocation represented for diagnostic accounting
                // and retirement retry; never reopen admission on this heap.
                s.slots[i]=Some(Slot{handle:h.clone(),extent:N,readers:0,writer:false,draining:true});
                // The shared reservation already covers this retained slot.
                s.charged_payload=next;
                let _=s.stop();return Err(Error::Poisoned)
            }
            s.refund_failed_allocation(N)?;
            return Err(e.into())
        }
        s.slots[i]=Some(Slot{handle:h.clone(),extent:N,readers:0,writer:false,draining:false});
        s.charged_payload=next;
        *source=None;
        Ok(h)
    }
    /// Host adapter validation without acquiring a loan or exposing storage.
    /// Caller must separately serialize any subsequent operation.
    pub(crate) fn validate_live_extent(&self,h:&ScopedHandle32,extent:usize)->Result<(),Error>{
        let s=lock(&self.state)?;
        if !s.open{return Err(Error::Closed)}
        let i=s.index(h)?;
        let slot=s.slots[i].as_ref().ok_or(Error::Authority)?;
        if slot.draining{return Err(Error::Draining)}
        if slot.extent!=extent{return Err(Error::Authority)}
        Ok(())
    }
    pub fn acquire(&self,h:&ScopedHandle32,mode:Mode)->Result<Lease,Error>{
        let mut s=lock(&self.state)?;
        if !s.open{return Err(Error::Closed)}
        let i=s.index(h)?;
        if s.active>=s.cap{return Err(Error::LoanCap)}
        let slot=s.slots[i].as_mut().ok_or(Error::Authority)?;
        if slot.draining{return Err(Error::Draining)}
        if slot.writer || (mode==Mode::Write && slot.readers!=0){return Err(Error::Conflict)}
        if mode==Mode::Write{slot.writer=true}else{slot.readers+=1}
        s.active+=1;
        Ok(Lease{state:self.state.clone(),index:i,handle:h.clone(),mode})
    }
    /// Host-only lexical scope. The body cannot move or forget the owned lease.
    /// Unwinding drops the lease; aborting panics/process termination do not run Drop.
    pub fn with_loan<R>(&self,h:&ScopedHandle32,mode:Mode,body:impl for<'a> FnOnce(LoanView<'a>)->R)->Result<R,Error>{
        let mut lease=self.acquire(h,mode)?;
        Ok(body(LoanView{lease:&mut lease}))
    }
    /// Exclusive lexical host access. Requires unique ownership of the entire
    /// temporal state (not just an unborrowed slot). No mutex lock, Arc clone,
    /// dynamic loan admission or per-byte handle resolution inside the body.
    /// Arc::get_mut may perform atomic reference-count checks at admission.
    /// The higher-ranked view cannot escape as a safe reference or owned lease.
    /// The callback can change bytes before unwinding, but no loan is published.
    pub fn with_exclusive_loan<R>(&mut self,h:&ScopedHandle32,mode:Mode,body:impl for<'a> FnOnce(ExclusiveLoanView<'a>)->R)->Result<R,Error>{
        let mutex=Arc::get_mut(&mut self.state).ok_or(Error::Conflict)?;
        let s=mutex.get_mut().map_err(|_|Error::Poisoned)?;
        if !s.open{return Err(Error::Closed)}
        if s.active!=0{return Err(Error::Conflict)}
        let i=s.index(h)?;
        let slot=s.slots[i].as_ref().ok_or(Error::Authority)?;
        if slot.draining{return Err(Error::Draining)}
        if slot.writer||slot.readers!=0{return Err(Error::Conflict)}
        let extent=slot.extent;
        let r=s.slab.resolve_scoped_handle(h)?;
        let bytes=s.slab.bytes_mut(r,extent)?;
        Ok(body(ExclusiveLoanView{bytes,mode}))
    }
    pub fn destroy(&self,h:&ScopedHandle32)->Result<(),Error>{
        let mut s=lock(&self.state)?;
        if !s.open{return Err(Error::Closed)}
        let i=s.index(h)?;
        let slot=s.slots[i].as_mut().ok_or(Error::Authority)?;
        if slot.draining{return Err(Error::Draining)}
        slot.draining=true;
        s.settle(i)
    }
    pub fn stop(&self)->Result<(),Error>{lock(&self.state)?.stop()}
    pub fn slab_backing_capacity_bytes(&self)->Result<usize,Error>{
        lock(&self.state)?.slab.aggregate_backing_capacity_bytes().ok_or(Error::Slab(SlabError::BudgetExceeded))
    }
    /// Includes draining slots until their last loan settles and slab free succeeds.
    /// This is not RSS, allocator overhead, or a new admission budget.
    pub fn memory_usage(&self)->Result<MemoryUsage,Error>{
        let s=lock(&self.state)?;
        let (mut live,mut retiring)=(0usize,0usize);
        for slot in s.slots.iter().flatten(){
            let counter=if slot.draining{&mut retiring}else{&mut live};
            *counter=counter.checked_add(slot.extent).ok_or(Error::Slab(SlabError::BudgetExceeded))?;
        }
        let charged=live.checked_add(retiring).ok_or(Error::Slab(SlabError::BudgetExceeded))?;
        if charged!=s.charged_payload{return Err(Error::Poisoned)}
        let backing=s.slab.aggregate_backing_capacity_bytes().ok_or(Error::Slab(SlabError::BudgetExceeded))?;
        Ok(MemoryUsage{open:s.open,live_payload_bytes:live,retiring_payload_bytes:retiring,
            charged_payload_bytes:charged,slab_backing_capacity_bytes:backing,active_loans:s.active})
    }
    pub fn counts(&self)->Result<(bool,usize,usize),Error>{let s=lock(&self.state)?;Ok((s.open,s.slab.stats().live_objects,s.active))}
}
impl Drop for TemporalHeap { fn drop(&mut self){let _=self.stop();} }
impl Lease {
    pub fn read(&self,offset:usize)->Result<u8,Error>{
        let s=lock(&self.state)?;
        let slot=s.slots[self.index].as_ref().ok_or(Error::Authority)?;
        if offset>=slot.extent{return Err(Error::Bounds)}
        let r=s.slab.resolve_scoped_handle(&self.handle)?;
        Ok(s.slab.bytes(r,slot.extent)?[offset])
    }
    pub fn write(&mut self,offset:usize,value:u8)->Result<(),Error>{
        if self.mode!=Mode::Write{return Err(Error::Authority)}
        let mut s=lock(&self.state)?;
        let extent=s.slots[self.index].as_ref().ok_or(Error::Authority)?.extent;
        if offset>=extent{return Err(Error::Bounds)}
        let r=s.slab.resolve_scoped_handle(&self.handle)?;
        s.slab.bytes_mut(r,extent)?[offset]=value;Ok(())
    }
}
/// Exclusive byte view: no address or owned loan is exposed.
pub struct ExclusiveLoanView<'a>{bytes:&'a mut [u8],mode:Mode}
impl ExclusiveLoanView<'_>{
    pub fn read(&self,offset:usize)->Result<u8,Error>{
        self.bytes.get(offset).copied().ok_or(Error::Bounds)
    }
    pub fn write(&mut self,offset:usize,value:u8)->Result<(),Error>{
        if self.mode!=Mode::Write{return Err(Error::Authority)}
        *self.bytes.get_mut(offset).ok_or(Error::Bounds)?=value;Ok(())
    }
    /// A denied range leaves the caller's output unchanged.
    pub fn read_bytes(&self,offset:usize,out:&mut [u8])->Result<(),Error>{
        let end=offset.checked_add(out.len()).ok_or(Error::Bounds)?;
        let src=self.bytes.get(offset..end).ok_or(Error::Bounds)?;
        out.copy_from_slice(src);Ok(())
    }
    /// Validate authority and the entire range before modifying any byte.
    pub fn write_bytes(&mut self,offset:usize,input:&[u8])->Result<(),Error>{
        if self.mode!=Mode::Write{return Err(Error::Authority)}
        let end=offset.checked_add(input.len()).ok_or(Error::Bounds)?;
        let dst=self.bytes.get_mut(offset..end).ok_or(Error::Bounds)?;
        dst.copy_from_slice(input);Ok(())
    }
}
/// Restricted lexical view, deliberately not an owned Lease or raw pointer.
pub struct LoanView<'a>{lease:&'a mut Lease}
impl LoanView<'_>{
    pub fn read(&self,offset:usize)->Result<u8,Error>{self.lease.read(offset)}
    pub fn write(&mut self,offset:usize,value:u8)->Result<(),Error>{self.lease.write(offset,value)}
}
impl Drop for Lease {
    fn drop(&mut self){
        if let Ok(mut s)=lock(&self.state){
            let slot=s.slots[self.index].as_mut().expect("pinned slot");
            if self.mode==Mode::Write{slot.writer=false}else{slot.readers-=1}
            s.active-=1;
            if s.settle(self.index).is_err(){s.open=false;}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    fn heap()->TemporalHeap {
        let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=2;c.handle_generation_bits=2;
        TemporalHeap::new(c,2,2).unwrap()
    }
    #[test] fn authority_and_relocation(){
        let a=heap();let b=heap();let x=a.allocate(1).unwrap();let y=b.allocate(1).unwrap();
        assert_eq!(x.word(),y.word());assert!(a.acquire(&y,Mode::Read).is_err());
        let mut w=a.acquire(&x,Mode::Write).unwrap();w.write(0,42).unwrap();
        assert_eq!(w.write(1,1),Err(Error::Bounds));assert!(a.acquire(&x,Mode::Read).is_err());
        let z=a.allocate(8192).unwrap();assert_eq!(w.read(0).unwrap(),42);drop(w);
        let r=a.acquire(&x,Mode::Read).unwrap();a.destroy(&x).unwrap();
        assert!(a.acquire(&x,Mode::Read).is_err());assert_eq!(r.read(0).unwrap(),42);
        drop(r);a.destroy(&z).unwrap();let n=a.allocate(1).unwrap();assert!(a.acquire(&x,Mode::Read).is_err());
        let r=a.acquire(&n,Mode::Read).unwrap();assert_eq!(r.read(0).unwrap(),0);
        drop(a);assert_eq!(r.read(0).unwrap(),0);
    }
    #[test] fn exclusive_lexical_admission_and_unwind(){
        use std::panic::{catch_unwind,AssertUnwindSafe};
        for i in 0..128u8{
            let mut h=heap();let a=h.allocate(3).unwrap();let b=h.allocate(1).unwrap();
            let foreign=heap();let f=foreign.allocate(3).unwrap();
            assert!(h.with_exclusive_loan(&f,Mode::Read,|_|panic!("foreign admitted")).is_err());
            let before=h.memory_usage().unwrap();
            assert_eq!(h.with_exclusive_loan(&a,Mode::Write,|mut v|{
                v.write(2,i).unwrap();
                assert_eq!(v.write(3,1),Err(Error::Bounds));
                assert_eq!(v.read(usize::MAX),Err(Error::Bounds));v.read(2)
            }).unwrap(),Ok(i));
            assert_eq!(h.with_exclusive_loan(&a,Mode::Read,|mut v|{
                assert_eq!(v.write(0,1),Err(Error::Authority));v.read(2)
            }).unwrap(),Ok(i));
            assert_eq!(h.memory_usage().unwrap(),before);
            let hold=h.acquire(&b,Mode::Read).unwrap();
            assert_eq!(h.with_exclusive_loan(&a,Mode::Write,|_|()),Err(Error::Conflict));
            drop(hold);
            let panic=catch_unwind(AssertUnwindSafe(||{
                h.with_exclusive_loan(&a,Mode::Write,|mut v|{
                    v.write(0,73).unwrap();std::panic::panic_any(i)
                }).unwrap();
            }));
            assert_eq!(*panic.unwrap_err().downcast::<u8>().unwrap(),i);
            assert_eq!(h.counts().unwrap(),(true,2,0));
            assert_eq!(h.with_loan(&a,Mode::Read,|v|v.read(0)).unwrap(),Ok(73));
            h.destroy(&a).unwrap();
            let fresh=h.allocate(3).unwrap();
            assert!(h.with_exclusive_loan(&a,Mode::Read,|_|panic!("stale admitted")).is_err());
            assert_eq!(h.with_exclusive_loan(&fresh,Mode::Read,|v|v.read(0)).unwrap(),Ok(0));
            h.stop().unwrap();
            assert_eq!(h.with_exclusive_loan(&fresh,Mode::Read,|_|()),Err(Error::Closed));
            assert_eq!(h.counts().unwrap(),(false,0,0));
        }
        println!("EXCLUSIVE_LEXICAL_PASS cases=128");
    }
    #[test] fn exclusive_lexical_bulk_ranges(){
        let mut cases=0usize;
        for extent in 1usize..=8{
            let mut h=heap();let a=h.allocate(extent).unwrap();
            let before=h.memory_usage().unwrap();
            h.with_exclusive_loan(&a,Mode::Write,|mut v|{
                for offset in (0..=extent+1).chain([usize::MAX]){
                    for count in 0usize..=extent+1{
                        let initial=[0x55u8;8];
                        v.write_bytes(0,&initial[..extent]).unwrap();
                        let input=[0xabu8;9];let mut out=[0xceu8;9];
                        let allowed=(offset as u128)+(count as u128)<=extent as u128;
                        let expected=if allowed{Ok(())}else{Err(Error::Bounds)};
                        assert_eq!(v.write_bytes(offset,&input[..count]),expected);
                        assert_eq!(v.read_bytes(offset,&mut out[..count]),expected);
                        if allowed{assert!(out[..count].iter().all(|&x|x==0xab));}
                        else{assert!(out.iter().all(|&x|x==0xce));}
                        assert!(out[count..].iter().all(|&x|x==0xce));
                        let mut actual=[0u8;8];v.read_bytes(0,&mut actual[..extent]).unwrap();
                        for (index,&value) in actual[..extent].iter().enumerate(){
                            let changed=allowed&&index>=offset&&index-offset<count;
                            assert_eq!(value,if changed{0xab}else{0x55});
                        }
                        cases+=1;
                    }
                }
            }).unwrap();
            h.with_exclusive_loan(&a,Mode::Read,|mut v|{
                assert_eq!(v.write_bytes(0,&[1]),Err(Error::Authority));
                assert_eq!(v.write_bytes(extent,&[]),Err(Error::Authority));
                assert_eq!(v.write_bytes(usize::MAX,&[1]),Err(Error::Authority));
                assert_eq!(v.read_bytes(extent,&mut []),Ok(()));
            }).unwrap();
            assert_eq!(h.memory_usage().unwrap(),before);
            h.stop().unwrap();assert_eq!(h.counts().unwrap(),(false,0,0));
        }
        assert_eq!(cases,432);
        println!("EXCLUSIVE_LEXICAL_BULK_PASS cases={cases}");
    }
    #[test] fn lexical_cleanup_normal_and_unwind(){
        use std::panic::{catch_unwind,AssertUnwindSafe};
        for i in 0..128u8{
            let h=heap();let a=h.allocate(4).unwrap();let b=h.allocate(4).unwrap();
            assert_eq!(h.with_loan(&a,Mode::Write,|mut v|{v.write(0,i).unwrap();7}).unwrap(),7);
            assert_eq!(h.counts().unwrap(),(true,2,0));
            assert_eq!(h.with_loan(&a,Mode::Read,|v|v.read(0)).unwrap(),Ok(i));
            let result=catch_unwind(AssertUnwindSafe(||{
                h.with_loan(&a,Mode::Write,|v|{
                    assert!(h.with_loan(&a,Mode::Read,|_|panic!("conflict admitted")).is_err());
                    assert_eq!(h.counts().unwrap(),(true,2,1));
                    h.with_loan(&b,Mode::Read,|w|{
                        h.stop().unwrap();
                        assert_eq!(h.counts().unwrap(),(false,2,2));
                        assert_eq!(v.read(0).unwrap(),i);assert_eq!(w.read(0).unwrap(),0);
                        std::panic::panic_any(i);
                    }).unwrap();
                }).unwrap();
            }));
            assert_eq!(result.unwrap_err().downcast::<u8>().map(|x|*x).unwrap(),i);
            assert_eq!(h.counts().unwrap(),(false,0,0));
        }
        println!("TEMPORAL_LEXICAL_CLEANUP_PASS nested_stop_unwind=128");
    }
    #[test] fn aggregate_peak_retains_pinned_owner_until_last_release(){
        // The exact metadata size is target-dependent. Probe an unconstrained
        // run for a deterministic final capacity, then give it just enough
        // room for initial allocation and a first small root.
        let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=4;
        let probe=TemporalHeap::new_with_aggregate_peak_budget(c,4,4,65536).unwrap();
        let initial=probe.slab_backing_capacity_bytes().unwrap();
        let _root=probe.allocate(16).unwrap();
        let current=probe.slab_backing_capacity_bytes().unwrap();
        probe.stop().unwrap();
        let h=TemporalHeap::new_with_aggregate_peak_budget(c,4,4,initial+current).unwrap();
        let x=h.allocate(16).unwrap();
        let mut w=h.acquire(&x,Mode::Write).unwrap();w.write(0,77).unwrap();drop(w);
        let first=h.acquire(&x,Mode::Read).unwrap();
        let second=h.acquire(&x,Mode::Read).unwrap();
        for _ in 0..16 {
            assert!(matches!(h.allocate(8192),Err(Error::Slab(SlabError::BudgetExceeded))));
            assert_eq!(h.slab_backing_capacity_bytes().unwrap(),current);
            assert_eq!(h.counts().unwrap(),(true,1,2));
            assert_eq!(first.read(0).unwrap(),77);
        }
        h.stop().unwrap();
        assert!(matches!(h.allocate(1),Err(Error::Closed)));
        assert_eq!(h.slab_backing_capacity_bytes().unwrap(),current);
        drop(first);
        assert_eq!(h.slab_backing_capacity_bytes().unwrap(),current);
        assert_eq!(second.read(0).unwrap(),77);
        drop(second);
        assert_eq!(h.slab_backing_capacity_bytes().unwrap(),0);
        assert_eq!(h.counts().unwrap(),(false,0,0));
    }
    #[test] fn nested_loan_admission_and_retirement_matrix(){
        use std::panic::{catch_unwind,AssertUnwindSafe};
        let(mut cases,mut denied,mut unwound)=(0,0,0);
        for cap in 1..=3 { for same in [false,true] {
            for outer in [Mode::Read,Mode::Write] { for inner in [Mode::Read,Mode::Write] {
                for action in 0..3 { for unwind in [false,true] {
                    let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=2;c.handle_generation_bits=2;
                    let h=TemporalHeap::new(c,2,cap).unwrap();
                    let a=h.allocate(4).unwrap();let b=h.allocate(4).unwrap();
                    let target=if same{&a}else{&b};
                    let admit=cap>=2&&(!same||(outer==Mode::Read&&inner==Mode::Read));
                    let outcome=catch_unwind(AssertUnwindSafe(||{
                        h.with_loan(&a,outer,|mut x|{
                            if outer==Mode::Write{x.write(0,19).unwrap();}
                            let nested=h.with_loan(target,inner,|mut y|{
                                assert!(admit);
                                if inner==Mode::Write{y.write(0,23).unwrap();}
                                match action {1=>h.destroy(target).unwrap(),2=>h.stop().unwrap(),_=>{}}
                                // STOP immediately reclaims the unpinned other
                                // object when both active leases name a. Both
                                // lease identities must still remain live.
                                let pinned_objects=if action==2&&same{1}else{2};
                                assert_eq!(h.counts().unwrap(),(action!=2,pinned_objects,2));
                                assert_eq!(x.read(0).unwrap(),if outer==Mode::Write{19}else{0});
                                assert_eq!(y.read(0).unwrap(),if inner==Mode::Write{23}else{0});
                                if unwind{std::panic::panic_any(123u32);}
                                42
                            });
                            if !admit{
                                assert_eq!(nested,Err(if cap==1{Error::LoanCap}else{Error::Conflict}));
                                assert_eq!(h.counts().unwrap(),(true,2,1));0
                            }else{nested.unwrap()}
                        }).unwrap()
                    }));
                    if !admit{assert_eq!(outcome.unwrap(),0);denied+=1;}
                    else if unwind{assert_eq!(*outcome.unwrap_err().downcast::<u32>().unwrap(),123);unwound+=1;}
                    else{assert_eq!(outcome.unwrap(),42);}
                    let live=if admit&&action==2{0}else if admit&&action==1{1}else{2};
                    assert_eq!(h.counts().unwrap(),(!(admit&&action==2),live,0));
                    if admit&&action!=0{assert!(h.acquire(target,Mode::Read).is_err());}
                    if !(admit&&(action==2||(action==1&&same))){
                        assert_eq!(h.with_loan(&a,Mode::Read,|x|x.read(0)).unwrap().unwrap(),if outer==Mode::Write{19}else{0});
                    }
                    h.stop().unwrap();assert_eq!(h.counts().unwrap(),(false,0,0));cases+=1;
                }}
            }}
        }}
        assert_eq!((cases,denied,unwound),(144,84,30));
        println!("TEMPORAL_NATIVE_MATRIX_PASS cases=144 denied=84 unwind=30");
    }

    #[test] fn promote_bytes_transaction(){
        let mut cases=0;
        for v in 0..64u8 {
            let h=heap();
            let mut input=Some([v;16]);
            let a=h.promote_bytes(&mut input).unwrap();
            assert!(input.is_none());
            assert!(matches!(h.promote_bytes(&mut input),Err(Error::Authority)));
            let peer=h.allocate(16).unwrap();
            let mut denied=Some([v^255;16]);
            assert!(matches!(h.promote_bytes(&mut denied),Err(Error::Slab(SlabError::HandleTableFull))));
            assert_eq!(denied,Some([v^255;16]));
            assert_eq!(h.counts().unwrap(),(true,2,0));
            let r=h.acquire(&a,Mode::Read).unwrap();
            for i in 0..16{assert_eq!(r.read(i).unwrap(),v);}
            h.destroy(&peer).unwrap();
            let b=h.promote_bytes(&mut denied).unwrap();
            assert!(denied.is_none());
            h.stop().unwrap();
            assert_eq!(h.counts().unwrap(),(false,1,1));
            assert!(h.acquire(&b,Mode::Read).is_err());
            assert_eq!(r.read(15).unwrap(),v);
            let mut closed=Some([v;16]);
            assert!(matches!(h.promote_bytes(&mut closed),Err(Error::Closed)));
            assert_eq!(closed,Some([v;16]));
            drop(r);assert_eq!(h.counts().unwrap(),(false,0,0));cases+=1;
        }
        let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=4;
        let probe=TemporalHeap::new_with_aggregate_peak_budget(c,4,4,65536).unwrap();
        let initial=probe.slab_backing_capacity_bytes().unwrap();
        let _=probe.allocate(16).unwrap();
        let current=probe.slab_backing_capacity_bytes().unwrap();
        probe.stop().unwrap();
        let h=TemporalHeap::new_with_aggregate_peak_budget(c,4,4,initial+current).unwrap();
        let mut input=Some([77u8;16]);let a=h.promote_bytes(&mut input).unwrap();
        let r=h.acquire(&a,Mode::Read).unwrap();
        let mut big=Some([91u8;8192]);
        for _ in 0..16 {
            assert!(matches!(h.promote_bytes(&mut big),Err(Error::Slab(SlabError::BudgetExceeded))));
            assert_eq!(big,Some([91u8;8192]));
            assert_eq!(h.slab_backing_capacity_bytes().unwrap(),current);
            assert_eq!(h.counts().unwrap(),(true,1,1));
            assert_eq!(r.read(0).unwrap(),77);
        }
        let mut empty=Some([]);
        assert!(matches!(h.promote_bytes(&mut empty),Err(Error::Slab(SlabError::InvalidSize))));
        assert_eq!(empty,Some([]));
        h.stop().unwrap();drop(r);assert_eq!(h.counts().unwrap(),(false,0,0));
        assert_eq!(cases,64);
        println!("PROMOTE_BYTES_PASS success_retry=64 full_denials=64 closed_denials=64 budget_denials=16 empty_denial=1");
    }

    #[test] fn promotion_stop_and_competing_sources(){
        use std::sync::Barrier;
        for v in 0..64u8 {
            let h=heap();
            let peer=h.allocate(4).unwrap();
            let mut w=h.acquire(&peer,Mode::Write).unwrap();
            w.write(0,v).unwrap();drop(w);
            let pinned=h.acquire(&peer,Mode::Read).unwrap();
            let start=Barrier::new(3);
            let (a,b)=std::thread::scope(|s|{
                let a=s.spawn(||{let mut src=Some([v;16]);start.wait();let result=h.promote_bytes(&mut src);(result,src)});
                let b=s.spawn(||{let mut src=Some([v^255;16]);start.wait();let result=h.promote_bytes(&mut src);(result,src)});
                start.wait();(a.join().unwrap(),b.join().unwrap())
            });
            let (winner,value)=match (a,b){
                ((Ok(handle),None),(Err(Error::Slab(SlabError::HandleTableFull)),Some(src)))=>{assert_eq!(src,[v^255;16]);(handle,v)},
                ((Err(Error::Slab(SlabError::HandleTableFull)),Some(src)),(Ok(handle),None))=>{assert_eq!(src,[v;16]);(handle,v^255)},
                _=>panic!("not exactly one publication"),
            };
            let r=h.acquire(&winner,Mode::Read).unwrap();
            for i in 0..16{assert_eq!(r.read(i).unwrap(),value);}
            drop(r);h.destroy(&winner).unwrap();
            let start=Barrier::new(3);
            let (result,src)=std::thread::scope(|s|{
                let p=s.spawn(||{let mut src=Some([v;16]);start.wait();let r=h.promote_bytes(&mut src);(r,src)});
                let stop=s.spawn(||{start.wait();h.stop().unwrap()});
                start.wait();let result=p.join().unwrap();stop.join().unwrap();result
            });
            match (result,src){
                (Ok(handle),None)=>assert!(h.acquire(&handle,Mode::Read).is_err()),
                (Err(Error::Closed),Some(src))=>assert_eq!(src,[v;16]),
                _=>panic!("invalid STOP/promotion settlement"),
            }
            assert_eq!(h.counts().unwrap(),(false,1,1));
            assert_eq!(pinned.read(0).unwrap(),v);
            drop(pinned);assert_eq!(h.counts().unwrap(),(false,0,0));
        }
        println!("PROMOTION_RACE_PASS competing=64 stop=64");
    }
    #[test] fn promotion_injected_post_copy_rollback(){
        for v in 0..64u8{
            let h=heap();
            let peer=h.allocate(16).unwrap();
            let mut w=h.acquire(&peer,Mode::Write).unwrap();w.write(0,v).unwrap();drop(w);
            let r=h.acquire(&peer,Mode::Read).unwrap();
            let mut src=Some([v^255;16]);
            assert!(matches!(h.promote_bytes_impl::<16,true>(&mut src),Err(Error::Slab(SlabError::InvalidRef))));
            assert_eq!(src,Some([v^255;16]));
            assert_eq!(h.counts().unwrap(),(true,1,1));assert_eq!(r.read(0).unwrap(),v);
            let dst=h.promote_bytes(&mut src).unwrap();assert!(src.is_none());
            let read=h.acquire(&dst,Mode::Read).unwrap();
            for i in 0..16{assert_eq!(read.read(i).unwrap(),v^255);}
            drop(read);drop(r);h.stop().unwrap();assert_eq!(h.counts().unwrap(),(false,0,0));
        }
        println!("PROMOTION_ROLLBACK_PASS post_copy=64 retry=64");
    }
    #[test] fn memory_usage_tracks_pinned_retirement_and_stale_identity(){
        for n in 1..=64usize {
            let h=heap();
            let a=h.allocate(n).unwrap();
            let b=h.allocate(n+1).unwrap();
            let loan=h.acquire(&a,Mode::Read).unwrap();
            let before=h.memory_usage().unwrap();
            assert_eq!((before.live_payload_bytes,before.retiring_payload_bytes,before.charged_payload_bytes,before.active_loans),(2*n+1,0,2*n+1,1));
            h.destroy(&a).unwrap();
            let draining=h.memory_usage().unwrap();
            assert_eq!((draining.live_payload_bytes,draining.retiring_payload_bytes,draining.charged_payload_bytes),(n+1,n,2*n+1));
            assert!(h.destroy(&a).is_err());
            assert_eq!(h.memory_usage().unwrap(),draining);
            h.stop().unwrap();
            let stopped=h.memory_usage().unwrap();
            assert!(!stopped.open);
            assert_eq!((stopped.live_payload_bytes,stopped.retiring_payload_bytes,stopped.charged_payload_bytes,stopped.active_loans),(0,n,n,1));
            assert!(h.acquire(&b,Mode::Read).is_err());
            assert_eq!(h.memory_usage().unwrap(),stopped);
            drop(loan);
            let end=h.memory_usage().unwrap();
            assert_eq!((end.live_payload_bytes,end.retiring_payload_bytes,end.charged_payload_bytes,end.active_loans),(0,0,0,0));
        }
    }
    #[test] fn payload_budget_retirement_and_rollback(){
        for cap in 1..=64usize {
            let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=4;
            let h=TemporalHeap::new_with_payload_budget(c,4,4,cap,None).unwrap();
            let a=h.allocate(cap).unwrap();
            let r=h.acquire(&a,Mode::Read).unwrap();
            h.destroy(&a).unwrap();
            let before=h.memory_usage().unwrap();
            assert_eq!(before.retiring_payload_bytes,cap);
            assert!(matches!(h.allocate(1),Err(Error::Slab(SlabError::BudgetExceeded))));
            let mut src=Some([42u8;1]);
            assert!(matches!(h.promote_bytes(&mut src),Err(Error::Slab(SlabError::BudgetExceeded))));
            assert_eq!(src,Some([42]));assert_eq!(h.memory_usage().unwrap(),before);
            drop(r);assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,0);
            assert!(matches!(h.promote_bytes_impl::<1,true>(&mut src),Err(Error::Slab(SlabError::InvalidRef))));
            assert_eq!(src,Some([42]));assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,0);
            let b=h.promote_bytes(&mut src).unwrap();assert!(src.is_none());
            assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,1);
            h.destroy(&b).unwrap();h.stop().unwrap();
            assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,0);
        }
    }
    #[test] fn cached_payload_charge_concurrent_admission(){
        for _ in 0..64 {
            let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=4;
            let h=TemporalHeap::new_with_payload_budget(c,4,4,16,None).unwrap();
            let gate=Barrier::new(3);
            std::thread::scope(|scope|{
                let a=scope.spawn(||{gate.wait();h.allocate(16)});
                let b=scope.spawn(||{gate.wait();h.allocate(16)});
                gate.wait();
                let winner=match (a.join().unwrap(),b.join().unwrap()){
                    (Ok(h),Err(Error::Slab(SlabError::BudgetExceeded)))|
                    (Err(Error::Slab(SlabError::BudgetExceeded)),Ok(h))=>h,
                    _=>panic!("exactly one admission required"),
                };
                assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,16);
                let pin=h.acquire(&winner,Mode::Read).unwrap();
                h.stop().unwrap();
                assert_eq!(h.memory_usage().unwrap().retiring_payload_bytes,16);
                drop(pin);
                assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,0);
            });
        }
    }
    #[test] fn hierarchical_payload_budget_pins_and_contention(){
        for _ in 0..32 {
            let root=PayloadBudgetRoot::new(12,&[8,8]).unwrap();
            assert!(root.scope(2).is_err());
            let g0=root.scope(0).unwrap();let g1=root.scope(1).unwrap();
            let make=|scope|{let mut c=Config::new(65536,65536);c.commit_granule=4096;c.handle_capacity=4;
                TemporalHeap::new_with_hierarchical_budget(c,4,4,8,None,scope).unwrap()};
            let a=make(g0.clone());let b=make(g0.clone());let c=make(g1.clone());
            let gate=Barrier::new(3);
            let (x,y)=std::thread::scope(|s|{
                let x=s.spawn(||{gate.wait();a.allocate(8)});
                let y=s.spawn(||{gate.wait();b.allocate(8)});
                gate.wait();(x.join().unwrap(),y.join().unwrap())
            });
            let (winner,h)=match (x,y){
                (Ok(h),Err(Error::Slab(SlabError::BudgetExceeded)))=>(&a,h),
                (Err(Error::Slab(SlabError::BudgetExceeded)),Ok(h))=>(&b,h),
                _=>panic!("supervisor admission must select one"),
            };
            assert_eq!((root.used().unwrap(),g0.used().unwrap(),g1.used().unwrap()),(8,8,0));
            let pin=winner.acquire(&h,Mode::Read).unwrap();
            winner.destroy(&h).unwrap();
            assert!(matches!(c.allocate(5),Err(Error::Slab(SlabError::BudgetExceeded))));
            let mut src=Some([7u8;4]);
            assert!(matches!(c.promote_bytes_impl::<4,true>(&mut src),Err(Error::Slab(SlabError::InvalidRef))));
            assert_eq!(src,Some([7;4]));assert_eq!(root.used().unwrap(),8);
            let x=c.promote_bytes(&mut src).unwrap();assert!(src.is_none());
            assert_eq!((root.used().unwrap(),g0.used().unwrap(),g1.used().unwrap()),(12,8,4));
            drop(pin);assert_eq!(root.used().unwrap(),4);
            c.destroy(&x).unwrap();a.stop().unwrap();b.stop().unwrap();c.stop().unwrap();
            assert_eq!((root.used().unwrap(),g0.used().unwrap(),g1.used().unwrap()),(0,0,0));
        }
    }
    #[test] fn split_reservation_refunds_slab_error_matrix(){
        for _ in 0..64 {
            let root=PayloadBudgetRoot::new(131072,&[131072]).unwrap();
            let group=root.scope(0).unwrap();
            let mut cfg=Config::new(65536,8192);cfg.commit_granule=4096;cfg.handle_capacity=4;
            let h=TemporalHeap::new_with_hierarchical_budget(cfg,4,4,131072,None,group.clone()).unwrap();
            let a=h.allocate(1).unwrap();
            let check=||{
                assert_eq!(root.used().unwrap(),1);
                assert_eq!(group.used().unwrap(),1);
                assert_eq!(h.memory_usage().unwrap().charged_payload_bytes,1);
                assert_eq!(h.counts().unwrap(),(true,1,0));
            };
            check();
            assert!(matches!(h.allocate(0),Err(Error::Slab(SlabError::InvalidSize))));check();
            assert!(matches!(h.allocate(65536),Err(Error::Slab(SlabError::OutOfMemory))));check();
            assert!(matches!(h.allocate(4096),Err(Error::Slab(SlabError::BudgetExceeded))));check();
            let mut empty=Some([]);assert!(matches!(h.promote_bytes(&mut empty),Err(Error::Slab(SlabError::InvalidSize))));
            assert_eq!(empty,Some([]));check();
            let mut large=Some([9u8;4096]);assert!(matches!(h.promote_bytes(&mut large),Err(Error::Slab(SlabError::BudgetExceeded))));
            assert_eq!(large,Some([9;4096]));check();
            h.destroy(&a).unwrap();assert_eq!(root.used().unwrap(),0);
            let b=h.allocate(1).unwrap();assert_eq!(root.used().unwrap(),1);
            h.destroy(&b).unwrap();h.stop().unwrap();assert_eq!(root.used().unwrap(),0);
        }
    }
    #[test] fn split_reservation_charges_pending_and_failed_allocation(){
        let root=PayloadBudgetRoot::new(8,&[8,8]).unwrap();
        let g0=root.scope(0).unwrap();let g1=root.scope(1).unwrap();
        let mut cfg=Config::new(65536,65536);cfg.commit_granule=4096;cfg.handle_capacity=1;
        let h=TemporalHeap::new_with_hierarchical_budget(cfg,1,2,8,None,g1.clone()).unwrap();
        // Simulate a pending reservation in another heap. No root lock is held.
        g0.reserve(8).unwrap();
        assert_eq!(root.used().unwrap(),8);
        assert!(matches!(h.allocate(1),Err(Error::Slab(SlabError::BudgetExceeded))));
        g0.refund(8).unwrap();
        let a=h.allocate(4).unwrap();
        assert!(matches!(h.allocate(1),Err(Error::Slab(SlabError::HandleTableFull))));
        assert_eq!((root.used().unwrap(),g0.used().unwrap(),g1.used().unwrap()),(4,0,4));
        h.destroy(&a).unwrap();
        let mut src=Some([1u8;4]);
        assert!(matches!(h.promote_bytes_impl::<4,true>(&mut src),Err(Error::Slab(SlabError::InvalidRef))));
        assert_eq!(src,Some([1;4]));assert_eq!(root.used().unwrap(),0);
        h.stop().unwrap();
    }
    #[test] fn concurrent_stop(){
        for _ in 0..100 {
            let h=heap();let x=h.allocate(1).unwrap();let _y=h.allocate(1).unwrap();
            let mut w=h.acquire(&x,Mode::Write).unwrap();w.write(0,9).unwrap();drop(w);
            let pinned=Barrier::new(3);let stopped=Barrier::new(3);let first=Barrier::new(2);let last=Barrier::new(2);
            std::thread::scope(|scope|{
                scope.spawn(||{let r=h.acquire(&x,Mode::Read).unwrap();pinned.wait();stopped.wait();assert_eq!(r.read(0).unwrap(),9);drop(r);first.wait();});
                scope.spawn(||{let r=h.acquire(&x,Mode::Read).unwrap();pinned.wait();stopped.wait();assert_eq!(r.read(0).unwrap(),9);last.wait();drop(r);});
                pinned.wait();assert!(h.acquire(&x,Mode::Write).is_err());h.stop().unwrap();
                assert_eq!(h.counts().unwrap(),(false,1,2));stopped.wait();first.wait();
                assert_eq!(h.counts().unwrap(),(false,1,1));last.wait();
            });
            assert_eq!(h.counts().unwrap(),(false,0,0));assert!(h.acquire(&x,Mode::Read).is_err());
        }
        println!("RUST_TEMPORAL_PASS dual_reader_stop=100");
    }
}
