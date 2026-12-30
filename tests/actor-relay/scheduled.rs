//! Trusted test library. One process-local route per run. No address crosses FFM.
#![allow(dead_code)]
#[path = "../../src/actor_arena.rs"]
mod actor_arena;
use actor_arena::{
    transfer::{
        router::{Route as Target, Router},
        Buffer, Error,
    },
    FixedActorArena,
};
use std::sync::Mutex;

type Heap = FixedActorArena<Buffer, 1>;
struct Route {
    router: Router,
    targets: Vec<Target>,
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
        let mut router = Router::default();
        let targets: Vec<_> = [17, 92, 5]
            .into_iter()
            .map(|id| router.register(id, 1, length, 2).unwrap())
            .collect();
        let mut source = Heap::new(4, 1, 1).unwrap();
        let mut data: Box<[u8]> = (0..length).map(|i| i as u8).collect();
        data[..2].copy_from_slice(&[1, 0]);
        assert!(valid(&data));
        let address = data.as_ptr() as usize;
        let key = source.try_insert(Buffer::new(data)).unwrap();
        router.send(&targets[0], &mut source, key).unwrap();
        assert!(source.get(key).is_err());
        Self {
            router,
            targets,
            next: 0,
            address,
            length,
        }
    }

    fn deliver(&mut self, id: usize) -> i64 {
        if id != self.next || id >= self.targets.len() {
            return -1;
        }
        let mut delivery = self.router.accept(&self.targets[id]).unwrap().unwrap();
        delivery
            .with_bytes(|bytes| {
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
            })
            .unwrap();
        if id == 0 {
            // A supervisor replaces the middle actor before the first handoff.
            let stale = &self.targets[1];
            self.router.stop(stale).unwrap();
            let fresh = self.router.register(92, 1, self.length, 2).unwrap();
            assert_eq!(self.router.forward(&mut delivery, stale), Err(Error::Stale));
            self.targets[1] = fresh;
        }
        if id < 2 {
            self.router
                .forward(&mut delivery, &self.targets[id + 1])
                .unwrap();
        }
        drop(delivery);
        assert_eq!(self.targets[id].active(), 0);
        self.next += 1;
        self.length as i64
    }
}

// -1 initializes once, -2 counts bytes, -3 queries the current incarnation.
// Operations 0..2 require the scheduler's admitted incarnation as argument.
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
        -2 => route
            .targets
            .iter()
            .map(|q| route.router.queued_bytes(q).unwrap() as i64)
            .sum(),
        -3 => route
            .targets
            .get(len as usize)
            .map_or(-1, |r| r.incarnation() as i64),
        0..=2 if route.targets[op as usize].incarnation() as i64 == len => {
            route.deliver(op as usize)
        }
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
        assert_eq!(route.router.queued_bytes(&route.targets[id]).unwrap(), 4097);
        assert_eq!(route.deliver(id), 4097);
        assert_eq!(route.deliver(id), -1);
    }
    assert!(route
        .targets
        .iter()
        .all(|q| route.router.queued_bytes(q) == Ok(0)));
}
