//! Authenticated machine-to-machine transport identity (P4).
//!
//! Host-issued sender identity: only the host (the `Issuer`, holding a
//! secret never exposed to actors or guests) may mint sender identities
//! and sign envelopes. Receivers verify the signature at admission,
//! before a message may enter a mailbox. Actor-supplied sender names are
//! never trusted on their own — a frame is authenticated only when its
//! tag verifies under the issuer secret for the exact
//! (sender, epoch, message_id, payload) tuple it claims.
//!
//! Signature: SHA-256 over `secret || 0x00 || sender || 0x00 || epoch
//! (LE) || message_id (LE) || payload`. This is a demo-grade MAC for
//! the host transport; production deployments should use a dedicated
//! HMAC/AEAD construction. Verification compares all 32 bytes without
//! early exit on the first mismatch.

use crate::sha256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SenderIdentity {
    /// Host-issued, unique per issuance. Never actor-chosen.
    pub id: String,
}

pub struct Issuer {
    secret: [u8; 32],
    next: u64,
}

impl Issuer {
    pub fn new(secret: [u8; 32]) -> Self {
        Self { secret, next: 1 }
    }

    /// Parse a 64-character lowercase hex secret.
    pub fn from_hex(text: &str) -> Result<Self, &'static str> {
        if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err("E_ISSUER_SECRET");
        }
        let mut secret = [0u8; 32];
        for (i, pair) in text.as_bytes().chunks_exact(2).enumerate() {
            secret[i] = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16)
                .map_err(|_| "E_ISSUER_SECRET")?;
        }
        Ok(Self::new(secret))
    }

    /// Mint a fresh identity for a named node. Issuance is monotonic:
    /// the same name issued twice yields distinct identities.
    pub fn issue(&mut self, node: &str) -> SenderIdentity {
        if node.is_empty() || node.len() > 64 || !node.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
            panic!("invalid node name for identity issuance");
        }
        let id = format!("{node}#{:x}", self.next);
        self.next += 1;
        SenderIdentity { id }
    }

    /// Sign one envelope's authenticated fields.
    pub fn sign(&self, identity: &SenderIdentity, epoch: u64, message_id: u64, payload: &[u8]) -> [u8; 32] {
        let mut buf = Vec::with_capacity(32 + 1 + identity.id.len() + 1 + 8 + 8 + payload.len());
        buf.extend_from_slice(&self.secret);
        buf.push(0);
        buf.extend_from_slice(identity.id.as_bytes());
        buf.push(0);
        buf.extend_from_slice(&epoch.to_le_bytes());
        buf.extend_from_slice(&message_id.to_le_bytes());
        buf.extend_from_slice(payload);
        sha256::sha256(&buf)
    }

    /// Verify a tag for the exact claimed tuple. Returns false for any
    /// mismatch, including a tag minted for a different sender, epoch,
    /// message id or payload.
    pub fn verify(&self, sender: &str, epoch: u64, message_id: u64, payload: &[u8], tag: &[u8; 32]) -> bool {
        let identity = SenderIdentity { id: sender.to_string() };
        let expected = self.sign(&identity, epoch, message_id, payload);
        expected.iter().zip(tag.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }
}
