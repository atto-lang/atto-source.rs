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
pub struct Gate { state: AtomicU64 }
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
