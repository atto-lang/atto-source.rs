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
fn pattern(i: usize) -> u8 {
    (i as u64).wrapping_mul(0x9e3779b97f4a7c15).to_be_bytes()[0]
}
struct Delivery {
    actor: usize,
    arena: Arena,
    key: ArenaHandle,
    address: usize,
}
impl Delivery {
    fn check(&self, mask: u8) {
        let bytes = self.arena.get(self.key).unwrap().bytes();
        assert_eq!(bytes.len(), N);
        assert_eq!(bytes.as_ptr() as usize, self.address);
        assert_eq!(FREES.load(SeqCst), 0);
        for (i, b) in bytes.iter().enumerate() {
            assert_eq!(*b, pattern(i) ^ mask);
        }
    }
}
fn main() {
    let mut args = std::env::args().skip(1);
    let mut child = Command::new("node")
        .arg(args.next().unwrap())
        .arg(args.next().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    let mut arenas: Vec<_> = (1..=3).map(|i| Some(Arena::new(i, 1, 1).unwrap())).collect();
    let mut boxes: Vec<_> = arenas.iter().map(|a| Mailbox::new(a.as_ref().unwrap(), N)).collect();
    let mut source = Arena::new(4, 1, 1).unwrap();
    let mut bytes = vec![0u8; N].into_boxed_slice();
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = pattern(i);
    }
    let address = bytes.as_ptr() as usize;
    TARGET.store(address, SeqCst);
    let start = ALLOCATED.load(SeqCst);
    let key = source.try_insert(Buffer::new(bytes)).unwrap();
    let mut initial = Some((source, key));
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
        let result = (|| -> Option<i64> {
            if complete || seq != 0 || id >= 3 {
                return None;
            }
            if op == "send" && id == 0 && arg == N as i64 {
                let (arena, key) = initial.as_mut()?;
                boxes[0].send(arena, *key).ok()?;
                drop(initial.take());
                return Some(0);
            }
            if op == "accept" && id == next && active.is_none() && boxes[id].queued_bytes() == N {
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
                return Some(N as i64);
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
                "forward" if id < 2 && arg == N as i64 => {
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
        writeln!(pipe, "{}", result.unwrap_or(-1)).unwrap();
        pipe.flush().unwrap();
    }
    assert!(child.wait().unwrap().success());
    assert!(complete && transformed && active.is_none() && initial.is_none());
    let traffic = ALLOCATED.load(SeqCst) - start;
    assert!(traffic < 1024 * 1024);
    assert_eq!(FREES.load(SeqCst), 1);
    println!("host allocation traffic after setup: {traffic} bytes, payload frees: 1");
    assert!(boxes.iter().all(|m| m.queued_bytes() == 0));
    assert!(arenas.iter().all(Option::is_none));
    println!("verified {N} host bytes at one address across three actor deliveries");
}
