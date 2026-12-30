//! Trusted fixture host. Only control words travel over the test pipe.
//! One delivery per route, one fixed incarnation per actor, no dynamic routing.
//! The guest has no access to the pipe or the native address.
#![allow(dead_code)]
#[path = "../../src/actor_arena.rs"]
mod actor_arena;
use actor_arena::{
    transfer::{Buffer, Mailbox},
    ArenaHandle, FixedActorArena,
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
const N: usize = 100 * 1024 * 1024;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
static ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static TARGET: AtomicUsize = AtomicUsize::new(0);
static LENGTH: AtomicUsize = AtomicUsize::new(0);
static WATCH: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
struct Meter;
// SAFETY: delegate unchanged layouts and pointers to System. Counters never
// allocate, panic or reenter the allocator. Default realloc uses alloc/dealloc.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            ALLOCATED.fetch_add(l.size(), SeqCst);
            if WATCH.load(SeqCst) == l.size() {
                TARGET.store(p as usize, SeqCst);
            }
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if l.size() == LENGTH.load(SeqCst) && p as usize == TARGET.load(SeqCst) {
            FREES.fetch_add(1, SeqCst);
        }
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static HEAP: Meter = Meter;
type Arena = FixedActorArena<Buffer, 1>;
struct Delivery {
    actor: usize,
    arena: Arena,
    key: ArenaHandle,
    address: usize,
}
impl Delivery {
    fn check(&self, mask: u8) {
        let bytes = self.arena.get(self.key).unwrap().bytes();
        assert_eq!(bytes.len(), LENGTH.load(SeqCst));
        assert_eq!(bytes.as_ptr() as usize, self.address);
        assert_eq!(FREES.load(SeqCst), 0);
        for (i, b) in bytes.iter().enumerate() {
            assert_eq!(*b, mask, "byte {i}");
        }
    }
}
// The external driver holds admission until the Wasm instance has retired.
fn barrier(event: &str, reply: &str, id: usize) -> bool {
    println!("{event} {id}");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    if event == "ready" && line == format!("stop {id}\n") {
        return false;
    }
    assert_eq!(line, format!("{reply} {id}\n"));
    true
}

fn main() {
    let mut args = std::env::args().skip(1);
    let guest = args.next().unwrap();
    let wasm = args.next().unwrap();
    let scheduled = args.next().as_deref() == Some("--scheduled");
    let mut admitted = None;
    let mut child = Command::new("node")
        .arg(guest)
        .arg(wasm)
        .args(scheduled.then_some("--scheduled"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let mut arenas: Vec<_> = (1..=3).map(|i| Some(Arena::new(i, 1, 1).unwrap())).collect();
    let mut boxes: Vec<_> = arenas.iter().map(|a| Mailbox::new(a.as_ref().unwrap(), N)).collect();
    let start = ALLOCATED.load(SeqCst);
    let mut requested = false;
    let mut address = 0;
    let mut length = 0;
    let mut active: Option<Delivery> = None;
    let mut next = 0;
    let mut complete = false;
    let mut transformed = false;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        let mut words = line.split_whitespace();
        let op = words.next().unwrap();
        let id = words.next().unwrap().parse::<usize>().unwrap();
        let seq = words.next().unwrap().parse::<i64>().unwrap();
        let arg = words.next().unwrap().parse::<i64>().unwrap();
        assert!(words.next().is_none());
        let mut stopped = false;
        let result = (|| -> Option<i64> {
            if scheduled && op == "retired" && admitted == Some(id) && seq == 0 && arg == 0
                && active.is_none() && (next == id + 1 || (id == 2 && complete))
            {
                assert!(barrier("done", "release", id));
                admitted = None;
                return Some(0);
            }
            if complete || seq != 0 || id >= 3 {
                return None;
            }
            if op == "allocate" && id == 0 && requested && boxes[0].queued_messages() == 1 {
                let before = ALLOCATED.load(SeqCst);
                let len = usize::try_from(arg).ok()?;
                assert_eq!(boxes[0].try_send_zeroed(len), Err(actor_arena::transfer::Error::Full));
                assert_eq!(ALLOCATED.load(SeqCst), before);
                return Some(0);
            }
            if op == "allocate" && id == 0 && !requested {
                requested = true;
                let Ok(len) = usize::try_from(arg) else { return Some(0) };
                // Observe the allocator only during this request. The mailbox never
                // exposes a pending buffer to the sender or measurement code.
                WATCH.store(len, SeqCst);
                let admission = boxes[0].try_send_zeroed(len);
                WATCH.store(0, SeqCst);
                if admission.is_err() {
                    assert_eq!(TARGET.load(SeqCst), 0);
                    return Some(0);
                }
                length = len;
                address = TARGET.load(SeqCst);
                assert_ne!(address, 0);
                LENGTH.store(length, SeqCst);
                return Some(1);
            }
            if op == "accept" && length > 0 && id == next && active.is_none() && boxes[id].queued_bytes() == length {
                if scheduled {
                    if admitted.is_some() { return None; }
                    if !barrier("ready", "run", id) {
                        stopped = true;
                        return None;
                    }
                    admitted = Some(id);
                }
                let arena = arenas[id].as_mut()?;
                let key = boxes[id].accept(arena).ok()??;
                let delivery = Delivery {
                    actor: id,
                    arena: arenas[id].take()?,
                    key,
                    address,
                };
                delivery.check(if id == 2 { 165 } else { 0 });
                active = Some(delivery);
                return Some(length as i64);
            }
            let d = active.as_mut()?;
            if id != d.actor {
                return None;
            }
            match op {
                "byte" => Some(*d.arena.get(d.key).ok()?.bytes().get(usize::try_from(arg).ok()?)? as i64),
                "xor" if id == 1 && !transformed => {
                    let mask = u8::try_from(arg).ok()?;
                    for b in d.arena.get_mut(d.key).ok()?.bytes_mut() {
                        *b ^= mask;
                    }
                    transformed = true;
                    Some(0)
                }
                "forward" if id < 2 && arg == length as i64 => {
                    boxes[id + 1].send(&mut d.arena, d.key).ok()?;
                    assert!(d.arena.is_empty());
                    drop(active.take());
                    next += 1;
                    Some(0)
                }
                "finish" if id == 2 => {
                    d.check(165);
                    drop(active.take());
                    complete = true;
                    Some(0)
                }
                _ => None,
            }
        })();
        if stopped {
            // The driver cancelled the suspended receive before acceptance.
            // Shut down this incarnation with the payload still in escrow.
            assert_eq!(FREES.load(SeqCst), 0);
            boxes[id].close();
            assert!(matches!(boxes[id].accept(arenas[id].as_mut().unwrap()),
                Err(actor_arena::transfer::Error::Closed)));
            assert!(boxes.iter().all(|m| m.queued_bytes() == 0 && m.queued_messages() == 0));
            assert_eq!(FREES.load(SeqCst), 1);
            child.kill().unwrap();
            child.wait().unwrap();
            println!("stopped {id}");
            return;
        }
        writeln!(pipe, "{}", result.unwrap_or(-1)).unwrap();
        pipe.flush().unwrap();
    }
    assert!(child.wait().unwrap().success());
    assert!(requested);
    if length == 0 {
        assert!(boxes.iter().all(|m| m.queued_messages() == 0 && m.queued_bytes() == 0));
        assert!(ALLOCATED.load(SeqCst) - start < 65536);
        assert_eq!(FREES.load(SeqCst), 0);
        println!("denied before payload allocation");
        return;
    }
    assert!(complete && transformed && active.is_none() && admitted.is_none());
    let traffic = ALLOCATED.load(SeqCst) - start - length;
    assert!(traffic < 1024 * 1024);
    assert_eq!(FREES.load(SeqCst), 1);
    println!("host allocation traffic excluding payload: {traffic} bytes, payload frees: 1");
    assert!(boxes.iter().all(|m| m.queued_bytes() == 0));
    assert!(arenas.iter().all(Option::is_none));
    println!("verified {length} host bytes at one address across three actor deliveries");
}
