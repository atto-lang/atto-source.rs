//! Trusted test library. One process-local route per run. No address crosses FFM.
#![allow(dead_code)]
#[path = "../../src/actor_arena.rs"]
mod actor_arena;
use actor_arena::{
    transfer::{Buffer, Mailbox},
    FixedActorArena,
};
use std::sync::Mutex;

type Heap = FixedActorArena<Buffer, 1>;
struct Route {
    heaps: Vec<Heap>,
    queues: Vec<Mailbox>,
    next: usize,
    address: usize,
    length: usize,
}
static ROUTE: Mutex<Option<Route>> = Mutex::new(None);

// Packed graph fixture: two nodes linked in a cycle followed by arbitrary data.
// Edges are node indices, never native addresses.
fn valid(data: &[u8]) -> bool {
    data.len() >= 2 && data[..2].iter().all(|&i| i < 2)
}
impl Route {
    fn new(length: usize) -> Self {
        let heaps: Vec<_> = (1..=3).map(|id| Heap::new(id, 1, 1).unwrap()).collect();
        let mut queues: Vec<_> = heaps.iter().map(|h| Mailbox::new(h, length)).collect();
        let mut source = Heap::new(4, 1, 1).unwrap();
        let mut data: Box<[u8]> = (0..length).map(|i| i as u8).collect();
        data[..2].copy_from_slice(&[1, 0]);
        assert!(valid(&data));
        let address = data.as_ptr() as usize;
        let key = source.try_insert(Buffer::new(data)).unwrap();
        queues[0].send(&mut source, key).unwrap();
        assert!(source.get(key).is_err());
        Self {
            heaps,
            queues,
            next: 0,
            address,
            length,
        }
    }

    fn deliver(&mut self, id: usize) -> i64 {
        if id != self.next || id >= self.heaps.len() {
            return -1;
        }
        let heap = &mut self.heaps[id];
        let key = self.queues[id].accept(heap).unwrap().unwrap();
        let bytes = heap.get_mut(key).unwrap().bytes_mut();
        assert_eq!(bytes.as_ptr() as usize, self.address);
        assert_eq!(bytes.len(), self.length);
        assert!(valid(bytes));
        assert_eq!(bytes[bytes[0] as usize], 0);
        for (i, b) in bytes.iter_mut().enumerate().skip(2) {
            assert_eq!(*b, i as u8 ^ if id == 2 { 165 } else { 0 });
            if id == 1 {
                *b ^= 165;
            }
        }
        if id == 2 {
            drop(heap.take(key).unwrap());
        } else {
            self.queues[id + 1].send(heap, key).unwrap();
        }
        assert!(heap.is_empty());
        self.next += 1;
        self.length as i64
    }
}

// -1 initializes once, 0..2 deliver, -2 reports total queued bytes.
// A panic fails the test process. Never load into a production VM.
#[no_mangle]
pub extern "C" fn relay_step(op: i64, len: i64) -> i64 {
    let mut slot = ROUTE.lock().unwrap();
    if op == -1 && slot.is_none() && (3..=104857600).contains(&len) {
        *slot = Some(Route::new(len as usize));
        return len;
    }
    let Some(route) = slot.as_mut() else {
        return -1;
    };
    match op {
        -2 => route.queues.iter().map(|q| q.queued_bytes() as i64).sum(),
        0..=2 => route.deliver(op as usize),
        _ => -1,
    }
}

#[test]
fn reject_invalid_edges() {
    assert!(!valid(&[]));
    assert!(!valid(&[0]));
    assert!(!valid(&[1, 2]));
    assert!(!valid(&[255, 0]));
}

#[test]
fn out_of_order_and_replay_preserve_queue() {
    let mut route = Route::new(4097);
    for id in 0..3 {
        assert_eq!(route.deliver((id + 1) % 3), -1);
        assert_eq!(route.queues[id].queued_bytes(), 4097);
        assert_eq!(route.deliver(id), 4097);
        assert_eq!(route.deliver(id), -1);
    }
    assert!(route.queues.iter().all(|q| q.queued_bytes() == 0));
}
