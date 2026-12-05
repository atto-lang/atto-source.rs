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

// Model the two-party owner-lane/producer handshake. The ready bit is the
// publication of a completion; state is the scheduler-visible park state.
#[cfg(test)]
fn schedule(broken: bool) {
    loom::model(move || {
        let state = loom::sync::Arc::new(AtomicU8::new(RUNNING));
        let ready = loom::sync::Arc::new(AtomicBool::new(false));

        let worker_state = state.clone();
        let worker_ready = ready.clone();
        let worker = thread::spawn(move || {
            worker_state.store(PARKING, Ordering::Release);
            assert_eq!(
                worker_state.compare_exchange(
                    PARKING, PARKED, Ordering::AcqRel, Ordering::Acquire
                ),
                Ok(PARKING)
            );

            // Required second check closes the race where producer observes
            // PARKING and therefore does not issue a PARKED -> RUNNABLE wake.
            if !broken && worker_ready.load(Ordering::Acquire) {
                let _ = worker_state.compare_exchange(
                    PARKED, RUNNABLE, Ordering::AcqRel, Ordering::Acquire
                );
            }
        });

        let producer_state = state.clone();
        let producer_ready = ready.clone();
        let producer = thread::spawn(move || {
            producer_ready.store(true, Ordering::Release);
            if producer_state.load(Ordering::Acquire) == PARKED {
                let _ = producer_state.compare_exchange(
                    PARKED, RUNNABLE, Ordering::AcqRel, Ordering::Acquire
                );
            }
        });

        worker.join().unwrap();
        producer.join().unwrap();
        assert!(
            !(ready.load(Ordering::Acquire)
                && state.load(Ordering::Acquire) == PARKED),
            "ready work cannot remain parked"
        );
        assert_eq!(state.load(Ordering::Acquire), RUNNABLE);
    });
}

#[test]
fn park_handshake_has_no_lost_wakeup() {
    schedule(false);
}

#[test]
#[should_panic(expected = "ready work cannot remain parked")]
fn broken_handshake_is_rejected_by_loom() {
    schedule(true);
}
