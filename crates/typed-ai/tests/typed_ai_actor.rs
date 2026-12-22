//! Actor milestone harness: a mailbox actor driving the reference
//! decoder, in both threading modes.
//!
//! The guest Wasm compiler has no provider transport or async I/O, so
//! inference runs on the host. This harness models the actor contract
//! the guest will eventually lower to: mails arrive on a mailbox, the
//! actor owns one in-flight `Request`, chunks are appended under the
//! current epoch, cancellation is a terminal outcome, late data after
//! a terminal outcome is ignored, and the actor releases its request
//! state when it goes idle. Both modes must produce identical
//! outcomes; only the carrier differs.

use atto_typed_ai::{decode, Field, Kind, Phase, Plan, Record, Status, MAX_INPUT};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const GOOD: &[u8] = br#"{"name":"Alice","active":true,"age":42}"#;

fn plan() -> Plan {
    Plan::new(&[
        Field {
            name: "age",
            kind: Kind::Integer,
        },
        Field {
            name: "name",
            kind: Kind::String,
        },
        Field {
            name: "active",
            kind: Kind::Boolean,
        },
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Validated { age: i64, name: String },
    Cancelled,
    Failed(Status),
}

#[derive(Debug, Clone)]
enum Mail {
    Start {
        chunks: Vec<Vec<u8>>,
    },
    Chunk(Vec<u8>),
    /// Provider signalled end of stream: finish the request now.
    EndOfStream,
    Cancel,
    Shutdown,
}

/// Actor state. `current` is `Some` only while a request is in flight;
/// going idle (terminal outcome) releases it, which is the resource
/// release the milestone requires.
struct Actor {
    request: Option<atto_typed_ai::Request>,
    pending: Vec<Vec<u8>>,
    now: u64,
    outcome: Option<Outcome>,
}

impl Actor {
    fn new() -> Self {
        Actor {
            request: None,
            pending: Vec::new(),
            now: 0,
            outcome: None,
        }
    }

    fn idle(&self) -> bool {
        self.request.is_none() && self.pending.is_empty()
    }

    fn start(&mut self, chunks: Vec<Vec<u8>>) {
        assert!(self.idle(), "actor must be idle to start a request");
        self.request = Some(atto_typed_ai::Request::new(&plan(), false, MAX_INPUT, 128, 8, 60_000));
        self.pending = chunks;
        self.outcome = None;
        self.drive();
    }

    fn cancel(&mut self) {
        if let Some(request) = &mut self.request {
            let _ = request.cancel(request.epoch());
            self.request = None;
            self.pending.clear();
            self.outcome = Some(Outcome::Cancelled);
        }
    }

    fn drive(&mut self) {
        let Some(request) = &mut self.request else {
            return;
        };
        while let Some(chunk) = self.pending.first().cloned() {
            self.now += 1;
            let status = request.append(request.epoch(), self.now, &chunk);
            if status != Status::Ok {
                self.request = None;
                self.pending.clear();
                self.outcome = Some(Outcome::Failed(status));
                return;
            }
            self.pending.remove(0);
        }
    }

    fn finish(&mut self) {
        let Some(request) = &mut self.request else {
            return;
        };
        // End of stream: finish and validate.
        let mut out = Record::default();
        let status = request.finish(request.epoch(), self.now, &mut out);
        self.request = None;
        self.pending.clear();
        if status != Status::Ok {
            self.outcome = Some(Outcome::Failed(status));
            return;
        }
        let predicted = atto_typed_ai::Predicted::from_record(out);
        match atto_typed_ai::validate(predicted, "adult", &|r| r.values[0].integer >= 18) {
            Ok(validated) => {
                self.outcome = Some(Outcome::Validated {
                    age: validated.record().values[0].integer,
                    name: String::from_utf8_lossy(validated.record().values[1].string_bytes()).into_owned(),
                });
            }
            Err(_) => self.outcome = Some(Outcome::Failed(Status::Type)),
        }
    }

    fn handle(&mut self, mail: Mail) {
        match mail {
            Mail::Start { chunks } => self.start(chunks),
            Mail::Chunk(chunk) => {
                if self.request.is_some() {
                    self.pending.push(chunk);
                    self.drive();
                }
                // Late chunk after a terminal outcome: ignored.
            }
            Mail::EndOfStream => self.finish(),
            Mail::Cancel => self.cancel(),
            Mail::Shutdown => {}
        }
    }
}

fn chunks(parts: &[&[u8]]) -> Vec<Vec<u8>> {
    parts.iter().map(|p| p.to_vec()).collect()
}

#[test]
fn single_threaded_actor_validates_streamed_inference() {
    let mut actor = Actor::new();
    actor.handle(Mail::Start {
        chunks: chunks(&[&GOOD[..10], &GOOD[10..20], &GOOD[20..]]),
    });
    actor.handle(Mail::EndOfStream);
    assert_eq!(
        actor.outcome,
        Some(Outcome::Validated {
            age: 42,
            name: "Alice".to_owned()
        })
    );
    assert!(actor.idle(), "actor must release request state after commit");
}

#[test]
fn single_threaded_actor_cancels_and_ignores_late_data() {
    let mut actor = Actor::new();
    // Start with only the first chunk, then cancel before the rest.
    actor.handle(Mail::Start {
        chunks: chunks(&[&GOOD[..10]]),
    });
    // The first chunk alone cannot finish; drive() only finishes when
    // pending is empty, so the request is still in flight here.
    assert!(!actor.idle());
    actor.handle(Mail::Cancel);
    assert_eq!(actor.outcome, Some(Outcome::Cancelled));
    assert!(actor.idle());
    // Late chunks after cancellation are ignored, not revived.
    actor.handle(Mail::Chunk(GOOD.to_vec()));
    assert_eq!(actor.outcome, Some(Outcome::Cancelled));
    assert!(actor.idle());
}

#[test]
fn single_threaded_actor_reuses_after_terminal() {
    let mut actor = Actor::new();
    actor.handle(Mail::Start { chunks: chunks(&[GOOD]) });
    actor.handle(Mail::EndOfStream);
    assert!(matches!(actor.outcome, Some(Outcome::Validated { .. })));
    actor.handle(Mail::Start { chunks: chunks(&[GOOD]) });
    actor.handle(Mail::EndOfStream);
    assert!(matches!(actor.outcome, Some(Outcome::Validated { .. })));
    assert!(actor.idle());
}

#[test]
fn multi_threaded_actor_matches_single_threaded() {
    let (tx, rx): (Sender<Mail>, Receiver<Mail>) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut actor = Actor::new();
        for mail in rx {
            let shutdown = matches!(mail, Mail::Shutdown);
            actor.handle(mail);
            if shutdown {
                break;
            }
        }
        actor.outcome
    });
    tx.send(Mail::Start {
        chunks: chunks(&[&GOOD[..10], &GOOD[10..20], &GOOD[20..]]),
    })
    .unwrap();
    tx.send(Mail::EndOfStream).unwrap();
    tx.send(Mail::Shutdown).unwrap();
    let outcome = handle.join().unwrap();
    assert_eq!(
        outcome,
        Some(Outcome::Validated {
            age: 42,
            name: "Alice".to_owned()
        })
    );
}

