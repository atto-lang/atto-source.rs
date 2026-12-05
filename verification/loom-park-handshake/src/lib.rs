#[cfg(test)]
use loom::sync::atomic::{AtomicBool, AtomicU8, Ordering};
#[cfg(test)]
use loom::thread;

#[cfg(test)]
const RUNNING: u8 = 0;
#[cfg(test)]
const PARKING: u8 = 1;
#[cfg(test)]
const PARKED: u8 = 2;
#[cfg(test)]
const RUNNABLE: u8 = 3;

#[cfg(test)]
fn schedule(broken: bool) {
    loom::model(move || {
        let state = loom::sync::Arc::new(AtomicU8::new(RUNNING));
        let ready = loom::sync::Arc::new(AtomicBool::new(false));

        let ws = state.clone();
        let wr = ready.clone();
        let worker = thread::spawn(move || {
            // Never overwrite a producer's wakeup. If work was published
            // while RUNNING, RUNNING -> PARKING fails and the worker runs.
            if ws
                .compare_exchange(RUNNING, PARKING, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            // If the producer saw PARKING first, it transitions directly to
            // RUNNABLE and this CAS fails. Otherwise the worker parks.
            if ws
                .compare_exchange(PARKING, PARKED, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            // Recheck covers the producer that observed PARKING but whose
            // transition did not win the race to RUNNABLE.
            if wr.load(Ordering::SeqCst) {
                let _ = ws.compare_exchange(PARKED, RUNNABLE, Ordering::SeqCst, Ordering::SeqCst);
            }
        });

        let ps = state.clone();
        let pr = ready.clone();
        let producer = thread::spawn(move || {
            pr.store(true, Ordering::SeqCst);
            loop {
                let current = ps.load(Ordering::SeqCst);
                match current {
                    RUNNING | PARKED => {
                        if ps
                            .compare_exchange(current, RUNNABLE, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        {
                            break;
                        }
                    }
                    PARKING if !broken => {
                        if ps
                            .compare_exchange(PARKING, RUNNABLE, Ordering::SeqCst, Ordering::SeqCst)
                            .is_ok()
                        {
                            break;
                        }
                    }
                    PARKING => break, // Deliberately broken: lost-wakeup window.
                    RUNNABLE => break,
                    _ => unreachable!("invalid scheduler state"),
                }
            }
        });

        worker.join().unwrap();
        producer.join().unwrap();
        assert!(
            !(ready.load(Ordering::SeqCst) && state.load(Ordering::SeqCst) != RUNNABLE),
            "ready work must end runnable"
        );
    });
}

#[test]
fn park_handshake_has_no_lost_wakeup() {
    schedule(false);
}

#[test]
#[should_panic(expected = "ready work must end runnable")]
fn broken_handshake_is_rejected_by_loom() {
    schedule(true);
}
