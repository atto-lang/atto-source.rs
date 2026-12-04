//! Standalone runtime candidate. Not connected to the compiler or scheduler.
//! Atomic word contains generation, suspension sequence and logical phase.
//! Stable slot and actor authority are supplied by the trusted caller.
#[cfg(feature = "loom")]
use loom::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(feature = "loom"))]
use std::sync::atomic::{AtomicU64, Ordering};
const O: Ordering = Ordering::SeqCst;
const MAX_SEQ: u32 = (1 << 28) - 1;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket { pub generation: u32, pub sequence: u32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Ready=1, Running=2, Waiting=3, DonePinned=4, CancelPinned=5,
    Done=6, Cancelled=7, CleaningDone=8, CleaningCancelled=9,
    DrainedDone=10, DrainedCancelled=11, Retired=12,
}
fn word(t: Ticket, p: Phase) -> u64 {
    (u64::from(t.generation)<<32) | (u64::from(t.sequence)<<4) | p as u64
}
fn decode(w: u64) -> (Ticket, Phase) {
    let p=match w&15 {
        1=>Phase::Ready,2=>Phase::Running,3=>Phase::Waiting,4=>Phase::DonePinned,
        5=>Phase::CancelPinned,6=>Phase::Done,7=>Phase::Cancelled,8=>Phase::CleaningDone,
        9=>Phase::CleaningCancelled,10=>Phase::DrainedDone,11=>Phase::DrainedCancelled,
        12=>Phase::Retired,_=>unreachable!("private phase"),
    };
    (Ticket{generation:(w>>32) as u32,sequence:((w>>4)&u64::from(MAX_SEQ)) as u32},p)
}
struct Gate { state: AtomicU64 }
impl Gate {
    pub fn new(generation: u32) -> Option<Self> {
        if generation==0 {return None;}
        Some(Self{state:AtomicU64::new(word(Ticket{generation,sequence:0},Phase::Ready))})
    }
    pub fn snapshot(&self)->(Ticket,Phase){decode(self.state.load(O))}
    fn cas(&self, old:u64, next:u64)->bool {
        self.state.compare_exchange(old,next,O,O).is_ok()
    }
    fn step(&self,t:Ticket,from:Phase,to:Phase)->bool{
        if t.generation==0 || t.sequence>MAX_SEQ{return false;}
        self.cas(word(t,from),word(t,to))
    }
    pub fn start(&self,t:Ticket)->bool{self.step(t,Phase::Ready,Phase::Running)}
    pub fn park(&self,t:Ticket)->Option<Ticket>{
        if t.generation==0 || t.sequence>=MAX_SEQ{return None;}
        let next=Ticket{generation:t.generation,sequence:t.sequence+1};
        self.cas(word(t,Phase::Running),word(next,Phase::Waiting)).then_some(next)
    }
    pub fn wake(&self,t:Ticket)->bool{self.step(t,Phase::Waiting,Phase::Ready)}
    pub fn complete(&self,t:Ticket)->bool{self.step(t,Phase::Running,Phase::DonePinned)}
    // Cancellation competes with park/start/complete in the same atomic word.
    // A running execution retains its pin until its owner explicitly releases.
    pub fn cancel(&self,generation:u32)->bool{
        loop {
            let old=self.state.load(O);
            let (t,p)=decode(old);
            if t.generation!=generation{return false;}
            let next=match p{
                Phase::Ready|Phase::Waiting=>Phase::Cancelled,
                Phase::Running=>Phase::CancelPinned,
                _=>return false,
            };
            if self.cas(old,word(t,next)){return true;}
        }
    }
    pub fn release(&self,t:Ticket)->bool{
        self.step(t,Phase::DonePinned,Phase::Done) ||
            self.step(t,Phase::CancelPinned,Phase::Cancelled)
    }
    pub fn claim_cleanup(&self,t:Ticket)->bool{
        self.step(t,Phase::Done,Phase::CleaningDone) ||
            self.step(t,Phase::Cancelled,Phase::CleaningCancelled)
    }
    // Only the successful cleanup claimant may invoke this after draining.
    pub fn finish_cleanup(&self,t:Ticket)->bool{
        self.step(t,Phase::CleaningDone,Phase::DrainedDone) ||
            self.step(t,Phase::CleaningCancelled,Phase::DrainedCancelled)
    }
    pub fn retire(&self,t:Ticket)->bool{
        self.step(t,Phase::DrainedDone,Phase::Retired) ||
            self.step(t,Phase::DrainedCancelled,Phase::Retired)
    }
    pub fn reuse(&self,t:Ticket)->Option<Ticket>{
        if t.generation==0 || t.sequence>MAX_SEQ{return None;}
        let next=Ticket{generation:t.generation.checked_add(1)?,sequence:0};
        self.cas(word(t,Phase::Retired),word(next,Phase::Ready)).then_some(next)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[cfg(feature="loom")] use loom::{sync::Arc,thread};
    #[cfg(not(feature="loom"))] use std::{sync::Arc,thread};
    fn model(f:impl Fn()+Send+Sync+'static){
        #[cfg(feature="loom")] loom::model(f);
        #[cfg(not(feature="loom"))] for _ in 0..200 {f();}
    }
    fn init()->(Arc<Gate>,Ticket){
        let g=Arc::new(Gate::new(1).unwrap());let t=g.snapshot().0;(g,t)
    }
    #[test] fn cancel_completion_race(){
        model(||{
            let(g,t)=init();assert!(g.start(t));
            let c=g.clone();let a=thread::spawn(move||c.cancel(t.generation));
            let b=g.complete(t);
            let a=a.join().unwrap();
            assert_ne!(a,b,"one terminal winner");
            assert_eq!(g.snapshot().1,if b{Phase::DonePinned}else{Phase::CancelPinned});
            assert!(!g.claim_cleanup(t));assert!(!g.retire(t));assert!(!g.reuse(t).is_some());
            assert!(g.release(t));assert!(!g.release(t));assert!(g.claim_cleanup(t));
            assert!(!g.retire(t));assert!(g.finish_cleanup(t));assert!(g.retire(t));
        });
    }
    #[test] fn cancel_park_race(){
        model(||{
            let(g,t)=init();assert!(g.start(t));
            let c=g.clone();let a=thread::spawn(move||c.cancel(1));
            let parked=g.park(t);
            assert!(a.join().unwrap());
            if let Some(next)=parked{
                assert_eq!(g.snapshot(),(next,Phase::Cancelled));
                assert!(!g.wake(next));assert!(!g.release(t));
            }else{
                assert_eq!(g.snapshot(),(t,Phase::CancelPinned));assert!(g.release(t));
            }
        });
    }
    #[test] fn duplicate_wake_and_cleanup(){
        model(||{
            let(g,t)=init();assert!(g.start(t));let next=g.park(t).unwrap();
            assert!(!g.wake(t));assert!(!g.complete(t));
            let c=g.clone();let a=thread::spawn(move||c.wake(next));
            let b=g.wake(next);assert_ne!(a.join().unwrap(),b,"one wake winner");
            assert!(g.start(next));assert!(g.complete(next));assert!(g.release(next));
            let c=g.clone();let a=thread::spawn(move||c.claim_cleanup(next));
            let b=g.claim_cleanup(next);assert_ne!(a.join().unwrap(),b,"one cleanup winner");
            assert!(g.finish_cleanup(next));assert!(g.retire(next));
            let new=g.reuse(next).unwrap();assert!(!g.cancel(1));assert!(!g.start(next));
            assert!(g.start(new));assert!(!g.complete(next));
        });
    }
    #[test] fn forged_and_exhausted_tokens(){
        model(||{
            assert!(Gate::new(0).is_none());let g=Gate::new(u32::MAX).unwrap();
            let t=g.snapshot().0;
            assert!(!g.start(Ticket{generation:t.generation,sequence:1<<28}));
            assert!(g.cancel(t.generation));assert!(g.claim_cleanup(t));
            assert!(g.finish_cleanup(t));assert!(g.retire(t));assert!(g.reuse(t).is_none());
            // Inject a bounded test-only state at the sequence ceiling.
            let end=Ticket{generation:1,sequence:MAX_SEQ};
            let g=Gate{state:AtomicU64::new(word(end,Phase::Running))};
            assert!(g.park(end).is_none());assert_eq!(g.snapshot(),(end,Phase::Running));
        });
    }
}

