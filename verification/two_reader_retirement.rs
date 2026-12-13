//! Actual state admission and scoped backing: two readers, writer barrier, STOP.
#[allow(dead_code)]
#[path="../src/multi_pool_reservation_ledger_v1.rs"] mod multi_pool_reservation_ledger_v1;
#[allow(dead_code)]
#[path="../src/multi_pool_scoped_allocation_v1.rs"] mod multi_pool_scoped_allocation_v1;
#[allow(dead_code)]
#[path="../src/state_admission.rs"] mod state_admission;
use multi_pool_reservation_ledger_v1::Ledger;
use multi_pool_scoped_allocation_v1::ScopedAllocation;
use state_admission::{Gate,Mode,Admission,Error,Ticket};
use std::{sync::{Barrier,Mutex,mpsc},thread,time::Duration};
type L=Ledger<2,3>;
const FULL:[u64;2]=[4,3];
fn ticket(a:Admission)->Ticket{match a{Admission::Granted(t)|Admission::Queued(t)=>t}}
fn charged(l:&L){assert_eq!(l.used(),Ok(FULL));assert!(l.reserve([Some(1),None]).is_err());assert!(l.reserve([None,Some(1)]).is_err());}
fn run(first:usize,early:bool){
    let l=L::new(FULL);let mut b=ScopedAllocation::new(&l,FULL.map(Some)).unwrap();
    b.data_mut(0).unwrap()[0]=41;b.data_mut(1).unwrap()[0]=42;
    let mut g=Gate::<4>::with_identity(1,7,42);
    let readers=[ticket(g.request(1,Mode::Read).unwrap()),ticket(g.request(2,Mode::Read).unwrap())];
    let writer=g.request(3,Mode::Write).unwrap();assert!(matches!(writer,Admission::Queued(_)));
    let late=g.request(4,Mode::Read).unwrap();assert!(matches!(late,Admission::Queued(_)));
    let gate=Mutex::new(g);let ready=Barrier::new(3);
    let (tx0,rx0)=mpsc::channel::<()>();let (tx1,rx1)=mpsc::channel::<()>();
    thread::scope(|s|{
        let worker=|i:usize,rx:mpsc::Receiver<()>|{
            let t=readers[i];
            {let mut g=gate.lock().unwrap();g.start(t).unwrap();
             assert_eq!(g.authorize_access(t,t.continuation,Mode::Read),Ok(()));
             assert_eq!(b.data(i).unwrap()[0],41+i as u8);}
            ready.wait();rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut g=gate.lock().unwrap();
            if g.snapshot().retired{assert_eq!(g.authorize_access(t,t.continuation,Mode::Read),Err(Error::Retired));}
            else{assert_eq!(g.authorize_access(t,t.continuation,Mode::Read),Ok(()));assert_eq!(b.data(i).unwrap()[0],41+i as u8);}
            g.finish(t).unwrap();assert_eq!(g.finish(t),Err(Error::StaleTicket));
        };
        let w0=s.spawn(move ||worker(0,rx0));let w1=s.spawn(move ||worker(1,rx1));
        ready.wait();
        {let mut g=gate.lock().unwrap();assert_eq!(g.snapshot().running,2);assert_eq!(g.snapshot().queued,2);
         for t in readers{assert_eq!(g.cancel(t),Err(Error::RunningNeedsCompletion));assert_eq!(g.authorize_access(t,t.continuation,Mode::Write),Err(Error::ReadToWriteUpgrade));}
         if early{g.begin_retire();assert!(!g.quiescent());}}
        charged(&l);
        if first==0{tx0.send(()).unwrap();w0.join().unwrap();}else{tx1.send(()).unwrap();w1.join().unwrap();}
        {let mut g=gate.lock().unwrap();assert_eq!(g.snapshot().running,1);assert_eq!(g.snapshot().writers,0);
         if !early{assert_eq!(g.snapshot().queued,2);g.begin_retire();}
         assert!(!g.quiescent());assert_eq!(g.start(ticket(writer)),Err(Error::Retired));assert_eq!(g.start(ticket(late)),Err(Error::Retired));
         assert_eq!(g.authorize_access(readers[1-first],readers[1-first].continuation,Mode::Read),Err(Error::Retired));}
        charged(&l);
        if first==0{tx1.send(()).unwrap();}else{tx0.send(()).unwrap();}
    });
    assert!(gate.lock().unwrap().quiescent());charged(&l);drop(b);assert_eq!(l.used(),Ok([0,0]));
    let next=l.reserve(FULL.map(Some)).unwrap();l.acknowledge_reclaim(&next).unwrap();assert_eq!(l.used(),Ok([0,0]));
}
fn main(){let mut cases=0;for _ in 0..64{for first in 0..2{for early in [false,true]{run(first,early);cases+=1;}}}assert_eq!(cases,256);println!("RS_TWO_READER_RETIREMENT_PASS cases=256");}
