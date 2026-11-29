use atto_compiler::actor_placement::{InitError,PlacementArena,PlacementError};

#[test]
fn storage_survives_destroy_and_reconstruction_fences_old_object() {
    let mut a=PlacementArena::<i64,3,1>::new(1,2,3).unwrap();
    let s=a.reserve().unwrap();
    assert_eq!(a.reserved_count(),1);
    assert_eq!(a.live_count(),0);
    assert_eq!(a.reserve(),Err(PlacementError::Exhausted));
    let first=a.initialize(s,|d| {d.write(0,1)?;d.write(1,2)?;d.write(2,3)}).unwrap();
    assert_eq!(a.read(first,2),Ok(&3));
    assert_eq!(a.free(s),Err(PlacementError::WrongPhase));
    assert_eq!(a.initialize::<()>(s,|_|panic!("must not enter")),Err(InitError::Placement(PlacementError::WrongPhase)));
    a.destroy(first).unwrap();
    assert_eq!(a.reserved_count(),1);
    assert_eq!(a.live_count(),0);
    assert_eq!(a.read(first,0),Err(PlacementError::StaleObject));
    assert_eq!(a.destroy(first),Err(PlacementError::StaleObject));
    let second=a.initialize(s,|d| {d.write(0,7)?;d.write(1,8)?;d.write(2,42)}).unwrap();
    assert_ne!(first,second);
    assert_eq!(a.read(first,0),Err(PlacementError::StaleObject));
    assert_eq!(a.read(second,2),Ok(&42));
    a.destroy(second).unwrap();a.free(s).unwrap();
    assert_eq!(a.reserved_count(),0);
    assert_eq!(a.free(s),Err(PlacementError::StaleStorage));
    let fresh=a.reserve().unwrap();assert_ne!(s,fresh);
    assert_eq!(a.initialize::<()>(s,|_|panic!("stale")),Err(InitError::Placement(PlacementError::StaleStorage)));
}

#[test]
fn rollback_every_initialization_boundary_and_unwind() {
    let mut a=PlacementArena::<i64,3,1>::new(1,2,3).unwrap();
    let s=a.reserve().unwrap();
    for count in 0..=3 {
        assert_eq!(a.initialize(s,|d| {
            for i in 0..count {d.write(i,99).unwrap();}
            Err("fault")
        }),Err(InitError::Constructor("fault")));
        assert_eq!(a.live_count(),0);assert_eq!(a.reserved_count(),1);
    }
    for count in 0..3 {
        assert_eq!(a.initialize(s,|d| {
            for i in 0..count {d.write(i,99).unwrap();}
            Ok::<_,()>(())
        }),Err(InitError::Placement(PlacementError::Incomplete)));
    }
    assert_eq!(a.initialize(s,|d|d.write(1,99)),Err(InitError::Constructor(PlacementError::FieldOrder)));
    let p=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let _=a.initialize::<()>(s,|d| {d.write(0,99).unwrap();panic!("injected")});
    }));
    assert!(p.is_err());assert_eq!(a.live_count(),0);
    let o=a.initialize(s,|d| {d.write(0,1)?;d.write(1,2)?;d.write(2,42)}).unwrap();
    assert_eq!(a.read(o,0),Ok(&1));assert_eq!(a.read(o,2),Ok(&42));
    a.destroy(o).unwrap();a.free(s).unwrap();
}

#[test]
fn foreign_identity_and_capacity_fail_closed(){
    let mut a=PlacementArena::<i64,1,1>::new(1,2,3).unwrap();
    let s=a.reserve().unwrap();
    for (actor,incarnation,arena) in [(9,2,3),(1,9,3),(1,2,9)] {
        let mut b=PlacementArena::<i64,1,1>::new(actor,incarnation,arena).unwrap();
        assert_eq!(b.initialize::<()>(s,|_|panic!("foreign")),Err(InitError::Placement(PlacementError::Foreign)));
        assert_eq!(b.free(s),Err(PlacementError::Foreign));
    }
    assert!(PlacementArena::<i64,0,1>::new(1,2,3).is_err());
    assert!(PlacementArena::<i64,65,1>::new(1,2,3).is_err());
    assert!(PlacementArena::<i64,1,1>::new(0,2,3).is_err());
    let mut empty=PlacementArena::<i64,1,0>::new(1,2,3).unwrap();
    assert_eq!(empty.reserve(),Err(PlacementError::Exhausted));
}

// Exhaust all sequences of six commands at depth six against a separate
// abstract state machine. Replay from a fresh arena to avoid cloning authority.
#[test]
fn bounded_lifecycle_refinement(){
    #[derive(Clone,Copy,PartialEq,Eq)] enum State{Free,Reserved,Live}
    const ALPHABET:usize=6;
    for mut word in 0..ALPHABET.pow(6) {
        let mut a=PlacementArena::<i64,2,1>::new(1,2,3).unwrap();
        let mut state=State::Free;
        let mut storage=None;let mut object=None;
        let mut stale_storage=None;let mut stale_object=None;
        for _ in 0..6 {
            match word%ALPHABET {
                0=>{let r=a.reserve();assert_eq!(r.is_ok(),state==State::Free);if let Ok(s)=r{storage=Some(s);state=State::Reserved;}},
                1=>{if let Some(s)=storage{let r=a.initialize(s,|d|{d.write(0,21)?;d.write(1,42)});assert_eq!(r.is_ok(),state==State::Reserved);if let Ok(o)=r{object=Some(o);state=State::Live;}}},
                2=>{if let Some(s)=storage{let r=a.initialize(s,|d|d.write(0,9));assert!(r.is_err());}},
                3=>{if let Some(o)=object{let r=a.destroy(o);assert_eq!(r.is_ok(),state==State::Live);if r.is_ok(){state=State::Reserved;stale_object=Some(o);}}},
                4=>{if let Some(s)=storage{let r=a.free(s);assert_eq!(r.is_ok(),state==State::Reserved);if r.is_ok(){state=State::Free;stale_storage=Some(s);}}},
                5=>{if let Some(o)=object{let r=a.read(o,1);assert_eq!(r.is_ok(),state==State::Live);if let Ok(v)=r{assert_eq!(*v,42);}}},
                _=>unreachable!(),
            }
            assert_eq!(a.reserved_count(),usize::from(state!=State::Free));
            assert_eq!(a.live_count(),usize::from(state==State::Live));
            if let Some(s)=stale_storage{assert_eq!(a.free(s),Err(PlacementError::StaleStorage));}
            if let Some(o)=stale_object{assert!(a.read(o,0).is_err());}
            word/=ALPHABET;
        }
    }
}
