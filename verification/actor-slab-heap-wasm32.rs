// Standalone wasm32 execution of the actual production allocator.
#[path = "../src/actor_slab_heap.rs"]
#[allow(dead_code)]
mod actor_slab_heap;
use actor_slab_heap::{ActorSlabHeap, Config, SlabError, HEADER_BYTES};
#[no_mangle]
pub extern "C" fn probe_width() -> u32 {
    assert_eq!(usize::BITS, 32);
    let reserve = 0xffff_f000usize;
    let mut c = Config::new(reserve, 64 * 1024);
    c.commit_granule = usize::MAX;
    let mut h = ActorSlabHeap::new(c).unwrap();
    assert_eq!(h.allocate(reserve, 8), Err(SlabError::OutOfMemory));
    assert_eq!(h.allocate(reserve - HEADER_BYTES, 8), Err(SlabError::BudgetExceeded));
    assert_eq!(h.stats().committed_bytes, 0);
    let raw = h.allocate(16, 8).unwrap();
    assert_eq!(h.stats().committed_bytes, 64 * 1024);
    h.free(raw).unwrap();
    c.handle_capacity = 1 << 29;
    assert!(matches!(ActorSlabHeap::new(c), Err(SlabError::InvalidConfig)));
    c.handle_capacity += 1;
    assert!(matches!(ActorSlabHeap::new(c), Err(SlabError::InvalidConfig)));
    1
}
#[no_mangle]
pub extern "C" fn probe_mixed() -> u32 {
    let mut cases = 0;
    for size in [16,40,2048,3000,8192] {
        for cap in [1,2,4] {
            let mut c = Config::new(1 << 20, 1 << 20);
            c.handle_capacity = cap;
            c.handle_generation_bits = 2;
            let mut h = ActorSlabHeap::new(c).unwrap();
            let x = h.allocate_handle(size,8).unwrap();
            let r = h.resolve_handle(x).unwrap();
            h.bytes_mut(r,1).unwrap()[0] = 42;
            let before = h.stats();
            assert_eq!(h.free(r),Err(SlabError::InvalidRef));
            assert_eq!(h.stats(),before);
            assert_eq!(h.bytes(r,1).unwrap(), &[42]);
            h.free_handle(x).unwrap();
            let next = h.allocate(size,8).unwrap();
            assert_eq!(h.free_handle(x),Err(SlabError::StaleHandle));
            assert_eq!(h.bytes(next,1).unwrap(), &[0]);
            h.free(next).unwrap();
            cases += 1;
        }
    }
    cases
}
#[no_mangle]
pub extern "C" fn probe_goldens() -> u32 {
    let v1: Vec<u32> = include_str!("../tests/fixtures/actor_slab_heap_golden_v1.txt").split_whitespace().map(|w|w.parse().unwrap()).collect();
    let v3: Vec<u32> = include_str!("../tests/fixtures/actor_slab_heap_golden_v3.txt").split_whitespace().map(|w|w.parse().unwrap()).collect();
    assert_eq!(actor_slab_heap::conformance::golden_script_v1(),v1);
    assert_eq!(actor_slab_heap::conformance::golden_script_v2(),v3);
    v3.len() as u32
}

// Exercise the same reservation contract in 32-bit address arithmetic.
#[no_mangle]
pub extern "C" fn probe_metadata() -> u32 {
    let reserve = 1 << 20;
    let charge = reserve / 4096 * 48;
    let c = Config::new(reserve,reserve);
    let raw = ActorSlabHeap::new_with_ownership_metadata_budget(c,0).unwrap();
    assert_eq!(raw.ownership_metadata_bytes(),0);
    assert_eq!(raw.ownership_metadata_reservation_bytes(),0);
    let c = Config { handle_capacity: 4, handle_generation_bits: 2, ..c };
    assert!(matches!(ActorSlabHeap::new_with_ownership_metadata_budget(c,charge-1),Err(SlabError::BudgetExceeded)));
    let mut h = ActorSlabHeap::new_with_ownership_metadata_budget(c,charge).unwrap();
    assert_eq!(h.ownership_metadata_reservation_bytes(),charge);
    assert_eq!(h.ownership_metadata_bytes(),48);
    let x = h.allocate_handle(8192,8).unwrap();
    assert!(h.ownership_metadata_bytes() > 48 && h.ownership_metadata_bytes() <= charge);
    h.free_handle(x).unwrap();
    h.retire();
    assert_eq!(h.ownership_metadata_bytes(),0);
    assert_eq!(h.ownership_metadata_reservation_bytes(),0);
    1
}

#[no_mangle]
pub extern "C" fn probe_fixed_metadata() -> u32 {
    let reserve = 1 << 20;
    let charge = reserve / 4096 * 48;
    let c = Config::new(reserve, reserve);
    let raw = ActorSlabHeap::new_with_ownership_metadata_profile(c, 0, true).unwrap();
    assert_eq!(raw.ownership_metadata_bytes(), 0);
    let c = Config { handle_capacity: 4, handle_generation_bits: 2, ..c };
    assert!(matches!(ActorSlabHeap::new_with_ownership_metadata_profile(c, charge-1, true), Err(SlabError::BudgetExceeded)));
    let mut h = ActorSlabHeap::new_with_ownership_metadata_profile(c, charge, true).unwrap();
    assert_eq!(h.ownership_metadata_bytes(), charge);
    let mut handles = Vec::new();
    for i in 1..=4 {
        handles.push(h.allocate_handle(8192*i, 8).unwrap());
        assert_eq!(h.ownership_metadata_bytes(), charge);
    }
    for x in handles { h.free_handle(x).unwrap(); }
    assert_eq!(h.ownership_metadata_bytes(), charge);
    h.retire();
    assert_eq!(h.ownership_metadata_bytes(), 0);
    1
}

#[no_mangle]
pub extern "C" fn probe_scoped_heap() -> u32 {
    let c = Config { handle_capacity: 1, handle_generation_bits: 2, ..Config::new(1<<20,1<<20) };
    let mut a = ActorSlabHeap::new(c).unwrap();
    let mut b = ActorSlabHeap::new(c).unwrap();
    let x = a.allocate_scoped_handle(16,8).unwrap();
    let y = b.allocate_scoped_handle(16,8).unwrap();
    assert_eq!(x.word(),y.word());
    let before = b.stats();
    assert_eq!(b.resolve_scoped_handle(&x),Err(SlabError::InvalidRef));
    assert_eq!(b.free_scoped_handle(&x),Err(SlabError::InvalidRef));
    assert_eq!(b.stats(),before);
    assert!(b.resolve_scoped_handle(&y).is_ok());
    let alias = x.clone();
    a.free_scoped_handle(&x).unwrap();
    let z = a.allocate_scoped_handle(16,8).unwrap();
    assert_eq!(a.free_scoped_handle(&alias),Err(SlabError::StaleHandle));
    assert!(a.resolve_scoped_handle(&z).is_ok());
    a.retire();
    assert_eq!(a.resolve_scoped_handle(&z),Err(SlabError::Retired));
    drop(a);
    let mut restarted = ActorSlabHeap::new(c).unwrap();
    let fresh = restarted.allocate_scoped_handle(16,8).unwrap();
    assert_eq!(fresh.word(),x.word());
    assert_eq!(restarted.free_scoped_handle(&x),Err(SlabError::InvalidRef));
    assert!(restarted.resolve_scoped_handle(&fresh).is_ok());
    1
}
