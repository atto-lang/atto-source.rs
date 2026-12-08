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
    fn ready(&self)->Result<(),Error>{
        if self.quarantined{Err(Error::Quarantined)}else{Ok(())}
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
            Err(e)=>{if e==HeapError::Poisoned{self.quarantined=true;}return Err(e.into())}
        };
        self.allocation=Some(h);
        // No intervening ledger mutation is possible. A contradictory commit
        // failure keeps the backing allocation private and closes this adapter.
        match self.ledger.admit(caller,bytes){
            Ok(r)=>Ok(r),
            Err(_)=>{self.quarantined=true;Err(Error::Quarantined)}
        }
    }
    pub fn send(&mut self,a:ActorEpoch,r:&Receipt)->Result<Receipt,Error>{self.ready()?;Ok(self.ledger.send(a,r)?)}
    pub fn receive(&mut self,a:ActorEpoch,r:&Receipt)->Result<Receipt,Error>{self.ready()?;Ok(self.ledger.receive(a,r)?)}
    pub fn cancel(&mut self,a:ActorEpoch,r:&Receipt)->Result<Receipt,Error>{self.ready()?;Ok(self.ledger.cancel(a,r)?)}
    pub fn stop(&mut self,a:ActorEpoch)->Result<Option<Receipt>,Error>{self.ready()?;Ok(self.ledger.stop(a)?)}
    pub fn write(&mut self,a:ActorEpoch,r:&Receipt,offset:usize,value:u8)->Result<(),Error>{
        self.ready()?;self.ledger.check_owned(a,r)?;
        let h=self.allocation.as_ref().ok_or(Error::Quarantined)?;
        self.heap.with_loan(h,Mode::Write,|mut v|v.write(offset,value))??;Ok(())
    }
    pub fn read(&mut self,a:ActorEpoch,r:&Receipt,offset:usize)->Result<u8,Error>{
        self.ready()?;self.ledger.check_owned(a,r)?;
        let h=self.allocation.as_ref().ok_or(Error::Quarantined)?;
        Ok(self.heap.with_loan(h,Mode::Read,|v|v.read(offset))??)
    }
    pub fn release(&mut self,a:ActorEpoch,r:&Receipt)->Result<(),Error>{
        self.ready()?;self.ledger.check_release(a,r)?;
        let h=self.allocation.as_ref().ok_or(Error::Quarantined)?;
        // No outstanding loans can exist outside read/write. A failed free
        // keeps the logical charge and forbids subsequent use or debit.
        if let Err(e)=self.heap.destroy(h){self.quarantined=true;return Err(e.into())}
        self.allocation=None;
        if self.ledger.confirm_released(a,r).is_err(){self.quarantined=true;return Err(Error::Quarantined)}
        Ok(())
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
}
