//! Authenticated machine-to-machine transport identity (P4).
use atto_compiler::actor_auth::{Issuer, SenderIdentity};
use atto_compiler::actor_envelope::{decode, encode, Envelope, EnvelopeKind};

const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

#[test]
fn issued_identity_signs_and_verifies() {
    let mut issuer = Issuer::from_hex(SECRET).unwrap();
    let identity = issuer.issue("node-7");
    assert_eq!(identity.id, "node-7#1");
    let tag = issuer.sign(&identity, 42, 9, b"delta");
    assert!(issuer.verify(&identity.id, 42, 9, b"delta", &tag));
}

#[test]
fn issuance_is_monotonic_and_unique() {
    let mut issuer = Issuer::from_hex(SECRET).unwrap();
    assert_ne!(issuer.issue("node-7").id, issuer.issue("node-7").id);
}

#[test]
fn verification_rejects_wrong_secret_and_tampered_fields() {
    let mut issuer = Issuer::from_hex(SECRET).unwrap();
    let identity = issuer.issue("node-7");
    let tag = issuer.sign(&identity, 42, 9, b"delta");
    let other = Issuer::from_hex(OTHER).unwrap();
    assert!(!other.verify(&identity.id, 42, 9, b"delta", &tag));
    assert!(!issuer.verify(&identity.id, 41, 9, b"delta", &tag)); // epoch
    assert!(!issuer.verify(&identity.id, 42, 10, b"delta", &tag)); // message id
    assert!(!issuer.verify(&identity.id, 42, 9, b"delte", &tag)); // payload
    assert!(!issuer.verify("node-7#99", 42, 9, b"delta", &tag)); // sender
    let mut forged = tag; forged[0] ^= 1;
    assert!(!issuer.verify(&identity.id, 42, 9, b"delta", &forged));
}

#[test]
fn signed_envelope_round_trips_as_version_2() {
    let mut issuer = Issuer::from_hex(SECRET).unwrap();
    let identity = issuer.issue("client");
    let envelope = Envelope {
        kind: EnvelopeKind::Request, epoch: 0, message_id: 3,
        sender: identity.id.clone(), payload: 21i64.to_le_bytes().to_vec(),
        auth_tag: Some(issuer.sign(&identity, 0, 3, &21i64.to_le_bytes())),
        deadline_ms: None,
    };
    let bytes = encode(&envelope).unwrap();
    assert_eq!(bytes[8], 2);
    let decoded = decode(&bytes).unwrap();
    assert_eq!(decoded, envelope);
    assert!(issuer.verify(&decoded.sender, decoded.epoch, decoded.message_id, &decoded.payload, &decoded.auth_tag.unwrap()));
}

#[test]
fn secret_must_be_64_lowercase_hex() {
    assert!(Issuer::from_hex("0123").is_err());
    assert!(Issuer::from_hex(&"A".repeat(64)).is_err());
    assert!(Issuer::from_hex(&"0".repeat(64)).is_ok());
}