// Public candidate interface: raw numeric transitions are encapsulated.
// Stable Rust borrows prevent moving/destroying a gate while its authority
// objects exist. These are local references, never serialized wire tickets.
pub mod authority {
    use super::{Gate, Phase, Ticket};
    pub struct Slot { gate: Gate }
    pub struct Execution<'a> { slot: &'a Slot, ticket: Ticket }
    pub struct Cleanup<'a> { slot: &'a Slot, ticket: Ticket }
    #[derive(Clone, Copy)]
    pub struct Wake<'a> { slot: &'a Slot, ticket: Ticket }
    #[derive(Clone, Copy)]
    pub struct Cancel<'a> { slot: &'a Slot, generation: u32 }

    impl Slot {
        pub fn new(generation:u32)->Option<Self>{Some(Self{gate:Gate::new(generation)?})}
        pub fn snapshot(&self)->(Ticket,Phase){self.gate.snapshot()}
        pub fn cancellation(&self)->Cancel<'_>{
            Cancel{slot:self,generation:self.snapshot().0.generation}
        }
        pub fn start(&self)->Option<Execution<'_>>{
            let t=self.snapshot().0;
            self.gate.start(t).then_some(Execution{slot:self,ticket:t})
        }
        pub fn claim_cleanup(&self)->Option<Cleanup<'_>>{
            let t=self.snapshot().0;
            self.gate.claim_cleanup(t).then_some(Cleanup{slot:self,ticket:t})
        }
        pub fn retire(&self)->bool{self.gate.retire(self.snapshot().0)}
        // Only the trusted slot owner should call reuse after retirement.
        pub fn reuse(&mut self)->bool{self.gate.reuse(self.snapshot().0).is_some()}
    }
    impl<'a> Execution<'a>{
        // Failure returns the unique execution authority; cancellation may
        // have won, and sequence exhaustion must not silently discard a pin.
        pub fn park(self)->Result<Wake<'a>,Self>{
            match self.slot.gate.park(self.ticket){
                Some(ticket)=>Ok(Wake{slot:self.slot,ticket}),
                None=>Err(self),
            }
        }
        // Only this execution may release its pin. Publish terminal state
        // then release after the caller has finished all frame accesses.
        // False means cancellation won. Both paths release exactly once.
        pub fn complete(self)->bool{
            let won=self.slot.gate.complete(self.ticket);
            assert!(self.slot.gate.release(self.ticket),"execution pin lost");
            won
        }
        // Explicitly abandon a cancelled execution; failed attempt retains
        // authority. Dropping a token instead conservatively strands the pin.
        pub fn release_cancelled(self)->Result<(),Self>{
            if self.slot.gate.step(self.ticket,Phase::CancelPinned,Phase::Cancelled){Ok(())}
            else{Err(self)}
        }
    }
    impl Wake<'_>{pub fn deliver(self)->bool{self.slot.gate.wake(self.ticket)}}
    impl Cancel<'_>{pub fn request(self)->bool{self.slot.gate.cancel(self.generation)}}
    impl Cleanup<'_>{
        // Only the unique claimant may signal completion of its cleanup.
        // Actual cleanup body and failure/quarantine remain caller obligations.
        pub fn finish(self){assert!(self.slot.gate.finish_cleanup(self.ticket),"cleanup pin lost");}
    }
}

