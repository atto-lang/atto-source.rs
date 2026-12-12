use atto_compiler::actor_placement::{InitError,PlacementArena,PlacementError};
use std::cell::Cell;

#[derive(Debug)]
struct Log { count: Cell<usize>, items: Cell<[u8;32]> }
impl Log {
    fn new()->Self { Self{count:Cell::new(0),items:Cell::new([0;32])} }
    fn push(&self,id:u8){let i=self.count.get();let mut a=self.items.get();a[i]=id;self.items.set(a);self.count.set(i+1);}
    fn expect(&self,expected:&[u8]){assert_eq!(&self.items.get()[..self.count.get()],expected);}
}
#[derive(Debug)]
struct Owned<'a>{id:u8,log:&'a Log,panic:bool}
impl Drop for Owned<'_>{fn drop(&mut self){self.log.push(self.id);if self.panic{panic!("injected drop failure");}}}
fn field(log:&Log,id:u8)->Owned<'_>{Owned{id,log,panic:false}}

#[test]
fn reverse_cleanup_for_every_partial_boundary(){
    for count in 0..=3{
        let log=Log::new();
        let mut arena=PlacementArena::<Owned<'_>,3,1>::new(1,2,3).unwrap();
        let s=arena.reserve().unwrap();
        assert_eq!(arena.initialize(s,|d|{
            for i in 0..count {d.write(i,field(&log,(i+1) as u8)).unwrap();}
            Err("constructor")
        }),Err(InitError::Constructor("constructor")));
        let expected:Vec<_>=(1..=count as u8).rev().collect();
        log.expect(&expected);
        assert_eq!(arena.live_count(),0);
        assert_eq!(arena.reserved_count(),1);
        arena.free(s).unwrap();drop(arena);log.expect(&expected);
    }
}
#[test]
fn denied_write_returns_ownership_and_reconstruction_drops_once(){
    let log=Log::new();
    let mut arena=PlacementArena::<Owned<'_>,2,1>::new(1,2,3).unwrap();
    let s=arena.reserve().unwrap();
    let first=arena.initialize(s,|d|{
        let (error,returned)=d.write_owned(1,field(&log,9)).unwrap_err();
        assert_eq!(error,PlacementError::FieldOrder);log.expect(&[]);
        drop(returned);log.expect(&[9]);
        d.write(0,field(&log,1))?;d.write(1,field(&log,2))
    }).unwrap();
    assert_eq!(arena.read(first,0).unwrap().id,1);
    arena.destroy(first).unwrap();log.expect(&[9,2,1]);
    let second=arena.initialize(s,|d|{d.write(0,field(&log,3))?;d.write(1,field(&log,4))}).unwrap();
    assert!(arena.read(first,0).is_err());assert_eq!(arena.read(second,1).unwrap().id,4);
    drop(arena);log.expect(&[9,2,1,4,3]);
}
#[test]
fn panicking_destructor_quarantines_slot_and_drains_remainder(){
    let log=Log::new();
    let mut arena=PlacementArena::<Owned<'_>,3,2>::new(1,2,3).unwrap();
    let s=arena.reserve().unwrap();
    let first=arena.initialize(s,|d|{
        d.write(0,field(&log,1))?;
        d.write(1,Owned{id:2,log:&log,panic:true})?;
        d.write(2,field(&log,3))
    }).unwrap();
    let sibling=arena.reserve().unwrap();
    let peer=arena.initialize(sibling,|d|{d.write(0,field(&log,4))?;d.write(1,field(&log,5))?;d.write(2,field(&log,6))}).unwrap();
    let failed=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||arena.destroy(first)));
    assert!(failed.is_err());log.expect(&[3,2,1]);
    assert!(arena.read(first,0).is_err());
    assert_eq!(arena.free(s),Err(PlacementError::WrongPhase));
    assert_eq!(arena.initialize::<()>(s,|_|panic!("poisoned")),Err(InitError::Placement(PlacementError::WrongPhase)));
    assert_eq!(arena.reserve(),Err(PlacementError::Exhausted));
    assert_eq!(arena.read(peer,1).unwrap().id,5);
    drop(arena);log.expect(&[3,2,1,6,5,4]);
}
#[test]
fn constructor_unwind_cleans_in_reverse(){
    let log=Log::new();
    let mut arena=PlacementArena::<Owned<'_>,3,1>::new(1,2,3).unwrap();
    let s=arena.reserve().unwrap();
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let _=arena.initialize::<()>(s,|d|{
            d.write(0,field(&log,1)).unwrap();
            d.write(1,field(&log,2)).unwrap();
            panic!("constructor panic");
        });
    }));
    assert!(result.is_err());log.expect(&[2,1]);
    assert_eq!(arena.live_count(),0);
    arena.free(s).unwrap();drop(arena);log.expect(&[2,1]);
}

