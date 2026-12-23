//! Bounded, versioned binary message envelope for actor transport (P5).
//!
//! Host-side wire format only: no guest lowering, no fetching, no
//! authentication beyond the sender identity carried in the frame.
//! Authentication of the sender (P4) is a transport concern; this codec
//! guarantees framing integrity and fail-closed decoding.
//!
//! Frame layout (all integers little-endian):
//!   magic "ATTOENV1" (8 bytes) | version u8 | kind u8
//!   | epoch u64 | message_id u64 | sender_len u16 | sender bytes
//!   | payload_len u32 | payload bytes
//!   | [version 3 only: deadline_ms u64 | auth_present u8
//!     | (auth_tag 32 bytes if auth_present)]
//!   | [version 2 only: auth_tag 32 bytes]
//!   | checksum u32 (FNV-1a over all preceding bytes)
//!
//! Version 1 frames carry no authentication tag and no deadline.
//! Version 2 frames carry a host-issued signature (see `actor_auth`)
//! over the sender, epoch, message id and payload; receivers that
//! require authentication reject version 1 frames and any version 2
//! frame whose tag fails. Version 3 frames add an absolute deadline
//! (Unix epoch milliseconds); receivers reject expired frames at
//! admission and re-check the deadline before applying in-flight work
//! (P6). `deadline_ms` of `None` means no deadline.
//!
//! Bounds: sender <= 256 bytes, payload <= 64 KiB, total frame <=
//! 128 KiB. Any deviation — bad magic, unknown version/kind, truncated
//! or over-long fields, checksum mismatch — is rejected, never repaired.

pub const VERSION: u8 = 1;
pub const AUTH_VERSION: u8 = 2;
pub const DEADLINE_VERSION: u8 = 3;
pub const MAX_SENDER_BYTES: usize = 256;
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_FRAME_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeKind {
    Request,
    Reply,
    Cancel,
    /// Admission rejection (P7): payload is `reject_payload`.
    Reject,
}

