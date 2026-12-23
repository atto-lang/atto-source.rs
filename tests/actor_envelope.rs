//! Bounded versioned binary envelope codec (P5).
use atto_compiler::actor_envelope::{decode, encode, Envelope, EnvelopeKind};

fn sample() -> Envelope {
    Envelope { kind: EnvelopeKind::Request, epoch: 42, message_id: 7, sender: "client-1".to_string(), payload: vec![1, 2, 3], auth_tag: None, deadline_ms: None }
}

#[test]
fn round_trip_preserves_all_fields() {
    let bytes = encode(&sample()).unwrap();
    assert_eq!(decode(&bytes).unwrap(), sample());
}

#[test]
fn rejects_bad_magic_version_kind_and_checksum() {
    let mut bytes = encode(&sample()).unwrap();
    let mut bad = bytes.clone(); bad[0] = b'X';
    assert_eq!(decode(&bad).unwrap_err(), "E_ENVELOPE_MAGIC");
    let mut bad = bytes.clone(); bad[8] = 99;
    assert_eq!(decode(&bad).unwrap_err(), "E_ENVELOPE_VERSION");
    let mut bad = bytes.clone(); bad[9] = 7;
    assert_eq!(decode(&bad).unwrap_err(), "E_ENVELOPE_KIND");
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    assert_eq!(decode(&bytes).unwrap_err(), "E_ENVELOPE_CHECKSUM");
}

#[test]
fn rejects_truncation_trailing_and_oversize() {
    let bytes = encode(&sample()).unwrap();
    assert_eq!(decode(&bytes[..bytes.len() - 1]).unwrap_err(), "E_ENVELOPE_TRUNCATED");
    let mut trailing = bytes.clone(); trailing.push(0);
    assert_eq!(decode(&trailing).unwrap_err(), "E_ENVELOPE_TRAILING");
    let huge = Envelope { payload: vec![0; 64 * 1024 + 1], ..sample() };
    assert_eq!(encode(&huge).unwrap_err(), "E_ENVELOPE_PAYLOAD");
    let long_sender = Envelope { sender: "x".repeat(257), ..sample() };
    assert_eq!(encode(&long_sender).unwrap_err(), "E_ENVELOPE_SENDER");
}

#[test]
fn version_3_round_trips_deadline_with_and_without_auth() {
    let with_deadline = Envelope { deadline_ms: Some(1_700_000_000_000), ..sample() };
    let bytes = encode(&with_deadline).unwrap();
    assert_eq!(bytes[8], 3);
    assert_eq!(decode(&bytes).unwrap(), with_deadline);
    let with_both = Envelope { deadline_ms: Some(42), auth_tag: Some([7u8; 32]), ..sample() };
    assert_eq!(decode(&encode(&with_both).unwrap()).unwrap(), with_both);
    let cancel = Envelope { kind: EnvelopeKind::Cancel, payload: vec![], ..sample() };
    assert_eq!(decode(&encode(&cancel).unwrap()).unwrap(), cancel);
}

#[test]
fn reject_kind_round_trips_with_reason_payload() {
    use atto_compiler::actor_envelope::{parse_reject_payload, reject_payload, REJECT_CAPACITY_MESSAGES};
    let envelope = Envelope {
        kind: EnvelopeKind::Reject, epoch: 1, message_id: 9, sender: "server".to_string(),
        payload: reject_payload(REJECT_CAPACITY_MESSAGES, 50),
        auth_tag: None, deadline_ms: None,
    };
    let decoded = decode(&encode(&envelope).unwrap()).unwrap();
    assert_eq!(decoded, envelope);
    assert_eq!(parse_reject_payload(&decoded.payload), Some((REJECT_CAPACITY_MESSAGES, 50)));
    assert_eq!(parse_reject_payload(&[0, 1]), None);
}