#[test]
fn exhaustive_single_destructor_fault_boundaries() {
    // Every prefix of a six-field reservation; every initialized field can
    // be the one failing destructor. Exercise explicit failure, incomplete
    // success and full published destruction. Compare exact reverse trace.
    let mut cases = 0;
    for count in 1..=6 {
        for fail in 0..count {
            for mode in 0..3 {
                if (mode == 1 && count == 6) || (mode == 2 && count != 6) {
                    continue;
                }
                let log = Log::new();
                let mut arena = PlacementArena::<Owned<'_>, 6, 1>::new(1, 2, 3).unwrap();
                let s = arena.reserve().unwrap();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let init = arena.initialize(s, |d| {
                        for i in 0..count {
                            d.write(i, Owned { id: (i + 1) as u8, log: &log, panic: i == fail }).unwrap();
                        }
                        if mode == 0 { Err("failure") } else { Ok(()) }
                    });
                    if mode == 2 {
                        arena.destroy(init.unwrap()).unwrap();
                    }
                }));
                assert!(result.is_err(), "count={count} fail={fail} mode={mode}");
                let expected: Vec<_> = (1..=count as u8).rev().collect();
                log.expect(&expected);
                assert_eq!(arena.live_count(), 0);
                assert_eq!(arena.reserved_count(), 1);
                assert_eq!(arena.free(s), Err(PlacementError::WrongPhase));
                assert_eq!(arena.reserve(), Err(PlacementError::Exhausted));
                assert_eq!(arena.initialize::<()>(s, |_| panic!("quarantined slot")), Err(InitError::Placement(PlacementError::WrongPhase)));
                drop(arena);
                log.expect(&expected);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 42);
}


#[test]
fn arena_teardown_drains_every_slot_after_one_destructor_unwind() {
    // A single unwinding destructor must not strand initialized siblings.
    // Do not assume a language-level inter-slot drop order; assert each
    // slot's reverse order and exact-once consumption independently.
    for failing_slot in 0..3 {
        for failing_field in 0..3 {
            let log = Log::new();
            let mut arena = PlacementArena::<Owned<'_>, 3, 3>::new(1, 2, 3).unwrap();
            for slot in 0..3 {
                let storage = arena.reserve().unwrap();
                arena.initialize(storage, |d| {
                    for field in 0..3 {
                        d.write(field, Owned {
                            id: (slot * 3 + field + 1) as u8,
                            log: &log,
                            panic: slot == failing_slot && field == failing_field,
                        })?;
                    }
                    Ok::<(), PlacementError>(())
                }).unwrap();
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(arena)));
            assert!(result.is_err());
            assert_eq!(log.count.get(), 9);
            let entries = log.items.get();
            for slot in 0..3 {
                let low = (slot * 3 + 1) as u8;
                let actual: Vec<_> = entries[..9].iter().copied()
                    .filter(|id| *id >= low && *id < low + 3).collect();
                assert_eq!(actual, vec![low + 2, low + 1, low]);
            }
        }
    }
}

#[test]
fn incomplete_owned_initialization_can_retry_without_retaining_old_fields() {
    for count in 0..3 {
        let log = Log::new();
        let mut arena = PlacementArena::<Owned<'_>, 3, 1>::new(1, 2, 3).unwrap();
        let storage = arena.reserve().unwrap();
        assert_eq!(arena.initialize(storage, |d| {
            for i in 0..count {
                d.write(i, field(&log, (i + 1) as u8))?;
            }
            Ok::<(), PlacementError>(())
        }), Err(InitError::Placement(PlacementError::Incomplete)));
        let mut expected: Vec<_> = (1..=count as u8).rev().collect();
        log.expect(&expected);
        assert_eq!(arena.live_count(), 0);
        assert_eq!(arena.reserved_count(), 1);
        let object = arena.initialize(storage, |d| {
            for i in 0..3 { d.write(i, field(&log, (i + 4) as u8))?; }
            Ok::<(), PlacementError>(())
        }).unwrap();
        for i in 0..3 { assert_eq!(arena.read(object, i).unwrap().id, (i + 4) as u8); }
        arena.destroy(object).unwrap();
        expected.extend([6, 5, 4]);
        log.expect(&expected);
        assert!(arena.read(object, 0).is_err());
        arena.free(storage).unwrap();
        drop(arena);
        log.expect(&expected);
    }
}
