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
