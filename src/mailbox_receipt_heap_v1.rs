//! Trusted host one-slot adapter binding logical escrow to real slab storage.
//! Not production mailbox transport. One dedicated shared backing heap stays
//! charged locally across ownership transfer. No raw handle or loan escapes.
//! External scheduler authenticates ActorEpoch; all methods serialize via &mut.
use crate::actor_slab_heap::{Config, ScopedHandle32};
use crate::actor_slab_temporal_heap::{Error as HeapError, Mode, TemporalHeap};
use crate::mailbox_receipt_ledger_v1::{ActorEpoch, Error as LedgerError, EscrowLedger, Receipt};

#[derive(Debug, PartialEq, Eq)]
pub enum Error { Ledger(LedgerError), Heap(HeapError), Quarantined }
impl From<LedgerError> for Error { fn from(e:LedgerError)->Self{Self::Ledger(e)} }
impl From<HeapError> for Error { fn from(e:HeapError)->Self{Self::Heap(e)} }

pub struct MailboxHeap {
    ledger: EscrowLedger,
    heap: TemporalHeap,
    allocation: Option<ScopedHandle32>,
    quarantined: bool,
}
impl MailboxHeap {
    pub fn new(mut config:Config, actors:[ActorEpoch;2], caps:[usize;2])->Result<Self,Error>{
        config.handle_capacity=1;
        let ledger=EscrowLedger::new(actors,caps)?;
        let heap=TemporalHeap::new_with_payload_budget(config,1,1,caps[0].max(caps[1]),None)?;
        Ok(Self{ledger,heap,allocation:None,quarantined:false})
    }
    fn quarantine<T>(&mut self)->Result<T,Error>{
        self.quarantined=true;Err(Error::Quarantined)
    }
    // At every externally visible operation boundary, a private allocation and
    // the logical charge must agree. No lexical loan may survive that boundary.
    fn ready(&mut self)->Result<(),Error>{
        if self.quarantined{return Err(Error::Quarantined)}
        let charges=self.ledger.charges();
        let Some(total)=charges[0].checked_add(charges[1]) else{return self.quarantine()};
        let usage=match self.heap.memory_usage(){Ok(u)=>u,Err(_)=>return self.quarantine()};
        if !usage.open || usage.active_loans!=0 || usage.retiring_payload_bytes!=0
            || usage.charged_payload_bytes!=total || usage.live_payload_bytes!=total
            || self.allocation.is_some()!=(total!=0) {
            return self.quarantine()
        }
        if let Some(handle)=self.allocation.as_ref(){
            if self.heap.validate_live_extent(handle,total).is_err(){return self.quarantine()}
        }
        Ok(())
    }
    pub fn charges(&self)->[usize;2]{self.ledger.charges()}
    pub fn backing_payload(&self)->Result<usize,Error>{Ok(self.heap.memory_usage()?.charged_payload_bytes)}
    pub fn quarantined(&self)->bool{self.quarantined}
    pub fn allocate(&mut self,caller:ActorEpoch,bytes:usize)->Result<Receipt,Error>{
        self.ready()?;
        self.ledger.check_admit(caller,bytes)?;
        if self.allocation.is_some(){self.quarantined=true;return Err(Error::Quarantined)}
        let h=match self.heap.allocate(bytes){
            Ok(h)=>h,
            Err(e)=>{
                if e==HeapError::Poisoned{return self.quarantine()}
                self.ready()?;
                return Err(e.into())
            }
        };
        self.allocation=Some(h);
        // No intervening ledger mutation is possible. A contradictory commit
        // failure keeps the backing allocation private and closes this adapter.
        match self.ledger.admit(caller,bytes){
            Ok(r)=>{self.ready()?;Ok(r)},
            Err(_)=>self.quarantine()
        }
    }
    pub fn send(&mut self,a:ActorEpoch,r:&Receipt)->Result<Receipt,Error>{self.ready()?;Ok(self.ledger.send(a,r)?)}
    pub fn receive(&mut self,a:ActorEpoch,r:&Receipt)->Result<Receipt,Error>{self.ready()?;Ok(self.ledger.receive(a,r)?)}
    pub fn cancel(&mut self,a:ActorEpoch,r:&Receipt)->Result<Receipt,Error>{self.ready()?;Ok(self.ledger.cancel(a,r)?)}
    pub fn stop(&mut self,a:ActorEpoch)->Result<Option<Receipt>,Error>{self.ready()?;Ok(self.ledger.stop(a)?)}
    pub fn write(&mut self,a:ActorEpoch,r:&Receipt,offset:usize,value:u8)->Result<(),Error>{
        self.ready()?;self.ledger.check_owned(a,r)?;
        let Some(h)=self.allocation.as_ref() else{return self.quarantine()};
        let result=self.heap.with_loan(h,Mode::Write,|mut v|v.write(offset,value)).and_then(|r|r);
        match result {
            Ok(())=>{self.ready()?;Ok(())},
            Err(HeapError::Bounds)=>{self.ready()?;Err(HeapError::Bounds.into())},
            Err(_)=>self.quarantine(),
        }
    }
    pub fn read(&mut self,a:ActorEpoch,r:&Receipt,offset:usize)->Result<u8,Error>{
        self.ready()?;self.ledger.check_owned(a,r)?;
        let Some(h)=self.allocation.as_ref() else{return self.quarantine()};
        let result=self.heap.with_loan(h,Mode::Read,|v|v.read(offset)).and_then(|r|r);
        match result {
            Ok(v)=>{self.ready()?;Ok(v)},
            Err(HeapError::Bounds)=>{self.ready()?;Err(HeapError::Bounds.into())},
            Err(_)=>self.quarantine(),
        }
    }
    pub fn release(&mut self,a:ActorEpoch,r:&Receipt)->Result<(),Error>{
        self.ready()?;self.ledger.check_release(a,r)?;
        let Some(h)=self.allocation.as_ref() else{return self.quarantine()};
        // No outstanding loans can exist outside read/write. A failed free
        // keeps the logical charge and forbids subsequent use or debit.
        if let Err(e)=self.heap.destroy(h){self.quarantined=true;return Err(e.into())}
        // Confirm the heap actually settled, not merely accepted retirement.
        let usage=match self.heap.memory_usage(){Ok(u)=>u,Err(_)=>return self.quarantine()};
        if !usage.open || usage.active_loans!=0 || usage.charged_payload_bytes!=0
            || usage.live_payload_bytes!=0 || usage.retiring_payload_bytes!=0 {
            return self.quarantine()
        }
        self.allocation=None;
        if self.ledger.confirm_released(a,r).is_err(){return self.quarantine()}
        self.ready()
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn physical_receipt_binding_transfer_and_reclaim(){
        for epoch in 1..=64{
            let a=ActorEpoch{id:1,incarnation:epoch};let b=ActorEpoch{id:2,incarnation:epoch};
            let mut cfg=Config::new(65536,65536);cfg.commit_granule=4096;
            let mut h=MailboxHeap::new(cfg,[a,b],[32,16]).unwrap();
            let r=h.allocate(a,16).unwrap();h.write(a,&r,15,42).unwrap();
            assert_eq!(h.backing_payload().unwrap(),16);
            let t=h.send(a,&r).unwrap();assert!(h.read(a,&r,15).is_err());assert!(h.release(a,&t).is_err());
            assert_eq!(h.charges(),[16,0]);
            let s=h.receive(b,&t).unwrap();assert_eq!(h.read(b,&s,15).unwrap(),42);
            assert_eq!(h.charges(),[0,16]);assert_eq!(h.backing_payload().unwrap(),16);
            assert!(h.release(a,&r).is_err());assert!(h.release(b,&t).is_err());
            let retire=h.stop(b).unwrap().unwrap();assert!(h.read(b,&s,15).is_err());
            h.release(b,&retire).unwrap();assert_eq!(h.charges(),[0,0]);assert_eq!(h.backing_payload().unwrap(),0);
            assert!(h.release(b,&retire).is_err());
        }
    }
    #[test]
    fn physical_receipt_binding_failed_admission_stutters(){
        let a=ActorEpoch{id:1,incarnation:1};let b=ActorEpoch{id:2,incarnation:1};
        let mut cfg=Config::new(65536,8192);cfg.commit_granule=4096;
        let mut h=MailboxHeap::new(cfg,[a,b],[65536,65536]).unwrap();
        assert!(h.allocate(a,65536).is_err());
        assert_eq!(h.charges(),[0,0]);assert_eq!(h.backing_payload().unwrap(),0);
        let r=h.allocate(a,16).unwrap();h.release(a,&r).unwrap();
        assert_eq!(h.charges(),[0,0]);assert_eq!(h.backing_payload().unwrap(),0);
    }
    #[test]
    fn missing_handle_quarantines_before_transfer(){
        let a=ActorEpoch{id:1,incarnation:1};let b=ActorEpoch{id:2,incarnation:1};
        let mut cfg=Config::new(65536,65536);cfg.commit_granule=4096;
        let mut h=MailboxHeap::new(cfg,[a,b],[32,32]).unwrap();
        let r=h.allocate(a,16).unwrap();
        let _lost=h.allocation.take().unwrap(); // fault injection, not public API
        assert!(matches!(h.send(a,&r),Err(Error::Quarantined)));
        assert!(h.quarantined());
        assert_eq!(h.charges(),[16,0]);
        assert_eq!(h.backing_payload().unwrap(),16);
        assert!(matches!(h.release(a,&r),Err(Error::Quarantined)));
        assert!(matches!(h.stop(a),Err(Error::Quarantined)));
    }
    #[test]
    fn outstanding_loan_quarantines_before_release(){
        let a=ActorEpoch{id:1,incarnation:1};let b=ActorEpoch{id:2,incarnation:1};
        let mut cfg=Config::new(65536,65536);cfg.commit_granule=4096;
        let mut h=MailboxHeap::new(cfg,[a,b],[32,32]).unwrap();
        let r=h.allocate(a,16).unwrap();
        let loan=h.heap.acquire(h.allocation.as_ref().unwrap(),Mode::Read).unwrap();
        assert!(matches!(h.release(a,&r),Err(Error::Quarantined)));
        assert!(h.quarantined());
        assert_eq!(h.charges(),[16,0]);
        assert_eq!(h.backing_payload().unwrap(),16);
        drop(loan);
        assert!(matches!(h.release(a,&r),Err(Error::Quarantined)));
    }
    #[test]
    fn bounds_capacity_cancel_and_stale_receipts_stutter(){
        let a=ActorEpoch{id:1,incarnation:1};let b=ActorEpoch{id:2,incarnation:1};
        let mut cfg=Config::new(65536,65536);cfg.commit_granule=4096;
        let mut h=MailboxHeap::new(cfg,[a,b],[32,8]).unwrap();
        let r=h.allocate(a,16).unwrap();
        h.write(a,&r,15,42).unwrap();
        assert_eq!(h.read(a,&r,16),Err(Error::Heap(HeapError::Bounds)));
        assert_eq!(h.write(a,&r,16,99),Err(Error::Heap(HeapError::Bounds)));
        assert!(!h.quarantined());
        let ticket=h.send(a,&r).unwrap();
        assert!(matches!(h.receive(b,&ticket),Err(Error::Ledger(LedgerError::Capacity))));
        assert_eq!(h.charges(),[16,0]);assert_eq!(h.backing_payload().unwrap(),16);
        let returned=h.cancel(a,&ticket).unwrap();
        assert!(h.read(a,&r,15).is_err());assert_eq!(h.read(a,&returned,15).unwrap(),42);
        h.release(a,&returned).unwrap();
        let fresh=h.allocate(a,16).unwrap();
        assert!(h.release(a,&returned).is_err());
        h.release(a,&fresh).unwrap();
        assert_eq!(h.charges(),[0,0]);assert_eq!(h.backing_payload().unwrap(),0);
        assert!(!h.quarantined());
    }

    #[test]
    fn equal_word_foreign_handle_quarantines_before_send(){
        let a=ActorEpoch{id:1,incarnation:1};let b=ActorEpoch{id:2,incarnation:1};
        let config=||{let mut c=Config::new(65536,65536);c.commit_granule=4096;c};
        let mut h=MailboxHeap::new(config(),[a,b],[32,32]).unwrap();
        let mut foreign=MailboxHeap::new(config(),[a,b],[32,32]).unwrap();
        let r=h.allocate(a,16).unwrap();
        let other=foreign.allocate(a,16).unwrap();
        let wrong=foreign.allocation.as_ref().unwrap().clone();
        assert_eq!(wrong.word(),h.allocation.as_ref().unwrap().word());
        h.allocation=Some(wrong); // test-only contradiction
        assert!(matches!(h.send(a,&r),Err(Error::Quarantined)));
        assert!(h.quarantined());
        assert_eq!(h.charges(),[16,0]);assert_eq!(h.backing_payload().unwrap(),16);
        assert!(matches!(h.release(a,&r),Err(Error::Quarantined)));
        foreign.release(a,&other).unwrap();
        assert_eq!(foreign.charges(),[0,0]);
    }
    #[test]
    fn stale_same_heap_handle_quarantines_before_send(){
        let a=ActorEpoch{id:1,incarnation:1};let b=ActorEpoch{id:2,incarnation:1};
        let mut cfg=Config::new(65536,65536);cfg.commit_granule=4096;
        let mut h=MailboxHeap::new(cfg,[a,b],[32,32]).unwrap();
        let first=h.allocate(a,16).unwrap();
        let stale=h.allocation.as_ref().unwrap().clone();
        h.release(a,&first).unwrap();
        let fresh=h.allocate(a,16).unwrap();
        assert_ne!(stale.word(),h.allocation.as_ref().unwrap().word());
        h.allocation=Some(stale);
        assert!(matches!(h.send(a,&fresh),Err(Error::Quarantined)));
        assert!(h.quarantined());
        assert_eq!(h.charges(),[16,0]);assert_eq!(h.backing_payload().unwrap(),16);
    }

}
