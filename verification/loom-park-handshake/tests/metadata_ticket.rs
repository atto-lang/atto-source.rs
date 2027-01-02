// Concrete reduced atomic ticket/active-side protocol, with explicit SC
// fences for Loom's supported SC-fence model. Not a full Store refinement:
// one reader, one writer, one flip, one replica repair, no ticket reuse.
use loom::sync::{
    atomic::{fence, AtomicUsize, Ordering::SeqCst},
    Arc,
};
use loom::thread;
fn check(skip_wait: bool) {
    loom::model(move || {
        let ticket = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let payload = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
        let reader = {
            let (ticket, active, payload) = (ticket.clone(), active.clone(), payload.clone());
            thread::spawn(move || {
                ticket.store(1, SeqCst);
                fence(SeqCst);
                let a = active.load(SeqCst);
                let first = payload[a].load(SeqCst);
                assert_eq!(first, a, "reader replica changed");
                thread::yield_now();
                let second = payload[a].load(SeqCst);
                assert_eq!(first, second, "reader replica changed");
                ticket.store(2, SeqCst);
            })
        };
        payload[1].store(1, SeqCst);
        active.store(1, SeqCst);
        fence(SeqCst);
        let seen = ticket.load(SeqCst);
        // A blocked repair may simply return; the model deliberately avoids
        // assuming a fair scheduler or an unbounded spin loop.
        if skip_wait || seen % 2 == 0 || ticket.load(SeqCst) != seen {
            payload[0].store(1, SeqCst);
        }
        reader.join().unwrap();
        assert_eq!(payload[active.load(SeqCst)].load(SeqCst), 1);
    });
}
#[test]
fn fenced_reader_replica_is_stable() {
    check(false);
}
#[test]
#[should_panic(expected = "reader replica changed")]
fn skipping_reader_wait_is_detected() {
    check(true);
}
