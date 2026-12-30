//! Linux/glibc probe compiled separately so the normal fixture keeps its allocator.
use super::activation;
use std::alloc::{GlobalAlloc, Layout, System};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static BLOCKS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Counted = Counted;
struct Counted;

// SAFETY: Forward unchanged pointers and layouts to System. No locks,
// allocations or panicking code in callbacks. Sample only at quiescence.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            BLOCKS.fetch_add(1, Relaxed);
            BYTES.fetch_add(layout.size(), Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        BLOCKS.fetch_sub(1, Relaxed);
        BYTES.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, size) };
        if !p.is_null() {
            BYTES.fetch_add(size.wrapping_sub(layout.size()), Relaxed);
        }
        p
    }
}

fn live() -> (usize, usize) {
    (BLOCKS.load(Relaxed), BYTES.load(Relaxed))
}

fn sample(tag: &str, cycle: usize) -> io::Result<(usize, usize, usize)> {
    let (blocks, bytes) = live();
    let fds = std::fs::read_dir("/proc/self/fd")?.count();
    let status = std::fs::read_to_string("/proc/self/status")?;
    let kib = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse::<usize>().ok())
            .expect("Linux memory metric")
    };
    println!(
        "FLEET {tag} cycle={cycle} blocks={blocks} bytes={bytes} fd={fds} rss_kib={} anon_kib={}",
        kib("VmRSS:"),
        kib("RssAnon:")
    );
    Ok((blocks, bytes, fds))
}

pub(super) fn run(root: &Path, op: i64) -> io::Result<()> {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> i32;
    }
    let dir = root.join("actors");
    println!("Testing allocation balance after each joined storage worker");
    let before = live();
    let mut probe = std::hint::black_box(vec![0u8; 4096]);
    probe.reserve_exact(4096);
    assert_eq!(live(), (before.0 + 1, before.1 + probe.capacity()));
    drop(probe);
    assert_eq!(live(), before);
    // A cold timed receive can initialize thread-local channel state.
    // Exercise that path without creating an actor, before taking the baseline.
    sample("cold", 0)?;
    {
        let (_tx, rx) = std::sync::mpsc::channel::<()>();
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_millis(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        );
    }
    let baseline = sample("baseline", 0)?;
    for cycle in 1..=4 {
        std::fs::create_dir(&dir)?;
        activation::fleet(&dir, op, "start")?;
        assert_eq!(sample("retired", cycle)?, baseline);
        activation::fleet(&dir, op, "resume")?;
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(sample("recovered", cycle)?, baseline);
    }
    // SAFETY: glibc accepts any padding size. A nonzero return means
    // pages were released. Neither this value nor an RSS delta gates CI.
    let released = unsafe { malloc_trim(0) };
    println!("FLEET malloc_trim={released}");
    assert_eq!(sample("after_trim", 4)?, baseline);
    Ok(())
}
