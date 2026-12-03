//! Allocator-level parity with Java ActorSlabStoragePlacementTest.
#![allow(dead_code)]
#[path = "../src/actor_slab_heap.rs"]
mod slab;
use slab::{ActorSlabHeap, Config, Handle32, Ref32, SlabError};

#[test]
fn placement_words_are_four_bytes_and_heap_relative() {
    assert_eq!(core::mem::size_of::<Ref32>(), 4);
    assert_eq!(core::mem::size_of::<Handle32>(), 4);
    let mut a = ActorSlabHeap::new(Config::new(65536, 65536)).unwrap();
    let mut b = ActorSlabHeap::new(Config::new(65536, 65536)).unwrap();
    let x = a.allocate(16, 8).unwrap();
    let y = b.allocate(16, 8).unwrap();
    assert_eq!(x.word(), y.word());
    a.bytes_mut(x, 8).unwrap().copy_from_slice(&17i64.to_le_bytes());
    b.bytes_mut(y, 8).unwrap().copy_from_slice(&29i64.to_le_bytes());
    assert_eq!(a.bytes(x, 8).unwrap(), &17i64.to_le_bytes());
    assert_eq!(b.bytes(y, 8).unwrap(), &29i64.to_le_bytes());
    assert_eq!(Ref32::from_word(u32::from_le_bytes(x.word().to_le_bytes())), Some(x));
}

#[test]
fn placement_offset_reuse_requires_lifetime_proof() {
    let mut cfg = Config::new(65536, 65536);
    cfg.commit_granule = 4096;
    cfg.handle_capacity = 1;
    cfg.handle_generation_bits = 3;
    let mut heap = ActorSlabHeap::new(cfg).unwrap();
    let anchor = heap.allocate(16, 8).unwrap();
    let old = heap.allocate(16, 8).unwrap();
    heap.free(old).unwrap();
    let reused = heap.allocate(16, 8).unwrap();
    assert_eq!(old, reused);
    heap.free(reused).unwrap();
    let first = heap.allocate_handle(16, 8).unwrap();
    heap.free_handle(first).unwrap();
    let next = heap.allocate_handle(16, 8).unwrap();
    assert_ne!(first, next);
    assert_eq!(heap.resolve_handle(first), Err(SlabError::StaleHandle));
    assert!(heap.resolve_handle(next).is_ok());
    heap.free_handle(next).unwrap();
    heap.free(anchor).unwrap();
    assert_eq!(heap.stats().live_objects, 0);
}
