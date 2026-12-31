//! Standalone, single-threaded allocation audit. Build with rustc as a binary.
//! Count allocator traffic, not CPU stores or copies into pre-existing memory.
#![allow(dead_code)]
#[path = "../src/actor_arena.rs"]
mod actor_arena;
use actor_arena::{
    transfer::{Buffer, Mailbox},
    FixedActorArena,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

const N: usize = 100 * 1024 * 1024;
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static TARGET: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
struct Meter;
// SAFETY: delegate unchanged layouts and pointers to System. Counters never
// allocate, panic or reenter the allocator. Default realloc uses alloc/dealloc.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            ALLOCATED.fetch_add(l.size(), SeqCst);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.size() == N && p as usize == TARGET.load(SeqCst) {
            FREES.fetch_add(1, SeqCst);
        }
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static HEAP: Meter = Meter;
type Arena = FixedActorArena<Buffer, 1>;
fn main() {
    let mut a = Arena::new(1, 1, 1).unwrap();
    let mut b = Arena::new(2, 1, 1).unwrap();
    let mut c = Arena::new(3, 1, 1).unwrap();
    let mut ab = Mailbox::new(&b, N);
    let mut bc = Mailbox::new(&c, N);
    let bytes = vec![0x4b; N].into_boxed_slice();
    let address = bytes.as_ptr() as usize;
    TARGET.store(address, SeqCst);
    // A deliberately deep copy must register as payload-sized traffic.
    let start = ALLOCATED.load(SeqCst);
    let control = std::hint::black_box(bytes.clone());
    assert_ne!(control.as_ptr(), bytes.as_ptr());
    let copied = ALLOCATED.load(SeqCst) - start;
    assert!(copied >= N);
    drop(control);
    let h = a.try_insert(Buffer::new(bytes)).unwrap();
    let start = ALLOCATED.load(SeqCst);
    drop(ab.send(&mut a, h).unwrap());
    drop(a);
    let k = ab.accept(&mut b).unwrap().unwrap();
    let buf = b.get_mut(k).unwrap();
    assert_eq!(buf.bytes().as_ptr() as usize, address);
    for x in buf.bytes_mut() {
        assert_eq!(*x, 0x4b);
        *x ^= 0xff;
    }
    drop(bc.send(&mut b, k).unwrap());
    drop(b);
    let k = bc.accept(&mut c).unwrap().unwrap();
    let buf = c.get(k).unwrap();
    assert_eq!(buf.bytes().as_ptr() as usize, address);
    assert!(buf.bytes().iter().all(|&x| x == 0xb4));
    assert_eq!(FREES.load(SeqCst), 0);
    drop(c);
    let traffic = ALLOCATED.load(SeqCst) - start;
    assert_eq!(FREES.load(SeqCst), 1);
    assert!(traffic < 1024, "unexpected handoff allocation: {traffic}");
    println!("payload={N} control_allocated={copied} handoff_allocated={traffic} payload_frees=1");
}
