//! Host-layer tests: fake providers, streaming partials, cancellation,
//! retry without credit replenishment, and assurance escalation.

use atto_typed_ai::{
    infer, infer_stream, validate, FakeProvider, Field, InferError, Kind, Plan, Policy, ProviderError, Status, StreamEvent, ValidateError,
    MAX_INPUT,
};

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

fn policy() -> Policy {
    Policy::new(MAX_INPUT, 128, 8, 60_000).unwrap()
}

fn chunks(parts: &[&[u8]]) -> Vec<Vec<u8>> {
    parts.iter().map(|p| p.to_vec()).collect()
}

const GOOD: &[u8] = br#"{"name":"Alice","active":true,"age":42}"#;

#[test]
fn infer_single_chunk() {
    let mut provider = FakeProvider::new(chunks(&[GOOD]));
    let predicted = infer(&plan(), &mut provider, &policy(), &|_| false).unwrap();
    assert_eq!(predicted.record().values[0].integer, 42);
    assert_eq!(predicted.record().values[1].string_bytes(), b"Alice");
    assert!(predicted.record().values[2].boolean);
}

#[test]
fn infer_stream_emits_partials_then_terminal() {
    let mut provider = FakeProvider::new(chunks(&[&GOOD[..10], &GOOD[10..20], &GOOD[20..]]));
    let events = infer_stream(&plan(), &mut provider, &policy(), &|_| false);
    let partials: Vec<_> = events.iter().filter(|e| matches!(e, StreamEvent::Partial { .. })).collect();
    assert_eq!(partials.len(), 3);
    // Partials report buffered bytes only; they never decode.
    match &events[0] {
        StreamEvent::Partial { revision, buffered } => {
            assert_eq!(*revision, 1);
            assert_eq!(*buffered, 10);
        }
        _ => panic!("first event must be a partial"),
    }
    match events.into_iter().last().unwrap() {
        StreamEvent::Terminal(result) => match *result {
            Ok(predicted) => assert_eq!(predicted.record().values[0].integer, 42),
            Err(error) => panic!("expected terminal Ok, got {error:?}"),
        },
        other => panic!("expected terminal event, got {other:?}"),
    }
}

#[test]
fn cancellation_before_first_chunk() {
    let mut provider = FakeProvider::new(chunks(&[GOOD]));
    let err = infer(&plan(), &mut provider, &policy(), &|_| true).unwrap_err();
    assert_eq!(err, InferError::Cancelled);
}

#[test]
fn cancellation_mid_stream() {
    let mut provider = FakeProvider::new(chunks(&[&GOOD[..10], &GOOD[10..]]));
    // Cancel once the logical clock reaches the second chunk.
    let err = infer(&plan(), &mut provider, &policy(), &|now| now >= 1).unwrap_err();
    assert_eq!(err, InferError::Cancelled);
}

#[test]
fn provider_failure_retries_without_replenishing_credit() {
    // First chunk fails; retry restarts the provider but byte credit
    // (used/chunks) is preserved, so the full payload still fits here
    // because the failed chunk consumed nothing.
    let mut provider = FakeProvider::new(chunks(&[GOOD])).failing_at(0);
    let predicted = infer(&plan(), &mut provider, &policy(), &|_| false).unwrap();
    assert_eq!(predicted.record().values[0].integer, 42);
}

#[test]
fn stalled_provider_fails_closed() {
    let mut provider = FakeProvider::new(chunks(&[GOOD])).stalled();
    let err = infer(&plan(), &mut provider, &policy(), &|_| false).unwrap_err();
    assert_eq!(err, InferError::Provider(ProviderError::Stalled));
}

#[test]
fn malformed_output_is_not_a_predicted_value() {
    let mut provider = FakeProvider::new(chunks(&[br#"{"age":1}"#]));
    let err = infer(&plan(), &mut provider, &policy(), &|_| false).unwrap_err();
    assert!(matches!(err, InferError::Status(Status::Field)));
}

#[test]
fn validate_binds_predicate_to_exact_record() {
    let mut provider = FakeProvider::new(chunks(&[GOOD]));
    let predicted = infer(&plan(), &mut provider, &policy(), &|_| false).unwrap();
    let validated = validate(predicted, "adult", &|r| r.values[0].integer >= 18).unwrap();
    assert_eq!(validated.predicate_id(), "adult");
    assert_eq!(validated.record().values[0].integer, 42);
}

#[test]
fn validate_rejects_when_predicate_fails() {
    let mut provider = FakeProvider::new(chunks(&[GOOD]));
    let predicted = infer(&plan(), &mut provider, &policy(), &|_| false).unwrap();
    let err = validate(predicted, "minor", &|r| r.values[0].integer < 18).unwrap_err();
    assert_eq!(err, ValidateError::PredicateFailed);
}

#[test]
fn invalid_policy_is_rejected() {
    assert!(Policy::new(0, 128, 8, 60_000).is_err());
    assert!(Policy::new(MAX_INPUT + 1, 128, 8, 60_000).is_err());
    assert!(Policy::new(MAX_INPUT, 129, 8, 60_000).is_err());
    assert!(Policy::new(MAX_INPUT, 128, 9, 60_000).is_err());
    assert!(Policy::new(MAX_INPUT, 128, 8, 0).is_err());
}

#[test]
fn plan_rejects_bad_names_and_kinds() {
    assert_eq!(
        Plan::new(&[Field {
            name: "Age",
            kind: Kind::Integer
        }])
        .count(),
        0
    );
    assert_eq!(
        Plan::new(&[Field {
            name: "a-b",
            kind: Kind::Integer
        }])
        .count(),
        0
    );
    assert_eq!(
        Plan::new(&[Field {
            name: "",
            kind: Kind::Integer
        }])
        .count(),
        0
    );
    assert_eq!(
        Plan::new(&[Field {
            name: "ok_name_1",
            kind: Kind::String
        }])
        .count(),
        1
    );
}