#[cfg(test)]
mod authority_tests {
    use super::*;
    use authority::Slot;
    #[cfg(feature="loom")] use loom::{sync::{Arc,atomic::AtomicUsize},thread};
    #[cfg(not(feature="loom"))] use std::{sync::{Arc,atomic::AtomicUsize},thread};
    fn model(f:impl Fn()+Send+Sync+'static){
        #[cfg(feature="loom")] loom::model(f);
        #[cfg(not(feature="loom"))] for _ in 0..100 {f();}
    }
    #[test] fn authority_bound_to_slot_and_wait(){
        model(||{
            let a=Slot::new(1).unwrap();let b=Slot::new(1).unwrap();
            let w=a.start().unwrap().park().ok().unwrap();
            let peer=b.start().unwrap().park().ok().unwrap();
            assert!(w.deliver());assert!(!w.deliver());
            assert_eq!(b.snapshot().1,Phase::Waiting);
            assert!(peer.deliver());
            let newer=a.start().unwrap().park().ok().unwrap();
            assert!(!w.deliver());assert!(newer.deliver());
            assert!(a.start().unwrap().complete());
            assert!(b.start().unwrap().complete());
            let cleanup=a.claim_cleanup().unwrap();
            assert!(a.claim_cleanup().is_none());assert!(!a.retire());
            cleanup.finish();assert!(a.retire());
            assert!(!b.retire());b.claim_cleanup().unwrap().finish();assert!(b.retire());
        });
    }
    #[test] fn cancellation_retains_execution_authority(){
        model(||{
            let a=Arc::new(Slot::new(1).unwrap());
            let exec=a.start().unwrap();
            let other=a.clone();let t=thread::spawn(move||other.cancellation().request());
            let won=exec.complete();assert_ne!(won,t.join().unwrap());
            let cleanup=a.claim_cleanup().unwrap();assert!(!a.retire());
            cleanup.finish();assert!(a.retire());
        });
    }
    #[test] fn publication_before_cleanup_observation(){
        model(||{
            let a=Arc::new(Slot::new(1).unwrap());let value=Arc::new(AtomicUsize::new(0));
            let producer=a.clone();let data=value.clone();
            let p=thread::spawn(move||{
                let exec=producer.start().unwrap();
                data.store(42,Ordering::Relaxed);
                assert!(exec.complete());
            });
            // If this observer wins before the producer exits, acquiring
            // the terminal phase must also observe the earlier payload store.
            if let Some(c)=a.claim_cleanup(){
                assert_eq!(value.load(Ordering::Relaxed),42);c.finish();
            }
            p.join().unwrap();
            if let Some(c)=a.claim_cleanup(){
                assert_eq!(value.load(Ordering::Relaxed),42);c.finish();
            }
            assert!(a.retire());
        });
    }
    #[test] fn failed_park_returns_pin_and_lost_cleanup_fails_closed(){
        model(||{
            let mut a=Slot::new(1).unwrap();
            let exec=a.start().unwrap();assert!(a.cancellation().request());
            let exec=exec.park().err().unwrap();
            assert!(!a.retire());assert!(a.claim_cleanup().is_none());
            assert!(exec.release_cancelled().is_ok());
            let c=a.claim_cleanup().unwrap();c.finish();assert!(a.retire());
            assert!(a.reuse());assert_eq!(a.snapshot().0.generation,2);
            assert!(a.start().unwrap().complete());
            let _lost=a.claim_cleanup().unwrap();
            assert!(!a.retire());assert!(a.claim_cleanup().is_none());
        });
    }
}

pub mod inline_cleanup;
