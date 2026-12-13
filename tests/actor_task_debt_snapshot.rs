#[path="../src/actor_task_lifecycle.rs"]
mod actor_task_lifecycle;
use actor_task_lifecycle::{ActorIncarnation,ActorTaskLedger,TaskError};
const OWNER:ActorIncarnation=ActorIncarnation{id:7,generation:11};
fn observe(l:&ActorTaskLedger)->actor_task_lifecycle::TaskDebtSnapshot{
    let s=l.debt_snapshot();
    assert_eq!(s.capacity,s.free+s.ready+s.running+s.suspending+s.suspended+s.cleanup_ready+s.cleaning+s.quarantined+s.done);
    assert_eq!(s.capacity-s.free,l.outstanding());
    assert!(s.running+s.suspending+s.cleaning<=1);
    assert_eq!(s.drained(),s.stopped&&l.is_physically_quiescent());
    s
}
#[test]
fn debt_snapshot_retains_quarantine_and_done(){
    let mut cases=0;
    for width in [1u8,2,8,64]{for mode in 0..4{for _ in 0..16{
        let mut l=ActorTaskLedger::new(OWNER,2).unwrap();
        let p=l.admit_in_authenticated_turn(OWNER,None).unwrap();
        let q=l.admit_in_authenticated_turn(OWNER,None).unwrap();
        assert_eq!(observe(&l).ready,2);
        l.start_or_resume(OWNER,p).unwrap();
        for ordinal in 0..width{l.commit_cleanup(OWNER,p,ordinal).unwrap();}
        assert_eq!(observe(&l).cleanup_obligations,width as usize);
        let wake=l.suspend(OWNER,p).unwrap();
        assert_eq!(observe(&l).suspending,1);
        if mode&1==0{l.confirm_suspended_turn_returned(OWNER,p,wake).unwrap();assert_eq!(observe(&l).suspended,1);}
        l.stop(OWNER).unwrap();
        assert_eq!(l.admit_in_authenticated_turn(OWNER,None),Err(TaskError::Stopped));
        if mode&1!=0{let before=observe(&l);assert_eq!(l.cleanup_cancelled(OWNER,p),Err(TaskError::NotQuiescent));assert_eq!(observe(&l),before);l.confirm_suspended_turn_returned(OWNER,p,wake).unwrap();}
        l.cleanup_cancelled(OWNER,q).unwrap();assert_eq!(observe(&l).done,1);
        l.retire(OWNER,q).unwrap();assert_eq!(observe(&l).free,1);
        l.cleanup_cancelled(OWNER,p).unwrap();
        for ordinal in (0..width).rev(){
            let before=observe(&l);assert_eq!(before.cleanup_ready,1);assert_eq!(before.cleanup_obligations,ordinal as usize+1);
            let receipt=l.claim_cleanup(OWNER,p).unwrap();assert_eq!(receipt.ordinal(),ordinal);
            let active=observe(&l);assert_eq!(active.cleaning,1);assert_eq!(active.cleanup_obligations,before.cleanup_obligations);
            assert_eq!(l.retire(OWNER,p),Err(TaskError::NotQuiescent));assert_eq!(observe(&l),active);
            if mode&2!=0{l.quarantine_cleanup_turn(OWNER,p,receipt).unwrap();let debt=observe(&l);assert_eq!(debt.quarantined,1);assert_eq!(debt.cleanup_obligations,before.cleanup_obligations);assert!(!debt.drained());assert_eq!(l.retire(OWNER,p),Err(TaskError::NotQuiescent));assert_eq!(observe(&l),debt);break;}
            l.confirm_cleanup_turn_returned(OWNER,p,receipt).unwrap();
            assert_eq!(observe(&l).cleanup_obligations,ordinal as usize);
        }
        if mode&2==0{let done=observe(&l);assert_eq!(done.done,1);assert!(!done.drained());l.retire(OWNER,p).unwrap();assert!(observe(&l).drained());}
        cases+=1;
    }}}
    assert_eq!(cases,256);println!("TASK_DEBT_SNAPSHOT_PASS cases={cases} guest=no");
}
