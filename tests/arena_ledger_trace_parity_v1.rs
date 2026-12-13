#[path = "../src/actor_arena.rs"]
mod actor_arena;
use actor_arena::{ArenaError, ArenaHandle, FixedActorArena};

#[test]
fn exhaustive_six_step_slot_lifecycle() {
    let mut steps=0;
    let mut stale_checks=0;
    for trace in 0usize..4096 {
        let mut arena=FixedActorArena::<u64,2>::new(1,1,1).unwrap();
        let mut live: [Option<(ArenaHandle,u64)>;2]=[None,None];
        let mut stale: [Option<ArenaHandle>;2]=[None,None];
        let mut ops=trace;
        for step in 0..6 {
            let op=ops%4; ops/=4;
            match op {
                0 => {
                    let val=step as u64+1;
                    if let Some(slot)=live.iter().position(Option::is_none) {
                        let h=arena.try_insert(val).unwrap();
                        assert_eq!(h.slot(),slot);
                        live[slot]=Some((h,val));
                    } else { assert_eq!(arena.try_insert(val),Err((ArenaError::CapacityExhausted,val))); }
                }
                1|2 => {
                    let slot=op-1;
                    if let Some((h,val))=live[slot].take() {
                        assert_eq!(arena.take(h),Ok(val));
                        stale[slot]=Some(h);
                    }
                }
                _ => {
                    for h in stale.iter().flatten() {
                        assert_eq!(arena.take(*h),Err(ArenaError::StaleGeneration));
                        stale_checks+=1;
                    }
                }
            }
            assert_eq!(arena.len(),live.iter().flatten().count());
            for (h,val) in live.iter().flatten() { assert_eq!(arena.get(*h),Ok(val)); }
            steps+=1;
        }
    }
    assert_eq!(steps,24576);
    println!("ARENA_TRACE_PARITY_PASS traces=4096 steps={steps} stale_checks={stale_checks}");
}

#[test]
fn identity_and_mutation_preserve_other_slots() {
    let mut arena = FixedActorArena::<u64, 2>::new(7, 11, 13).unwrap();
    assert!(arena.is_empty());
    assert_eq!(arena.capacity(), 2);
    let a = arena.try_insert(21).unwrap();
    let b = arena.try_insert(42).unwrap();
    assert_eq!((a.actor_id(), a.incarnation(), a.arena_id()), (7, 11, 13));
    assert_eq!((b.actor_id(), b.incarnation(), b.arena_id()), (7, 11, 13));
    *arena.get_mut(a).unwrap() = 99;
    assert_eq!(arena.get(a), Ok(&99));
    assert_eq!(arena.get(b), Ok(&42));
    assert_eq!(arena.take(a), Ok(99));
    let successor = arena.try_insert(17).unwrap();
    assert_eq!(successor.slot(), a.slot());
    assert_eq!(arena.get_mut(a), Err(ArenaError::StaleGeneration));
    assert_eq!(arena.get(successor), Ok(&17));
    assert_eq!(arena.take(successor), Ok(17));
    assert_eq!(arena.take(b), Ok(42));
    assert!(arena.is_empty());
}
