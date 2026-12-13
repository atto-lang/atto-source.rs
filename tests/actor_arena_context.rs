use atto_compiler::actor_arena::{ArenaError, ConstructError, FixedActorArena};
use std::cell::Cell;

#[test]
fn bind_is_inert_and_failed_constructor_does_not_publish_or_consume_generation() {
    let mut arena=FixedActorArena::<u64,2>::new(3,7,9).unwrap();
    let calls=Cell::new(0);
    assert!(matches!(arena.bind_context(4,7,9),Err(ArenaError::WrongOwner)));
    assert!(matches!(arena.bind_context(3,8,9),Err(ArenaError::WrongIncarnation)));
    assert!(matches!(arena.bind_context(3,7,8),Err(ArenaError::WrongArena)));
    { let _bound = arena.bind_context(3,7,9).unwrap(); }
    assert!(arena.is_empty());
    let (a,b,c)={
        let mut factory=arena.bind_context(3,7,9).unwrap();
        assert_eq!(factory.try_make(|| {calls.set(calls.get()+1);Err("failed")}),
            Err(ConstructError::Constructor("failed")));
        let a=factory.try_make(|| {calls.set(calls.get()+1);Ok::<_,()>(17)}).unwrap();
        assert_eq!(a.generation(),1);
        let b=factory.try_make(|| {calls.set(calls.get()+1);Ok::<_,()>(25)}).unwrap();
        assert_eq!(factory.try_make(|| {calls.set(calls.get()+1);Ok::<_,()>(99)}),
            Err(ConstructError::Admission(ArenaError::CapacityExhausted)));
        assert_eq!(calls.get(),3);
        assert_eq!(factory.take(a),Ok(17));
        let c=factory.try_make(|| Ok::<_,()>(42)).unwrap();
        assert_eq!(a.slot(),c.slot());assert_ne!(a.generation(),c.generation());
        assert_eq!(factory.take(a),Err(ArenaError::StaleGeneration));
        (a,b,c)
    };
    assert_eq!(arena.len(),2);
    assert_eq!(arena.get(a),Err(ArenaError::StaleGeneration));
    assert_eq!(arena.get(b),Ok(&25));
    assert_eq!(arena.get(c),Ok(&42));
}

#[test]
fn failure_and_panic_drop_partial_rust_owned_values_before_slot_publication() {
    #[derive(Debug)]
    struct Field<'a>(&'a Cell<u32>);
    impl Drop for Field<'_> { fn drop(&mut self) {self.0.set(self.0.get()+1);} }
    let drops=Cell::new(0);
    let mut arena=FixedActorArena::<Field<'_>,1>::new(1,1,1).unwrap();
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut factory=arena.bind_context(1,1,1).unwrap();
        let result=factory.try_make(|| {
            let _partial=Field(&drops);
            Err::<Field<'_>,_>("constructor fault")
        });
        assert!(matches!(result,Err(ConstructError::Constructor("constructor fault"))));
        assert_eq!(drops.get(),1);
        let _=factory.try_make::<()>(|| {
            let _partial=Field(&drops);
            panic!("injected constructor panic")
        });
    }));
    assert!(result.is_err());
    assert_eq!(drops.get(),2);
    assert!(arena.is_empty());
    let mut factory=arena.bind_context(1,1,1).unwrap();
    let handle=factory.try_make(|| Ok::<_,()>(Field(&drops))).unwrap();
    assert_eq!(handle.generation(),1);
    drop(factory.take(handle).unwrap());
    assert_eq!(drops.get(),3);
}

#[test]
fn zero_capacity_never_invokes_constructor() {
    let mut arena=FixedActorArena::<u64,0>::new(1,1,1).unwrap();
    let mut factory=arena.bind_context(1,1,1).unwrap();
    assert_eq!(factory.try_make::<()>(|| panic!("must not invoke")),
        Err(ConstructError::Admission(ArenaError::CapacityExhausted)));
}
