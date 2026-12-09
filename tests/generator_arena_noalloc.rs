//! Calling-thread allocation interception for the dedicated host reference.
//! No claim about guest code, OS commitment, or allocations on other threads.
use atto_compiler::generator_frame::GuestArenaReference;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static CALLS: Cell<Option<usize>> = const { Cell::new(None) };
}
struct CountAlloc;
fn record() {
    let _ = CALLS.try_with(|c| {
        if let Some(n) = c.get() { c.set(Some(n.saturating_add(1))); }
    });
}
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record();
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record();
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record();
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}
#[global_allocator]
static ALLOC: CountAlloc = CountAlloc;

#[test]
fn arena_operations_do_not_allocate_after_initialization() {
    let mut arena = GuestArenaReference::new(8 + 16 * 184, 32).unwrap();
    let mut receipts = [None; 16];
    let mut seed = 123456789u32;
    CALLS.with(|c| c.set(Some(0)));
    for _ in 0..16384 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let i = ((seed >> 16) & 15) as usize;
        match (seed >> 24) & 7 {
            0..=3 => {
                if receipts[i].is_none() {
                    let class = ((seed >> 8) % 17) as u8;
                    if let Some(r) = arena.allocate(class) {
                        if class != 0 {
                            arena.write_slot(r, 0, u64::from(seed)).unwrap();
                            assert_eq!(arena.read_slot(r, 0), Some(u64::from(seed)));
                        }
                        receipts[i] = Some(r);
                    }
                }
            }
            4..=5 => {
                if let Some(r) = receipts[i].take() {
                    arena.close(r).unwrap();
                    assert_eq!(arena.close(r), None);
                }
            }
            6 => { arena.coalesce(); }
            _ => { arena.trim(); }
        }
        assert!(arena.audit_usage());
        std::hint::black_box(arena.usage());
    }
    for r in receipts.into_iter().flatten() { arena.close(r).unwrap(); }
    arena.trim();
    assert_eq!(arena.usage(), (0, 0, 0, 0));
    let calls = CALLS.with(|c| c.replace(None)).unwrap();
    assert_eq!(calls, 0, "arena hot operations allocated or reallocated");
}


#[test]
fn stable_arena_operations_do_not_allocate_after_initialization() {
    use atto_compiler::generator_frame::GuestStableArenaReference;
    let mut arena = GuestStableArenaReference::new(8 + 16 * 184, 32).unwrap();
    let mut receipts = [None; 16];
    let mut seed = 123456789u32;
    CALLS.with(|c| c.set(Some(0)));
    for step in 0..16384 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let i = ((seed >> 16) & 15) as usize;
        if let Some(r) = receipts[i].take() {
            arena.close(r).unwrap();
            assert_eq!(arena.close(r), None);
        } else {
            let class = ((seed >> 8) % 17) as u8;
            if let Some(r) = arena.allocate(class) {
                if class != 0 {
                    arena.write_slot(r, 0, u64::from(seed)).unwrap();
                    assert_eq!(arena.read_slot(r, 0), Some(u64::from(seed)));
                }
                receipts[i] = Some(r);
            }
        }
        if step % 7 == 0 { arena.trim_one(); }
        assert!(arena.audit());
        std::hint::black_box(arena.usage());
    }
    for r in receipts.into_iter().flatten() { arena.close(r).unwrap(); }
    while arena.trim_one() != 0 { assert!(arena.audit()); }
    assert_eq!(arena.usage(), (0,0,0,0));
    let calls = CALLS.with(|c| c.replace(None)).unwrap();
    assert_eq!(calls, 0, "stable arena operations allocated or reallocated");
}
