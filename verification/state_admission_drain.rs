// Existing shared-state admission component; not wired into compiled guest scheduling.
#[path = "../src/state_admission.rs"]
mod state_admission;
use state_admission::{Admission,Error,Gate,Mode,Ticket};
fn granted(a:Admission)->Ticket{match a{Admission::Granted(t)=>t,_=>panic!("expected grant")}}
fn queued(a:Admission)->Ticket{match a{Admission::Queued(t)=>t,_=>panic!("expected queue")}}
fn main(){
    let mut cases=0;
    let mut releases=0;
    for order in [[0,1,2],[0,2,1],[1,0,2],[1,2,0],[2,0,1],[2,1,0]]{
        for policy in 0..3{
            let mut g=Gate::<5>::with_identity(3,7,9);
            let readers=[granted(g.request(1,Mode::Read).unwrap()),granted(g.request(2,Mode::Read).unwrap()),granted(g.request(3,Mode::Read).unwrap())];
            for t in readers {g.start(t).unwrap();assert_eq!(g.authorize_access(t,t.continuation,Mode::Read),Ok(()));}
            let w=queued(g.request(4,Mode::Write).unwrap());
            let later=queued(g.request(5,Mode::Read).unwrap());
            assert_eq!(g.request(6,Mode::Read),Err(Error::Full));
            assert_eq!(g.snapshot().running,3);
            if policy==1{g.cancel(w).unwrap();g.start(later).unwrap();}
            if policy==2{
                g.begin_retire();
                assert_eq!(g.start(w),Err(Error::Retired));
                assert_eq!(g.start(later),Err(Error::Retired));
                assert_eq!(g.request(6,Mode::Read),Err(Error::Retired));
            }
            for (j,i) in order.iter().copied().enumerate(){
                let t=readers[i];
                assert_eq!(g.cancel(t),Err(Error::RunningNeedsCompletion));
                assert_eq!(g.authorize_access(t,t.continuation,Mode::Read),if policy==2{Err(Error::Retired)}else{Ok(())});
                assert!(!g.quiescent());
                g.finish(t).unwrap();releases+=1;
                assert_eq!(g.finish(t),Err(Error::StaleTicket));
                assert_eq!(g.snapshot().running,2-j+usize::from(policy==1));
                if policy==0{
                    assert_eq!(g.snapshot().writers,usize::from(j==2));
                    assert_eq!(g.start(later),Err(Error::NotGranted));
                }
                if policy==2{assert_eq!(g.quiescent(),j==2);}
            }
            if policy==0{
                g.start(w).unwrap();assert_eq!(g.authorize_access(w,4,Mode::Write),Ok(()));
                g.finish(w).unwrap();g.start(later).unwrap();g.finish(later).unwrap();
                g.begin_retire();
            }else if policy==1{
                assert_eq!(g.finish(w),Err(Error::StaleTicket));
                g.finish(later).unwrap();g.begin_retire();
            }
            assert!(g.quiescent());cases+=1;
        }
    }
    assert_eq!((cases,releases),(18,54));
    // Exercise compatibility constructor as well to keep standalone compilation warning-free.
    assert!(!Gate::<1>::new(1).quiescent());
    println!("STATE_DRAIN_PASS cases={cases} reader_releases={releases}");
}
