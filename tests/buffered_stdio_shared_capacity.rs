// Host-only parity with atto-source.js #975 valid Unicode corpus.
// Explicit expected UTF-8 byte lengths; independent widened capacity oracle.
#[path = "../src/buffered_stdio.rs"]
mod buffered_stdio;
use buffered_stdio::{Accounting, BufferedStdio, Error, Owner};

#[test]
fn shared_immediate_capacity_and_fifo() {
    const OWNER: Owner = Owner { execution: 1, generation: 1 };
    const VECTORS: [(&str, u128); 7] = [
        ("", 0), ("a", 1), ("é", 2), ("€", 3), ("😀", 4),
        ("a😀", 5), ("abcdefgh", 8),
    ];
    let (mut histories, mut transitions, mut accepted, mut pressure, mut oversized) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    for cap in 1..=8usize {
        for slots in 1..=3usize {
            for first in VECTORS {
                for second in VECTORS {
                    for third in VECTORS {
                        let mut host = BufferedStdio::new(slots, cap, 1, 1).unwrap();
                        let mut bytes = 0u128;
                        let mut queue = Vec::new();
                        for (text, n) in [first, second, third] {
                            let before = host.accounting();
                            let result = host.try_admit_immediate(OWNER, text);
                            if n > cap as u128 {
                                assert_eq!(result, Err(Error::Oversize));
                                oversized += 1;
                            } else if queue.len() == slots || bytes + n > cap as u128 {
                                assert_eq!(result, Ok(false));
                                pressure += 1;
                            } else {
                                assert_eq!(result, Ok(true));
                                queue.push((text, n));
                                bytes += n;
                                accepted += 1;
                            }
                            if result != Ok(true) {
                                assert_eq!(host.accounting(), before);
                            }
                            assert_eq!(host.accounting(), Accounting {
                                accepted_records: queue.len(), accepted_bytes: bytes as usize,
                                pending_records: 0, pending_bytes: 0, retained_receipts: 0,
                            });
                            transitions += 1;
                        }
                        // Unlike JS synchronous admission-only replay, exercise
                        // actual Rust sink handoffs, exact FIFO and charge retention.
                        for (text, n) in queue {
                            let before = host.accounting();
                            let (ticket, value) = host.take_sink().unwrap();
                            assert_eq!(value, text);
                            assert_eq!(host.accounting(), before);
                            assert!(host.take_sink().is_none());
                            host.finish_sink(ticket, true).unwrap();
                            assert_eq!(host.finish_sink(ticket, true), Err(Error::Stale));
                            assert_eq!(host.accounting().accepted_records, before.accepted_records - 1);
                            assert_eq!(host.accounting().accepted_bytes, before.accepted_bytes - n as usize);
                        }
                        assert!(host.drained());
                        assert_eq!(host.accounting(), Accounting {
                            accepted_records: 0, accepted_bytes: 0, pending_records: 0,
                            pending_bytes: 0, retained_receipts: 0,
                        });
                        histories += 1;
                    }
                }
            }
        }
    }
    // Independently observed on the JavaScript implementation's valid subset.
    assert_eq!((histories, transitions, accepted, pressure, oversized),
               (8232, 24696, 11087, 6112, 7497));
    println!("SHARED_STDIO_CAPACITY_PASS histories={histories} transitions={transitions} accepted={accepted} pressure={pressure} oversized={oversized}");
}
