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