impl EnvelopeKind {
    fn tag(self) -> u8 {
        match self { Self::Request => 0, Self::Reply => 1, Self::Cancel => 2, Self::Reject => 3 }
    }
    fn from_tag(tag: u8) -> Option<Self> {
        match tag { 0 => Some(Self::Request), 1 => Some(Self::Reply), 2 => Some(Self::Cancel), 3 => Some(Self::Reject), _ => None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub kind: EnvelopeKind,
    pub epoch: u64,
    pub message_id: u64,
    pub sender: String,
    pub payload: Vec<u8>,
    /// Host-issued signature (P4). `None` on version 1 frames.
    pub auth_tag: Option<[u8; 32]>,
    /// Absolute deadline in Unix epoch milliseconds (P6).
    /// `None` means no deadline. Version 3 frames only.
    pub deadline_ms: Option<u64>,
}

fn fnv1a(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

pub fn encode(envelope: &Envelope) -> Result<Vec<u8>, &'static str> {
    if envelope.sender.len() > MAX_SENDER_BYTES || !envelope.sender.is_ascii() {
        return Err("E_ENVELOPE_SENDER");
    }
    if envelope.payload.len() > MAX_PAYLOAD_BYTES {
        return Err("E_ENVELOPE_PAYLOAD");
    }
    let mut out = Vec::with_capacity(8 + 1 + 1 + 8 + 8 + 2 + envelope.sender.len() + 4 + envelope.payload.len() + 8 + 1 + 32 + 4);
    out.extend_from_slice(b"ATTOENV1");
    out.push(if envelope.deadline_ms.is_some() { DEADLINE_VERSION }
        else if envelope.auth_tag.is_some() { AUTH_VERSION } else { VERSION });
    out.push(envelope.kind.tag());
    out.extend_from_slice(&envelope.epoch.to_le_bytes());
    out.extend_from_slice(&envelope.message_id.to_le_bytes());
    out.extend_from_slice(&(envelope.sender.len() as u16).to_le_bytes());
    out.extend_from_slice(envelope.sender.as_bytes());
    out.extend_from_slice(&(envelope.payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&envelope.payload);
    if let Some(deadline) = envelope.deadline_ms {
        out.extend_from_slice(&deadline.to_le_bytes());
        out.push(u8::from(envelope.auth_tag.is_some()));
        if let Some(tag) = &envelope.auth_tag {
            out.extend_from_slice(tag);
        }
    } else if let Some(tag) = &envelope.auth_tag {
        out.extend_from_slice(tag);
    }
    let checksum = fnv1a(&out);
    out.extend_from_slice(&checksum.to_le_bytes());
    if out.len() > MAX_FRAME_BYTES {
        return Err("E_ENVELOPE_FRAME");
    }
    Ok(out)
}

fn take<'a>(bytes: &'a [u8], offset: &mut usize, count: usize) -> Result<&'a [u8], &'static str> {
    let end = offset.checked_add(count).ok_or("E_ENVELOPE_TRUNCATED")?;
    if end > bytes.len() {
        return Err("E_ENVELOPE_TRUNCATED");
    }
    let slice = &bytes[*offset..end];
    *offset = end;
    Ok(slice)
}

pub fn decode(bytes: &[u8]) -> Result<Envelope, &'static str> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err("E_ENVELOPE_FRAME");
    }
    if bytes.len() < 8 + 1 + 1 + 8 + 8 + 2 + 4 + 4 {
        return Err("E_ENVELOPE_TRUNCATED");
    }
    let mut offset = 0usize;
    if take(bytes, &mut offset, 8)? != b"ATTOENV1" {
        return Err("E_ENVELOPE_MAGIC");
    }
    let version = take(bytes, &mut offset, 1)?[0];
    if version != VERSION && version != AUTH_VERSION && version != DEADLINE_VERSION {
        return Err("E_ENVELOPE_VERSION");
    }
    let kind = EnvelopeKind::from_tag(take(bytes, &mut offset, 1)?[0]).ok_or("E_ENVELOPE_KIND")?;
    let epoch = u64::from_le_bytes(take(bytes, &mut offset, 8)?.try_into().unwrap());
    let message_id = u64::from_le_bytes(take(bytes, &mut offset, 8)?.try_into().unwrap());
    let sender_len = usize::from(u16::from_le_bytes(take(bytes, &mut offset, 2)?.try_into().unwrap()));
    if sender_len > MAX_SENDER_BYTES {
        return Err("E_ENVELOPE_SENDER");
    }
    let sender_bytes = take(bytes, &mut offset, sender_len)?;
    let sender = std::str::from_utf8(sender_bytes).map_err(|_| "E_ENVELOPE_SENDER")?.to_string();
    let payload_len = u32::from_le_bytes(take(bytes, &mut offset, 4)?.try_into().unwrap()) as usize;
    if payload_len > MAX_PAYLOAD_BYTES {
        return Err("E_ENVELOPE_PAYLOAD");
    }
    let payload = take(bytes, &mut offset, payload_len)?.to_vec();
    let (deadline_ms, auth_tag) = if version == DEADLINE_VERSION {
        let deadline = u64::from_le_bytes(take(bytes, &mut offset, 8)?.try_into().unwrap());
        let present = take(bytes, &mut offset, 1)?[0];
        if present > 1 {
            return Err("E_ENVELOPE_AUTH_FLAG");
        }
        let tag = if present == 1 {
            Some(<[u8; 32]>::try_from(take(bytes, &mut offset, 32)?).unwrap())
        } else {
            None
        };
        (Some(deadline), tag)
    } else if version == AUTH_VERSION {
        (None, Some(<[u8; 32]>::try_from(take(bytes, &mut offset, 32)?).unwrap()))
    } else {
        (None, None)
    };
    let checksum_offset = offset;
    let expected = u32::from_le_bytes(take(bytes, &mut offset, 4)?.try_into().unwrap());
    if offset != bytes.len() {
        return Err("E_ENVELOPE_TRAILING");
    }
    if fnv1a(&bytes[..checksum_offset]) != expected {
        return Err("E_ENVELOPE_CHECKSUM");
    }
    Ok(Envelope { kind, epoch, message_id, sender, payload, auth_tag, deadline_ms })
}

/// Wire reason codes for `EnvelopeKind::Reject` payloads (P7).
pub const REJECT_CAPACITY_MESSAGES: u8 = 0;
pub const REJECT_CAPACITY_BYTES: u8 = 1;
pub const REJECT_STALE_EPOCH: u8 = 2;
pub const REJECT_FUTURE_EPOCH: u8 = 3;

/// Encode a rejection payload: reason code u8 | retry_after_ms u32 LE.
/// `retry_after_ms` is advisory: the sender may retry after that delay.
pub fn reject_payload(reason: u8, retry_after_ms: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(reason);
    out.extend_from_slice(&retry_after_ms.to_le_bytes());
    out
}

/// Decode a rejection payload. Returns `None` for malformed payloads.
pub fn parse_reject_payload(payload: &[u8]) -> Option<(u8, u32)> {
    if payload.len() != 5 {
        return None;
    }
    Some((payload[0], u32::from_le_bytes(payload[1..5].try_into().ok()?)))
}
