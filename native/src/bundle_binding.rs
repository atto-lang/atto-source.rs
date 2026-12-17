//! Canonical byte binding for the native object and source-map pair.
//! The expected binding digest must be obtained independently from a trusted
//! producer. This does not authenticate source, ABI, compiler, or dependencies.
use sha2::{Digest, Sha256};

pub const BINDING_BYTES: usize = 184;

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn encode(object: &[u8], map: &[u8]) -> Result<Vec<u8>, String> {
    if object.is_empty() || map.is_empty() {
        return Err("empty native artifact".into());
    }
    Ok(format!(
        "atto.native.bundle.v1\nobject-sha256={}\nsource-map-sha256={}\n",
        digest(object),
        digest(map)
    )
    .into_bytes())
}

/// Verify the exact byte buffers the consumer will use, not paths that may
/// later be reopened. Filesystem admission and size budgets are separate.
pub fn verify(binding: &[u8], object: &[u8], map: &[u8], expected: &str) -> bool {
    binding.len() == BINDING_BYTES
        && expected.len() == 64
        && expected
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && digest(binding) == expected
        && encode(object, map).is_ok_and(|canonical| canonical == binding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_corpus_and_role_mutations() {
        let mut aggregate = Sha256::new();
        for i in 0..64 {
            for j in 0..64 {
                let object = format!("object:{i}:é\0");
                let map = format!("map:{j}:é\0");
                let (object, map) = (object.as_bytes(), map.as_bytes());
                let binding = encode(object, map).unwrap();
                let pin = digest(&binding);
                assert_eq!(binding.len(), BINDING_BYTES);
                assert!(verify(&binding, object, map, &pin));
                assert!(!verify(&binding, map, object, &pin));
                let other_object = format!("object:{}:é\0", i + 64);
                let other_map = format!("map:{}:é\0", j + 64);
                assert!(!verify(&binding, other_object.as_bytes(), map, &pin));
                assert!(!verify(&binding, object, other_map.as_bytes(), &pin));
                assert!(!verify(&binding, object, map, &"0".repeat(64)));
                let swapped = encode(map, object).unwrap();
                assert!(!verify(&swapped, map, object, &pin));
                aggregate.update(&binding);
            }
        }
        assert_eq!(
            format!("{:x}", aggregate.finalize()),
            "27a3406378463817af65b05f6803841eb6dacfcfdd6bb1cf27f98763b2ed2c2b"
        );
    }

    #[test]
    fn canonical_form_and_empty_artifacts() {
        let binding = encode(b"a", b"b").unwrap();
        let pin = digest(&binding);
        assert!(verify(&binding, b"a", b"b", &pin));
        let mut extra = binding.clone();
        extra.push(b'\n');
        for altered in [extra, binding[..183].to_vec(), binding.to_ascii_uppercase()] {
            assert!(!verify(&altered, b"a", b"b", &digest(&altered)));
        }
        assert!(!verify(&binding, b"a", b"b", &pin.to_uppercase()));
        assert!(!verify(&binding, b"", b"b", &pin));
        assert!(!verify(&binding, b"a", b"", &pin));
        assert!(encode(b"", b"b").is_err());
        assert!(encode(b"a", b"").is_err());
    }
}
