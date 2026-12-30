// Allocation authority only: not sealed state read/write arbitration.
#[path = "../src/actor_isolation_access_v1.rs"]
mod actor_isolation_access_v1;
use actor_isolation_access_v1::{ActorIsolationAccessV1, AllocationGrant};

fn replay(actions: &[usize]) {
    let mut gate = ActorIsolationAccessV1::new(1, 2, 3, 32).unwrap();
    let mut other = ActorIsolationAccessV1::new(1, 2, 3, 32).unwrap();
    let foreign = other.issue_allocation(0, 8).unwrap();
    let mut live: [Option<AllocationGrant>; 2] = [None, None];
    let mut stale: [Option<AllocationGrant>; 2] = [None, None];
    let mut retired = false;
    for &a in actions {
        let i = a % 2;
        match a {
            0 | 1 => {
                let result = gate.issue_allocation((i * 8) as u64, 8);
                assert_eq!(result.is_ok(), !retired && live[i].is_none());
                if let Ok(grant) = result { live[i] = Some(grant); }
            }
            2 | 3 => {
                if let Some(grant) = live[i].take() {
                    assert_eq!(gate.release(&grant).is_ok(), !retired);
                    stale[i] = Some(grant);
                }
            }
            4 => { gate.retire(); retired = true; }
            5 => {
                assert!(gate.checked_offset(&foreign, 1, 8).is_err());
                assert!(gate.release(&foreign).is_err());
            }
            _ => unreachable!(),
        }
        for j in 0..2 {
            if let Some(g) = &live[j] {
                let word = j as u32 + 1;
                assert_eq!(gate.checked_offset(g, word, 8).is_ok(), !retired);
                assert!(gate.checked_offset(g, word, 9).is_err());
                assert!(gate.checked_offset(g, 0, 8).is_err());
                assert!(gate.checked_offset(g, 2 - j as u32, 8).is_err());
            }
            if let Some(g) = &stale[j] {
                assert!(gate.checked_offset(g, j as u32 + 1, 8).is_err());
                assert!(gate.release(g).is_err());
            }
        }
    }
}
fn enumerate(actions: &mut [usize], at: usize, count: &mut usize) {
    if at == actions.len() { replay(actions); *count += 1; return; }
    for a in 0..6 {
        actions[at] = a;
        enumerate(actions, at + 1, count);
    }
}
#[test]
fn actual_allocation_grant_histories() {
    let mut count = 0;
    enumerate(&mut [0; 5], 0, &mut count);
    assert_eq!(count, 7776);
    println!("ACTUAL_ALLOCATION_GRANT_HISTORIES={count}");
}