#[test]
fn multi_threaded_actor_cancellation_from_another_thread() {
    let (tx, rx): (Sender<Mail>, Receiver<Mail>) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut actor = Actor::new();
        for mail in rx {
            let shutdown = matches!(mail, Mail::Shutdown);
            actor.handle(mail);
            if shutdown {
                break;
            }
        }
        actor.outcome
    });
    // Start with a partial chunk only, so the request stays in flight.
    tx.send(Mail::Start {
        chunks: chunks(&[&GOOD[..10]]),
    })
    .unwrap();
    tx.send(Mail::Cancel).unwrap();
    tx.send(Mail::Chunk(GOOD.to_vec())).unwrap();
    tx.send(Mail::Shutdown).unwrap();
    let outcome = handle.join().unwrap();
    assert_eq!(outcome, Some(Outcome::Cancelled));
}

#[test]
fn malformed_stream_fails_closed_in_actor() {
    let mut actor = Actor::new();
    actor.handle(Mail::Start {
        chunks: chunks(&[br#"{"age":1}"#]),
    });
    actor.handle(Mail::EndOfStream);
    assert!(matches!(actor.outcome, Some(Outcome::Failed(_))));
    assert!(actor.idle());
    // A failed request does not poison the actor.
    actor.handle(Mail::Start { chunks: chunks(&[GOOD]) });
    actor.handle(Mail::EndOfStream);
    assert!(matches!(actor.outcome, Some(Outcome::Validated { .. })));
}

#[test]
fn request_phase_is_terminal_after_commit() {
    // Direct decoder-level check that the actor's finish path lands in
    // a terminal phase and further appends are rejected.
    let mut request = atto_typed_ai::Request::new(&plan(), false, MAX_INPUT, 128, 8, 60_000);
    assert_eq!(request.append(1, 0, GOOD), Status::Ok);
    let mut out = Record::default();
    assert_eq!(request.finish(1, 1, &mut out), Status::Ok);
    assert_eq!(request.phase(), Phase::Committed);
    assert_eq!(request.append(1, 2, GOOD), Status::Terminal);
    // The same bytes decode standalone, proving the actor path and the
    // direct path agree.
    let mut direct = Record::default();
    assert_eq!(decode(GOOD, &plan(), false, &mut direct), Status::Ok);
    assert_eq!(direct.values[0].integer, out.values[0].integer);
}
